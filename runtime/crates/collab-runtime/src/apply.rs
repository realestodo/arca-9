//! Remote apply, local undo entry points, and materialized access helpers (RM4.2 item 1 split).

use super::*;
use crate::affected::{affected_keys_from_records, AffectedBefore};
use crate::budget::{change_size, pre_apply_dictionary_shifts, Growth, PlacementTouch};
use crate::causal::GraphCausalContext;
use crate::materialize::next_reservation_sequence;
use crate::overlay::{MaterializedRefs, MaterializedState};
use crate::patches::{
    diff_affected_before_to_patches, diff_materialized_to_patches, placement_state, PlacementChange,
};
use crate::replay::{
    apply_record_to_materialized, materialized_state_refs, quarantine_failed_promotion,
    rebuild_and_quarantine_invalid_promotions, rebuild_materialized_state,
    settle_ready_pending_forks, validate_fork_loser_against_causal_past, SilentRecordBatch,
};
use crate::stage::{validate_staged_change, Touched};
use collab_history::GraphSavepoint;
use collab_snapshot::kernel::PlacementDelta;

/// Opaque handle to a document's materialized stores captured in `O(1)` (`Arc` clones) so partial
/// history compaction (`DocumentRuntime::compact_history_up_to`) can install the exact materialized
/// base covered by an asynchronously persisted snapshot.
#[derive(Debug, Clone)]
pub struct RebuildBaseHandle(pub(crate) MaterializedState);

/// What staging the promoted records of an accepted ingest produced.
pub(crate) enum Promotion {
    /// Every promoted record applied and the stage was installed. `delta` is the placement delta when
    /// it was tracked.
    Applied {
        accepted_changes: usize,
        delta: Option<PlacementDelta>,
    },
    /// A later promoted record was refused: its branch was quarantined and the state was rebuilt
    /// from the graph. `before` is the state before the call, moved out of the runtime.
    Quarantined {
        accepted_changes: usize,
        before: MaterializedState,
    },
}

impl DocumentRuntime {
    pub fn apply_change(&mut self, canonical_change: &[u8]) -> Result<ApplyResult> {
        let result = self.apply_change_deferred_hash(canonical_change)?;
        let state_hash = self.state_hash()?;
        Ok(result.with_state_hash(state_hash))
    }

    pub fn apply_changes<I, B>(&mut self, changes: I) -> Result<ApplyResult>
    where
        I: IntoIterator<Item = B>,
        B: AsRef<[u8]>,
    {
        let result = self.apply_changes_deferred_hash(changes)?;
        let state_hash = self.state_hash()?;
        Ok(result.with_state_hash(state_hash))
    }

    pub fn apply_changes_deferred_hash<I, B>(&mut self, changes: I) -> Result<DeferredApplyResult>
    where
        I: IntoIterator<Item = B>,
        B: AsRef<[u8]>,
    {
        self.ensure_not_sealed()?;
        let mut iter = changes.into_iter().peekable();
        if iter.peek().is_none() {
            return Ok(DeferredApplyResult {
                accepted_changes: 0,
                pending_changes: self.graph.pending().len() + self.queued_remote_changes.len(),
                patches: Vec::new(),
            });
        }
        let config = self.config;
        let mut accepted_changes = 0_usize;
        let mut batch = self.begin_silent_record_batch();
        for bytes in iter {
            let record = ChangeRecord::decode_with_config(bytes.as_ref(), &config)?;
            let step = batch.apply(Arc::new(record))?;
            accepted_changes += step.accepted_changes;
        }
        let patches = batch.commit_with_patches()?;
        let pending_changes = self.graph.pending().len() + self.queued_remote_changes.len();
        Ok(DeferredApplyResult {
            accepted_changes,
            pending_changes,
            patches,
        })
    }

    pub fn apply_change_deferred_hash(
        &mut self,
        canonical_change: &[u8],
    ) -> Result<DeferredApplyResult> {
        self.apply_change_deferred_hash_inner(canonical_change, true)
    }

    pub fn apply_change_silent_deferred_hash(
        &mut self,
        canonical_change: &[u8],
    ) -> Result<SilentApplyResult> {
        let result = self.apply_change_deferred_hash_inner(canonical_change, false)?;
        Ok(SilentApplyResult {
            accepted_changes: result.accepted_changes,
            pending_changes: result.pending_changes,
        })
    }

    /// Applies a change decoded once at the ingress edge, including the
    /// SPEC-006 state hash in the result. Behaviorally identical to
    /// `apply_change` on the record's canonical bytes.
    pub fn apply_change_record(&mut self, record: ChangeRecord) -> Result<ApplyResult> {
        let result = self.apply_change_record_deferred_hash(record)?;
        let state_hash = self.state_hash()?;
        Ok(result.with_state_hash(state_hash))
    }

    /// Record-based variant of `apply_change_deferred_hash`.
    pub fn apply_change_record_deferred_hash(
        &mut self,
        record: ChangeRecord,
    ) -> Result<DeferredApplyResult> {
        self.apply_change_record_inner(record, true)
    }

    /// Record-based variant of `apply_change_silent_deferred_hash`.
    pub fn apply_change_record_silent_deferred_hash(
        &mut self,
        record: ChangeRecord,
    ) -> Result<SilentApplyResult> {
        let result = self.apply_change_record_inner(record, false)?;
        Ok(SilentApplyResult {
            accepted_changes: result.accepted_changes,
            pending_changes: result.pending_changes,
        })
    }

    pub(crate) fn apply_change_deferred_hash_inner(
        &mut self,
        canonical_change: &[u8],
        emit_patches: bool,
    ) -> Result<DeferredApplyResult> {
        // The single decode on the byte path; every downstream step consumes
        // the validated record.
        let record = ChangeRecord::decode_with_config(canonical_change, &self.config)?;
        self.apply_change_record_inner(record, emit_patches)
    }

    pub(crate) fn apply_change_record_inner(
        &mut self,
        record: ChangeRecord,
        emit_patches: bool,
    ) -> Result<DeferredApplyResult> {
        // Limit validation precedes scope validation, matching the byte
        // path's error precedence (decode-time limit failures surface before
        // the document/scope check), and re-runs under the runtime's own
        // admission profile so a laxer edge decode cannot bypass a stricter
        // local configuration. Scope validation intentionally precedes graph
        // mutation.
        record.validate_limits(&self.config)?;
        if record.body().document_id() != self.document_id
            || record.body().scope_id() != self.scope_id
        {
            return Err(CollabError::Structural(
                "change targets a different document or scope".into(),
            ));
        }

        if known_record(&self.graph, &record.id()) {
            return Ok(DeferredApplyResult {
                accepted_changes: 0,
                pending_changes: self.graph.pending().len() + self.queued_remote_changes.len(),
                patches: Vec::new(),
            });
        }
        if self.has_live_open_transaction() {
            if !self
                .queued_remote_changes
                .iter()
                .any(|r| r.id() == record.id())
            {
                let max_pending = self.config.effective_max_pending_changes();
                let next_len = self.queued_remote_changes.len().saturating_add(1);
                if next_len > max_pending {
                    return Err(CollabError::limit_exceeded(
                        LimitKind::PendingChanges,
                        next_len,
                        max_pending,
                    ));
                }
                self.queued_remote_changes.push(record);
            }
            return Ok(DeferredApplyResult {
                accepted_changes: 0,
                pending_changes: self.graph.pending().len() + self.queued_remote_changes.len(),
                patches: Vec::new(),
            });
        }
        self.ensure_mutation_capacity()?;
        if !emit_patches {
            return self.apply_change_silent_in_place(record);
        }

        self.apply_change_with_patch_diff(record)
    }

    pub(crate) fn apply_drained_remote_record(
        &mut self,
        record: ChangeRecord,
    ) -> Result<DeferredApplyResult> {
        record.validate_limits(&self.config)?;
        if record.body().document_id() != self.document_id
            || record.body().scope_id() != self.scope_id
        {
            return Err(CollabError::Structural(
                "change targets a different document or scope".into(),
            ));
        }
        if known_record(&self.graph, &record.id()) {
            return Ok(DeferredApplyResult {
                accepted_changes: 0,
                pending_changes: self.graph.pending().len(),
                patches: Vec::new(),
            });
        }
        self.ensure_mutation_capacity()?;
        self.apply_change_with_patch_diff(record)
    }

    /// Runs `body` with the change graph staged (RM4.6 P5, audit CO5): an error rolls the graph back
    /// exactly, and success keeps what the body did. The body receives the savepoint, because the few
    /// rare paths that need the graph as it was before the ingest read it through
    /// `ChangeGraph::clone_as_of`. This replaces the sandbox clone of the graph that every remote
    /// apply used to make (O(history)).
    pub(crate) fn with_staged_graph<T>(
        &mut self,
        body: impl FnOnce(&mut Self, GraphSavepoint) -> Result<T>,
    ) -> Result<T> {
        let savepoint = self.graph.savepoint();
        match body(self, savepoint) {
            Ok(value) => {
                self.graph.release(savepoint);
                Ok(value)
            }
            Err(error) => {
                self.graph.rollback_to(savepoint);
                Err(error)
            }
        }
    }

    pub(crate) fn apply_change_with_patch_diff(
        &mut self,
        record: ChangeRecord,
    ) -> Result<DeferredApplyResult> {
        self.with_staged_graph(|runtime, savepoint| {
            runtime.apply_staged_with_patch_diff(record, savepoint)
        })
    }

    /// The body of `apply_change_with_patch_diff`: the graph is staged, so `self.graph` is the graph
    /// after the ingest. Every `?` is an exit that discards the staged graph, and every `Ok` keeps it
    /// (a duplicate and a quarantined change included: the ingest wrote nothing or wrote the
    /// quarantine, which is installed).
    fn apply_staged_with_patch_diff(
        &mut self,
        record: ChangeRecord,
        savepoint: GraphSavepoint,
    ) -> Result<DeferredApplyResult> {
        // Captured before the ingest: a pending admission can only remove accepted records (a fork
        // replacing an accepted winner), so the count after differs from the count before exactly
        // when the accepted identity set changed.
        let accepted_before = self.graph.accepted().len();
        let had_pending_before = !self.graph.pending().is_empty();
        let was_quarantined = self.graph.quarantined().contains(&record.id());
        let record_arc = Arc::new(record);
        match self
            .graph
            .ingest_for_runtime(Arc::clone(&record_arc), &self.config)?
        {
            IngestStatus::Accepted {
                promoted,
                rebuild_required,
            } => {
                let pre_call =
                    (!rebuild_required && had_pending_before).then(|| self.shared_materialized());
                // The promoted records are staged over the live stores and installed whole after
                // the incremental validation, so a refusal changes nothing. The diff's "before"
                // values are captured from the untouched stores at edit-size cost
                // (AffectedBefore); the first capture of a key always saw the pre-call value.
                let mut candidate_promoted: BTreeSet<ChangeId> = promoted.iter().copied().collect();
                let (mut accepted_changes, mut patches, mut journal_rebuild_required) =
                    if rebuild_required {
                        let (rebuilt, extra_promoted) = rebuild_and_quarantine_invalid_promotions(
                            &mut self.graph,
                            &self.config,
                            self.rebuild_base.as_ref(),
                            Some(record_arc.id()),
                        )?;
                        candidate_promoted.extend(extra_promoted);
                        let before = self.take_materialized();
                        self.install_materialized(rebuilt);
                        // A rebuild can touch entries beyond the new change's targets. The state before
                        // the call derives its placement under the graph before the call.
                        let graph_before = self.graph.clone_as_of(savepoint);
                        let placement = rebuild_placement(
                            self.scope_id,
                            (&graph_before, materialized_state_refs(&before)),
                            (&self.graph, self.materialized_refs()),
                        )?;
                        let patches = diff_materialized_to_patches(
                            materialized_state_refs(&before),
                            self.materialized_refs(),
                            placement.as_ref().map(|(left, right)| (left, right)),
                            (&graph_before, &self.graph),
                        )?;
                        let survivors = candidate_promoted
                            .iter()
                            .filter(|id| self.graph.accepted().contains_key(id))
                            .count();
                        (survivors, patches, true)
                    } else {
                        let affected = affected_keys_from_records(&self.graph, &promoted);
                        let mut before = AffectedBefore::default();
                        for id in &promoted {
                            if let Some(record) = self.graph.record(id) {
                                before.capture_record(record, self.materialized_refs());
                            }
                        }
                        // When an operation 128 is present the reducer records the components and
                        // slots that the apply touches, with their state before the first touch and
                        // after the last (ADR-0022 rule P-I), so the placement patches read that
                        // delta and no full state is derived on either side.
                        let outcome = self.apply_promoted_staged(&promoted, affected.placement)?;
                        match outcome {
                            Promotion::Applied {
                                accepted_changes,
                                delta,
                            } => {
                                let patches = diff_affected_before_to_patches(
                                    &before,
                                    self.materialized_refs(),
                                    &affected,
                                    delta.as_ref().map(PlacementChange::Delta),
                                    &GraphCausalContext::new(&self.graph),
                                );
                                (accepted_changes, patches, false)
                            }
                            // A later promoted record was quarantined and state was rebuilt; fall back
                            // to a full diff against the pre-call state.
                            Promotion::Quarantined {
                                accepted_changes,
                                before,
                            } => {
                                let graph_before = self.graph.clone_as_of(savepoint);
                                let placement = rebuild_placement(
                                    self.scope_id,
                                    (&graph_before, materialized_state_refs(&before)),
                                    (&self.graph, self.materialized_refs()),
                                )?;
                                let patches = diff_materialized_to_patches(
                                    materialized_state_refs(&before),
                                    self.materialized_refs(),
                                    placement.as_ref().map(|(left, right)| (left, right)),
                                    (&graph_before, &self.graph),
                                )?;
                                (accepted_changes, patches, true)
                            }
                        }
                    };
                let (settled_replaced, settled_promoted) = settle_ready_pending_forks(
                    &mut self.graph,
                    &self.config,
                    self.rebuild_base.as_ref(),
                )?;
                if settled_replaced {
                    let (rebuilt, extra_promoted) = rebuild_and_quarantine_invalid_promotions(
                        &mut self.graph,
                        &self.config,
                        self.rebuild_base.as_ref(),
                        None,
                    )?;
                    candidate_promoted.extend(settled_promoted);
                    candidate_promoted.extend(extra_promoted);
                    let before = pre_call.unwrap_or_else(|| self.take_materialized());
                    self.install_materialized(rebuilt);
                    let graph_before = self.graph.clone_as_of(savepoint);
                    let placement = rebuild_placement(
                        self.scope_id,
                        (&graph_before, materialized_state_refs(&before)),
                        (&self.graph, self.materialized_refs()),
                    )?;
                    patches = diff_materialized_to_patches(
                        materialized_state_refs(&before),
                        self.materialized_refs(),
                        placement.as_ref().map(|(left, right)| (left, right)),
                        (&graph_before, &self.graph),
                    )?;
                    accepted_changes = candidate_promoted
                        .iter()
                        .filter(|id| self.graph.accepted().contains_key(id))
                        .count();
                    journal_rebuild_required = true;
                }
                if journal_rebuild_required {
                    self.rebuild_dependency_edges_from_graph();
                }
                self.sync_next_sequence();
                self.bump_revision();
                Ok(DeferredApplyResult {
                    accepted_changes,
                    pending_changes: self.graph.pending().len(),
                    patches,
                })
            }
            IngestStatus::Pending => {
                // A lower-identity actor fork can replace an accepted winner
                // before its own missing dependencies arrive. Graph admission
                // reports that record as pending, but quarantining the former
                // winner has already changed the accepted identity set. Rebuild
                // the materialized state in that rare case so it cannot retain
                // effects or candidate provenance from the quarantined branch.
                let rebuild_required = self.graph.accepted().len() != accepted_before;
                let patches = if rebuild_required {
                    let rebuilt =
                        rebuild_materialized_state(&self.graph, self.rebuild_base.as_ref())?;
                    let graph_before = self.graph.clone_as_of(savepoint);
                    let placement = rebuild_placement(
                        self.scope_id,
                        (&graph_before, self.materialized_refs()),
                        (&self.graph, materialized_state_refs(&rebuilt)),
                    )?;
                    let patches = diff_materialized_to_patches(
                        self.materialized_refs(),
                        materialized_state_refs(&rebuilt),
                        placement.as_ref().map(|(left, right)| (left, right)),
                        (&graph_before, &self.graph),
                    )?;
                    self.install_materialized(rebuilt);
                    patches
                } else {
                    Vec::new()
                };
                if rebuild_required {
                    self.rebuild_dependency_edges_from_graph();
                }
                self.sync_next_sequence();
                if rebuild_required {
                    self.bump_revision();
                }
                Ok(DeferredApplyResult {
                    accepted_changes: 0,
                    pending_changes: self.graph.pending().len(),
                    patches,
                })
            }
            IngestStatus::Duplicate => {
                self.sync_next_sequence();
                Ok(DeferredApplyResult {
                    accepted_changes: 0,
                    pending_changes: self.graph.pending().len(),
                    patches: Vec::new(),
                })
            }
            IngestStatus::Quarantined { quarantined, .. } => {
                if !was_quarantined && quarantined == record_arc.id() {
                    validate_fork_loser_against_causal_past(
                        &self.graph,
                        &self.config,
                        self.rebuild_base.as_ref(),
                        &record_arc,
                    )?;
                }
                self.sync_next_sequence();
                self.bump_revision();
                Ok(DeferredApplyResult {
                    accepted_changes: 0,
                    pending_changes: self.graph.pending().len(),
                    patches: Vec::new(),
                })
            }
        }
    }

    pub(crate) fn apply_change_silent_in_place(
        &mut self,
        record: ChangeRecord,
    ) -> Result<DeferredApplyResult> {
        self.with_staged_graph(|runtime, _savepoint| runtime.apply_staged_silent(record))
    }

    /// The body of `apply_change_silent_in_place`, with the staged graph as `self.graph`; the exits
    /// are those of `apply_staged_with_patch_diff`.
    fn apply_staged_silent(&mut self, record: ChangeRecord) -> Result<DeferredApplyResult> {
        let accepted_before = self.graph.accepted().len();
        let was_quarantined = self.graph.quarantined().contains(&record.id());
        let record_arc = Arc::new(record);
        match self
            .graph
            .ingest_for_runtime(Arc::clone(&record_arc), &self.config)?
        {
            IngestStatus::Accepted {
                promoted,
                rebuild_required,
            } => {
                let mut candidate_promoted: BTreeSet<ChangeId> = promoted.iter().copied().collect();
                let (mut accepted_changes, mut journal_rebuild_required) = if rebuild_required {
                    let (rebuilt, extra_promoted) = rebuild_and_quarantine_invalid_promotions(
                        &mut self.graph,
                        &self.config,
                        self.rebuild_base.as_ref(),
                        Some(record_arc.id()),
                    )?;
                    candidate_promoted.extend(extra_promoted);
                    self.install_materialized(rebuilt);
                    let survivors = candidate_promoted
                        .iter()
                        .filter(|id| self.graph.accepted().contains_key(id))
                        .count();
                    (survivors, true)
                } else {
                    let (accepted_changes, quarantined_during_apply) =
                        match self.apply_promoted_staged(&promoted, false)? {
                            Promotion::Applied {
                                accepted_changes, ..
                            } => (accepted_changes, false),
                            Promotion::Quarantined {
                                accepted_changes, ..
                            } => (accepted_changes, true),
                        };
                    (accepted_changes, quarantined_during_apply)
                };
                let (settled_replaced, settled_promoted) = settle_ready_pending_forks(
                    &mut self.graph,
                    &self.config,
                    self.rebuild_base.as_ref(),
                )?;
                if settled_replaced {
                    let (rebuilt, extra_promoted) = rebuild_and_quarantine_invalid_promotions(
                        &mut self.graph,
                        &self.config,
                        self.rebuild_base.as_ref(),
                        None,
                    )?;
                    candidate_promoted.extend(settled_promoted);
                    candidate_promoted.extend(extra_promoted);
                    self.install_materialized(rebuilt);
                    accepted_changes = candidate_promoted
                        .iter()
                        .filter(|id| self.graph.accepted().contains_key(id))
                        .count();
                    journal_rebuild_required = true;
                }
                if journal_rebuild_required {
                    self.rebuild_dependency_edges_from_graph();
                }
                self.sync_next_sequence();
                self.bump_revision();
                Ok(DeferredApplyResult {
                    accepted_changes,
                    pending_changes: self.graph.pending().len(),
                    patches: Vec::new(),
                })
            }
            IngestStatus::Pending => {
                let rebuild_required = self.graph.accepted().len() != accepted_before;
                let rebuilt = if rebuild_required {
                    Some(rebuild_materialized_state(
                        &self.graph,
                        self.rebuild_base.as_ref(),
                    )?)
                } else {
                    None
                };
                if let Some(rebuilt) = rebuilt {
                    self.install_materialized(rebuilt);
                    self.rebuild_dependency_edges_from_graph();
                }
                self.sync_next_sequence();
                if rebuild_required {
                    self.bump_revision();
                }
                Ok(DeferredApplyResult {
                    accepted_changes: 0,
                    pending_changes: self.graph.pending().len(),
                    patches: Vec::new(),
                })
            }
            IngestStatus::Duplicate => {
                self.sync_next_sequence();
                Ok(DeferredApplyResult {
                    accepted_changes: 0,
                    pending_changes: self.graph.pending().len(),
                    patches: Vec::new(),
                })
            }
            IngestStatus::Quarantined { quarantined, .. } => {
                if !was_quarantined && quarantined == record_arc.id() {
                    validate_fork_loser_against_causal_past(
                        &self.graph,
                        &self.config,
                        self.rebuild_base.as_ref(),
                        &record_arc,
                    )?;
                }
                self.sync_next_sequence();
                self.bump_revision();
                Ok(DeferredApplyResult {
                    accepted_changes: 0,
                    pending_changes: self.graph.pending().len(),
                    patches: Vec::new(),
                })
            }
        }
    }

    /// Applies the promoted records of an accepted ingest to the live stores through one staged
    /// change (RM4.6 P3, BK5): the records apply in order to an overlay of the texts and comments and
    /// to the layers of the kernel, the touched entries are validated, and the stage is installed
    /// whole. Failure semantics:
    ///
    /// * a failing head record (or a failing validation) drops the stage and surfaces the error; the
    ///   stores are as they were, and no rebuild runs;
    /// * a failing later record drops the stage too, then its branch is quarantined and the state is
    ///   rebuilt from the staged graph, which already holds every later promoted record that is
    ///   still accepted, so the rebuild replays them and they are never applied a second time
    ///   (operations 129 and 80 are not idempotent). The pre-call state is moved out and returned
    ///   so that the caller can compute the full diff.
    ///
    /// `track_placement` records the components and slots that the operations 128 touch, with their
    /// state before and after (ADR-0022 rule P-I), for the placement patches.
    pub(crate) fn apply_promoted_staged(
        &mut self,
        promoted: &[ChangeId],
        track_placement: bool,
    ) -> Result<Promotion> {
        let mut stage = self.begin_stage();
        // The reducer reports the components and slots that the placements touch for the placement
        // patches, and for the growth bound of the changes (`budget.rs`), so it is asked whenever a
        // promoted record places.
        let places = promoted.iter().any(|id| {
            self.graph.record(id).is_some_and(|record| {
                record
                    .body()
                    .operations()
                    .iter()
                    .any(|operation| matches!(operation, Operation::ComponentPlacement(_)))
            })
        });
        let tracking = track_placement || places;
        if tracking {
            self.component_kernel.begin_placement_delta();
        }
        let mut accepted_changes = 0;
        let mut applied: Vec<ChangeId> = Vec::new();
        let mut touched = Touched::default();
        let mut growth = Growth::default();
        let mut failed: Option<(usize, ChangeId, CollabError)> = None;
        for (index, id) in promoted.iter().copied().enumerate() {
            let Some(record) = self.graph.record(&id) else {
                continue;
            };
            let pre_shifts = {
                let (texts_before, _) = stage.reads(&self.texts, &self.comments);
                pre_apply_dictionary_shifts(
                    record.body().actor_id(),
                    record.body().operations(),
                    self.component_kernel.explicit_placement_log().len(),
                    false,
                    |text_id| texts_before.get(&text_id),
                )
            };
            touched.add_record(record);
            match apply_record_to_materialized(
                &self.graph,
                stage.refs_mut(&mut self.component_kernel, &self.texts, &self.comments),
                id,
            ) {
                Ok(()) => {
                    let (bytes, values) = change_size(record);
                    growth.change(bytes, values, record.body().dependencies().len());
                    growth.operations(record.body().operations(), &self.component_kernel);
                    growth.add(pre_shifts);
                    accepted_changes += 1;
                    applied.push(id);
                }
                Err(error) => {
                    failed = Some((index, id, error));
                    break;
                }
            }
        }
        let validated = match &failed {
            Some(_) => Ok(()),
            None => {
                let causal = GraphCausalContext::new(&self.graph);
                let (texts, comments) = stage.reads(&self.texts, &self.comments);
                validate_staged_change(
                    &self.component_kernel,
                    texts,
                    comments,
                    self.scope_id,
                    &touched,
                    &causal,
                )
            }
        };
        if failed.is_some() || validated.is_err() {
            // Drop the stage: the entries the reducer received are removed, newest first.
            let causal = GraphCausalContext::new(&self.graph);
            let aborted = self.component_kernel.abort_window(&causal);
            drop(stage);
            if tracking {
                let _ = self.component_kernel.take_placement_delta();
            }
            aborted?;
            validated?;
            let (index, id, error) = failed.expect("a stage is dropped for a failure or a refusal");
            if index == 0 {
                return Err(error);
            }
            // The rebuild replays the later promoted records that are still accepted, so they are
            // counted and not applied again.
            let (rebuilt, survivors) = quarantine_failed_promotion(
                &mut self.graph,
                &self.config,
                id,
                self.rebuild_base.as_ref(),
                &promoted[index + 1..],
            )?;
            let before = self.take_materialized();
            self.install_materialized(rebuilt);
            return Ok(Promotion::Quarantined {
                accepted_changes: accepted_changes + survivors,
                before,
            });
        }
        self.commit_stage(stage);
        for id in applied {
            self.dependency_journal.record(id);
        }
        let delta = tracking.then(|| self.component_kernel.take_placement_delta());
        if let Some(delta) = &delta {
            growth.placement(PlacementTouch::of(delta));
        }
        // Rule B-1: no budget refuses a replicated change; the running bound grows by what it adds.
        self.budget_upper.grow(growth.upper());
        Ok(Promotion::Applied {
            accepted_changes,
            delta: if track_placement { delta } else { None },
        })
    }

    /// Compacts the runtime's proven history: folds the current materialized
    /// state into the immutable rebuild base (the `replay_v1_snapshot_history`
    /// pattern) and moves every accepted record into the graph's compacted
    /// coverage, freeing change bytes and bodies. Canonical state, hashes,
    /// and snapshot bytes are unchanged. After compaction, undoing a
    /// compacted change fails typed (`UnknownChange`), and a lower-identity
    /// fork against a compacted actor clock is quarantined per SPEC-011's
    /// compacted-identity rule instead of replacing the winner. SPEC-011's
    /// retention clauses (durable snapshot coverage, undo/audit policy) are
    /// the caller's responsibility; the relay compacts only history covered
    /// by a durably persisted snapshot.
    pub fn compact_proven_history(&mut self) -> Result<usize> {
        if !self.open_transactions.is_empty() {
            return Err(CollabError::Structural(
                "history compaction requires no open transactions".into(),
            ));
        }
        if self.graph.accepted().is_empty() {
            return Ok(0);
        }
        self.revision
            .checked_add(1)
            .ok_or(CollabError::RevisionExhausted)?;
        self.rebuild_base = Some(self.shared_materialized());
        let compacted = self.graph.compact_accepted_history();
        self.rebuild_dependency_edges_from_graph();
        self.sync_next_sequence();
        self.revision += 1;
        self.snapshot_cache = std::sync::OnceLock::new();
        Ok(compacted)
    }

    pub fn capture_rebuild_base(&self) -> RebuildBaseHandle {
        RebuildBaseHandle(self.shared_materialized())
    }

    pub fn compact_history_up_to(
        &mut self,
        covered_snapshot: &Snapshot,
        covered_base: RebuildBaseHandle,
    ) -> Result<usize> {
        if !self.open_transactions.is_empty() {
            return Err(CollabError::Structural(
                "history compaction requires no open transactions".into(),
            ));
        }
        self.revision
            .checked_add(1)
            .ok_or(CollabError::RevisionExhausted)?;
        let compacted = self
            .graph
            .compact_accepted_up_to(covered_snapshot.version(), covered_snapshot.actor_clock())?;
        if compacted == 0 {
            return Ok(0);
        }
        self.rebuild_base = Some(covered_base.0);
        self.rebuild_dependency_edges_from_graph();
        self.sync_next_sequence();
        self.revision += 1;
        self.snapshot_cache = std::sync::OnceLock::new();
        Ok(compacted)
    }

    /// Begins a silent batch apply used by the relay submit and recovery paths (W2.2). The batch
    /// opens one savepoint on the change graph (RM4.6 P5: the graph is staged through its journal and
    /// never cloned) and stages every record over the live stores in one overlay that the commit
    /// installs: the texts and comments in an overlay of `Arc` entries, the kernel stores in layers,
    /// and a placement reducer forked once, at the first operation 128 of the batch. Dropping the
    /// batch without committing drops the stage and rolls the graph back, which restores the exact
    /// pre-batch runtime state (RM4.6 P3 and P5).
    pub fn begin_silent_record_batch(&mut self) -> SilentRecordBatch<'_> {
        let savepoint = self.graph.savepoint();
        SilentRecordBatch {
            runtime: self,
            savepoint,
            stage: crate::overlay::Stage::default(),
            layers: collab_snapshot::kernel::KernelLayers::default(),
            growth: Growth::default(),
            measured: None,
            saved: None,
            promoted_ids: Vec::new(),
            touched_components: BTreeSet::new(),
            touched_slots: BTreeSet::new(),
            queued_for_open_tx: Vec::new(),
            mutated: false,
            needs_journal_rebuild: false,
            committed: false,
            poisoned: false,
        }
    }

    /// Creates one root text and fills it with `text` in one change (ADR-0022 decision 2.3, RT1):
    /// the operation 36 and the insert that names the text it derives (rule I4). The identity is
    /// reported in the commit result (`CreatedIdentity::RootText`); the host chooses none.
    pub fn seed_root_text(&mut self, text: &str) -> Result<CommitResult> {
        if text.is_empty() {
            return Err(CollabError::EmptyInsertRun);
        }
        let handle = self.begin_transaction(TransactionMetadata {
            origin: "seed".into(),
            undoable: false,
            ..TransactionMetadata::default()
        })?;
        let step = (|| {
            let created = self.execute(handle, Command::CreateRootText)?;
            let Some(CreatedIdentity::RootText(text_id)) = created.created.first().cloned() else {
                return Err(CollabError::Structural(
                    "a root text creation reports its identity".into(),
                ));
            };
            self.execute(
                handle,
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: text.to_string(),
                },
            )
        })();
        if let Err(error) = step {
            self.abort(handle)?;
            return Err(error);
        }
        self.commit(handle)
    }

    pub(crate) fn rebuild_materialized(&mut self) -> Result<()> {
        let rebuilt = rebuild_materialized_state(&self.graph, self.rebuild_base.as_ref())?;
        self.install_materialized(rebuilt);
        // Rebuild promotions bypass the per-record accept hooks, so re-derive
        // the wrapper-entry and dependency-edge caches from the graph.
        self.rebuild_dependency_edges_from_graph();
        Ok(())
    }

    pub(crate) fn take_materialized(&mut self) -> MaterializedState {
        MaterializedState {
            component_kernel: std::mem::take(&mut self.component_kernel),
            texts: std::mem::take(&mut self.texts),
            comments: std::mem::take(&mut self.comments),
        }
    }

    pub(crate) fn materialized_refs(&self) -> MaterializedRefs<'_> {
        MaterializedRefs {
            component_kernel: &self.component_kernel,
            texts: self.texts.as_map(),
            comments: self.comments.as_map(),
        }
    }

    pub(crate) fn shared_materialized(&self) -> MaterializedState {
        MaterializedState {
            component_kernel: self.component_kernel.clone(),
            texts: self.texts.clone(),
            comments: self.comments.clone(),
        }
    }

    pub(crate) fn install_materialized(&mut self, state: MaterializedState) {
        self.component_kernel = state.component_kernel;
        self.texts = state.texts;
        self.comments = state.comments;
        // The stores were replaced, so no running budget bound describes them.
        self.mark_budget_unknown();
    }

    // MAX is terminal for local authoring (which needs a representable next
    // reservation); remote history may still contain the final u64 clock.
    pub(crate) fn sync_next_sequence(&mut self) {
        self.next_sequence = next_reservation_sequence(
            self.graph
                .version()
                .actor_max
                .get(&self.actor_id)
                .copied()
                .unwrap_or(0),
        );
    }

    /// Whether the graph would accept the local `record` now, which a local change that waits on
    /// remote pending dependencies needs before it applies through the replicated path. The record is
    /// ingested under a savepoint that is always rolled back: the probe never changes the graph.
    pub(crate) fn require_local_acceptance(&mut self, record: &ChangeRecord) -> Result<()> {
        if let Some(pending_rival) = self
            .graph
            .min_pending_for_actor_clock(record.body().actor_id(), record.body().actor_sequence())
        {
            if pending_rival != record.id() {
                return Err(CollabError::ActorFork {
                    canonical: pending_rival.min(record.id()),
                    quarantined: pending_rival.max(record.id()),
                });
            }
        }
        let savepoint = self.graph.savepoint();
        let status = self.graph.ingest_local_record(record.clone(), &self.config);
        self.graph.rollback_to(savepoint);
        match status? {
            IngestStatus::Accepted { .. } => Ok(()),
            IngestStatus::Quarantined {
                canonical,
                quarantined,
            } => Err(CollabError::ActorFork {
                canonical,
                quarantined,
            }),
            IngestStatus::Pending | IngestStatus::Duplicate => {
                Err(CollabError::PendingDependencies)
            }
        }
    }

    pub(crate) fn bump_revision(&mut self) {
        self.revision += 1;
        self.projection.revision += 1;
        self.snapshot_cache = std::sync::OnceLock::new();
    }
}

/// The placement states of two materialized states of a rebuild, each under its own graph, or
/// `None` when neither state holds a placement (components that were never placed report no
/// placement patch).
pub(crate) fn rebuild_placement(
    scope_id: ScopeId,
    before: (&ChangeGraph, MaterializedRefs<'_>),
    after: (&ChangeGraph, MaterializedRefs<'_>),
) -> Result<
    Option<(
        collab_snapshot::kernel::ComponentState,
        collab_snapshot::kernel::ComponentState,
    )>,
> {
    if before
        .1
        .component_kernel
        .explicit_placement_log()
        .is_empty()
        && after.1.component_kernel.explicit_placement_log().is_empty()
    {
        return Ok(None);
    }
    Ok(Some((
        placement_state(scope_id, before.0, before.1)?,
        placement_state(scope_id, after.0, after.1)?,
    )))
}
