//! Replay, silent record batches, and in-place promotion (RM4.2 item 1 split).

use super::*;
use crate::budget::{change_size, pre_apply_dictionary_shifts, BudgetUpper, Growth};
use crate::causal::GraphCausalContext;
use crate::document::DocumentRuntime;
use crate::materialize::apply_operation_to_materialized;
use crate::overlay::{CowRead, MaterializedRefs, MaterializedRefsMut, MaterializedState, Stage};
use crate::stage::{validate_staged_change, Touched};
use collab_history::{GraphSavepoint, PendingForkAction};
use collab_snapshot::kernel::KernelLayers;
use std::collections::VecDeque;

/// Validates `record` (a fork loser or conflicting pending candidate) against its own causal past.
/// Returns `Err` if `record` is causally ready against proven history and semantically invalid, or
/// `Ok(())` if `record` is semantically valid (or not yet causally ready / compacted).
pub(crate) fn validate_fork_loser_against_causal_past(
    graph: &ChangeGraph,
    config: &RuntimeConfig,
    rebuild_base: Option<&MaterializedState>,
    record: &ChangeRecord,
) -> Result<()> {
    let body = record.body();
    if graph.is_compacted_actor_clock(body.actor_id(), body.actor_sequence()) {
        return Ok(());
    }
    if !graph.causal_dependencies_ready(record) {
        return Ok(());
    }
    let mut ancestors = BTreeSet::new();
    let mut queue: VecDeque<ChangeId> = body.dependencies().iter().copied().collect();
    while let Some(dep) = queue.pop_front() {
        if let Some(dep_record) = graph.record(&dep) {
            if ancestors.insert(dep) {
                queue.extend(dep_record.body().dependencies().iter().copied());
            }
        }
    }
    if ancestors.iter().any(|id| {
        graph.record(id).is_some_and(|anc| {
            anc.body().actor_id() == body.actor_id()
                && anc.body().actor_sequence() >= body.actor_sequence()
        })
    }) {
        return Err(CollabError::Structural(
            "fork candidate depends on conflicting or future same-actor change".into(),
        ));
    }

    let mut past_graph = graph.clone_compacted_base()?;
    let mut past_state = rebuild_base.cloned().unwrap_or_default();
    for ancestor_id in graph.replay_order() {
        if !ancestors.contains(&ancestor_id) {
            continue;
        }
        let Some(anc_arc) = graph.accepted().get(&ancestor_id).cloned() else {
            continue;
        };
        past_graph.ingest_shared_record(anc_arc, config)?;
        apply_record_to_materialized(
            &past_graph,
            MaterializedRefsMut::shared(
                &mut past_state.component_kernel,
                &mut past_state.texts,
                &mut past_state.comments,
            ),
            ancestor_id,
        )?;
    }
    past_state.component_kernel.flatten_layers();

    past_graph.ingest_validated_record(record.clone(), config)?;
    apply_record_to_materialized(
        &past_graph,
        MaterializedRefsMut::shared(
            &mut past_state.component_kernel,
            &mut past_state.texts,
            &mut past_state.comments,
        ),
        record.id(),
    )?;
    let mut touched = Touched::default();
    touched.add_record(record);
    validate_staged_change(
        &past_state.component_kernel,
        CowRead::Base(past_state.texts.as_map()),
        CowRead::Base(past_state.comments.as_map()),
        body.scope_id(),
        &touched,
        &GraphCausalContext::new(&past_graph),
    )
}

/// Resolves any pending records that conflict with an accepted/compacted actor clock and whose own
/// causal dependencies are now ready: invalid ones enter `semantic_quarantined`, valid losers enter
/// `canonical_quarantined`, and valid lower winners replace the accepted winner (returning `true` so
/// the caller rebuilds materialized state).
pub(crate) fn settle_ready_pending_forks(
    graph: &mut ChangeGraph,
    config: &RuntimeConfig,
    rebuild_base: Option<&MaterializedState>,
) -> Result<(bool, Vec<ChangeId>)> {
    let mut replaced_accepted = false;
    let mut settled_promoted = Vec::new();
    while let Some(action) = graph.next_pending_fork_action() {
        match action {
            PendingForkAction::ViolatesPreviousActorDependency(id) => {
                graph.quarantine_change_branch(id)?;
            }
            PendingForkAction::ConflictingReady {
                pending_id,
                existing_id,
                existing_is_compacted,
            } => {
                let Some(pending_rec) = graph.pending().get(&pending_id).cloned() else {
                    continue;
                };
                pending_rec.validate_limits(config)?;
                match validate_fork_loser_against_causal_past(
                    graph,
                    config,
                    rebuild_base,
                    &pending_rec,
                ) {
                    Err(_) => {
                        graph.quarantine_semantic_failure(pending_id)?;
                    }
                    Ok(()) => {
                        if existing_is_compacted || pending_id > existing_id {
                            graph.quarantine_change_branch(pending_id)?;
                        } else {
                            let promoted = graph.replace_accepted_with_pending_winner(
                                pending_id,
                                existing_id,
                                config,
                            )?;
                            settled_promoted.extend(promoted);
                            replaced_accepted = true;
                        }
                    }
                }
            }
        }
    }
    Ok((replaced_accepted, settled_promoted))
}

/// What follows a semantic failure of a promoted record (RM4.5 review fix F1): `failed` was
/// applied after earlier promoted records of the same batch, so its branch is quarantined and the
/// materialized state is rebuilt from the graph. The graph already holds every later promoted
/// record that is still accepted, so the rebuild replays them, and they must not be applied a
/// second time: operations 129 and 80 are not idempotent, and a second application would refuse
/// an honest change as a duplicate identity. A record that fails during the replay is quarantined
/// with its branch the same way and the replay restarts, so an invalid record never stays in the
/// accepted set and the state never runs ahead of the graph. The failed branch is a semantic
/// quarantine: it keeps its dependents out of the accepted set, and the canonical state does not
/// carry it (`ChangeGraph::canonical_quarantined`).
///
/// Returns the rebuilt state and how many of `later` the rebuild accepted.
pub(crate) fn quarantine_failed_promotion(
    graph: &mut ChangeGraph,
    config: &RuntimeConfig,
    failed: ChangeId,
    rebuild_base: Option<&MaterializedState>,
    later: &[ChangeId],
) -> Result<(MaterializedState, usize)> {
    graph.quarantine_semantic_failure(failed)?;
    let mut extra_promoted = Vec::new();
    loop {
        let newly = graph.promote_ready_for_runtime(config)?;
        extra_promoted.extend(newly);
        match replay_accepted(graph, rebuild_base)? {
            Ok(rebuilt) => {
                let survivors = later
                    .iter()
                    .chain(extra_promoted.iter())
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .filter(|id| graph.record(id).is_some())
                    .count();
                return Ok((rebuilt, survivors));
            }
            Err(failing) => graph.quarantine_semantic_failure(failing)?,
        }
    }
}

pub(crate) fn rebuild_and_quarantine_invalid_promotions(
    graph: &mut ChangeGraph,
    config: &RuntimeConfig,
    rebuild_base: Option<&MaterializedState>,
    incoming_id: Option<ChangeId>,
) -> Result<(MaterializedState, Vec<ChangeId>)> {
    let mut extra_promoted = Vec::new();
    loop {
        let newly = graph.promote_ready_for_runtime(config)?;
        extra_promoted.extend(newly);
        match replay_accepted(graph, rebuild_base)? {
            Ok(rebuilt) => return Ok((rebuilt, extra_promoted)),
            Err(failing_id) => {
                if Some(failing_id) == incoming_id {
                    let rebuilt = rebuild_materialized_state(graph, rebuild_base)?;
                    return Ok((rebuilt, extra_promoted));
                }
                graph.quarantine_semantic_failure(failing_id)?;
            }
        }
    }
}

/// Replays every accepted record of `graph` in its replay order. A record that fails its semantic
/// validation is reported by identity; a graph that cannot be replayed at all is an error.
fn replay_accepted(
    graph: &ChangeGraph,
    rebuild_base: Option<&MaterializedState>,
) -> Result<std::result::Result<MaterializedState, ChangeId>> {
    let order = graph.replay_order();
    if order.len() != graph.accepted().len() {
        return Err(CollabError::Structural(
            "accepted change graph cannot be fully replayed".into(),
        ));
    }
    let mut rebuilt = rebuild_base.cloned().unwrap_or_default();
    let causal = GraphCausalContext::new(graph);
    for id in order {
        let applied = apply_record_to_materialized(
            graph,
            MaterializedRefsMut::shared(
                &mut rebuilt.component_kernel,
                &mut rebuilt.texts,
                &mut rebuilt.comments,
            ),
            id,
        )
        .and_then(|()| {
            let Some(record) = graph.record(&id) else {
                return Ok(());
            };
            let mut touched = Touched::default();
            touched.add_record(record);
            validate_staged_change(
                &rebuilt.component_kernel,
                CowRead::Base(rebuilt.texts.as_map()),
                CowRead::Base(rebuilt.comments.as_map()),
                record.body().scope_id(),
                &touched,
                &causal,
            )
        });
        if applied.is_err() {
            return Ok(Err(id));
        }
    }
    // The replay wrote the kernel directly, so its writes sit in the layers; a stage starts from
    // flat stores.
    rebuilt.component_kernel.flatten_layers();
    Ok(Ok(rebuilt))
}

pub(crate) fn rebuild_materialized_state(
    graph: &ChangeGraph,
    rebuild_base: Option<&MaterializedState>,
) -> Result<MaterializedState> {
    let order = graph.replay_order();
    if order.len() != graph.accepted().len() {
        return Err(CollabError::Structural(
            "accepted change graph cannot be fully replayed".into(),
        ));
    }
    let mut rebuilt = rebuild_base.cloned().unwrap_or_default();
    let causal = GraphCausalContext::new(graph);
    for id in order {
        apply_record_to_materialized(
            graph,
            MaterializedRefsMut::shared(
                &mut rebuilt.component_kernel,
                &mut rebuilt.texts,
                &mut rebuilt.comments,
            ),
            id,
        )?;
        if let Some(record) = graph.record(&id) {
            let mut touched = Touched::default();
            touched.add_record(record);
            validate_staged_change(
                &rebuilt.component_kernel,
                CowRead::Base(rebuilt.texts.as_map()),
                CowRead::Base(rebuilt.comments.as_map()),
                record.body().scope_id(),
                &touched,
                &causal,
            )?;
        }
    }
    // The replay wrote the kernel directly, so its writes sit in the layers; a stage starts from
    // flat stores.
    rebuilt.component_kernel.flatten_layers();
    Ok(rebuilt)
}

/// A silent batch apply with a staged overlay (W2.2, RM4.6 P3) over a staged change graph (P5).
///
/// Every record applies to one overlay that the batch holds: the texts and comments in an overlay of
/// `Arc` entries, the kernel stores in layers that are mounted on the kernel for the duration of one
/// record (an O(1) exchange), and a placement reducer that the batch forks once, at its first
/// operation 128, because the reducer is shared by every record of the batch and an exchange of the
/// whole state (a rebuild) must be able to discard it. The runtime's own stores are never written
/// before `commit`, so dropping the batch restores the exact pre-batch state of the stores: the
/// overlay is dropped. The change graph is staged: the batch holds one savepoint on the runtime's
/// graph for its whole life (`commit` releases it, a drop rolls it back), and every record applies
/// inside a nested savepoint that a refusal rolls back (RM4.6 P5). A rebuild inside the batch (a
/// fork replacing an accepted winner, or a promoted record that is refused) replaces the stores
/// wholesale, so the state before the batch is moved aside for the drop to put back. While the
/// batch is open it holds the runtime exclusively, so no reader can observe the intermediate state;
/// the snapshot cache is invalidated by the commit-time revision bump and cleared explicitly on
/// rollback.
pub struct SilentRecordBatch<'r> {
    pub(crate) runtime: &'r mut DocumentRuntime,
    /// The savepoint that the batch holds on the runtime's graph, released by `commit` and rolled
    /// back by the drop.
    pub(crate) savepoint: GraphSavepoint,
    pub(crate) stage: Stage,
    pub(crate) layers: KernelLayers,
    /// What the records that the batch applied add to the running budget bound of the runtime
    /// (`budget.rs`), added to the runtime's bound when the batch commits.
    pub(crate) growth: Growth,
    /// The exact budget measure of the staged state, with the growth the batch had when it was
    /// measured: when the batch commits with nothing applied since, the runtime's bound becomes it.
    pub(crate) measured: Option<(BudgetUpper, BudgetUpper)>,
    /// The state before the batch, moved aside when a rebuild replaced the stores.
    pub(crate) saved: Option<MaterializedState>,
    /// Accepted change IDs promoted into `stage`/`layers` without a full rebuild.
    pub(crate) promoted_ids: Vec<ChangeId>,
    /// Components whose placement lifecycle was touched across non-rebuilding promotions.
    pub(crate) touched_components: BTreeSet<ComponentId>,
    /// Slots whose child lists were touched across non-rebuilding promotions.
    pub(crate) touched_slots: BTreeSet<PlacementTarget>,
    pub(crate) queued_for_open_tx: Vec<ChangeRecord>,
    pub(crate) mutated: bool,
    pub(crate) needs_journal_rebuild: bool,
    pub(crate) committed: bool,
    pub(crate) poisoned: bool,
}

impl SilentRecordBatch<'_> {
    /// Applies one edge-validated record, mirroring the single-change silent
    /// path exactly: limit validation under the runtime's own profile, then
    /// the document/scope check, then graph admission. A semantic failure of
    /// the incoming record itself fails the whole batch (the caller drops the
    /// batch and the rollback restores the pre-batch state); a failing
    /// promoted pending record quarantines its branch and continues.
    pub fn apply(&mut self, record: std::sync::Arc<ChangeRecord>) -> Result<SilentApplyResult> {
        // The batch is poisoned on ANY error so a caller cannot keep a
        // graph whose failing record never reached the staged stores; a
        // poisoned commit rolls back instead. Each record applies inside a
        // nested savepoint (the batch cannot use `with_staged_graph`: its body
        // needs the batch's own fields next to the runtime), so a refused
        // record leaves the graph as it was before that record.
        let savepoint = self.runtime.graph.savepoint();
        match self.apply_inner(record) {
            Ok(result) => {
                self.runtime.graph.release(savepoint);
                Ok(result)
            }
            Err(error) => {
                self.poisoned = true;
                self.runtime.graph.rollback_to(savepoint);
                Err(error)
            }
        }
    }

    /// Replaces the stores with `rebuilt`, which replays every accepted record of the staged graph
    /// and therefore holds everything the batch staged. The state before the batch is moved aside
    /// once, and the stage is dropped.
    fn replace_with_rebuild(&mut self, rebuilt: MaterializedState) {
        self.stage = Stage::default();
        self.layers = KernelLayers::default();
        self.promoted_ids.clear();
        self.touched_components.clear();
        self.touched_slots.clear();
        let before = self.runtime.take_materialized();
        if self.saved.is_none() {
            self.saved = Some(before);
        }
        self.runtime.install_materialized(rebuilt);
        self.needs_journal_rebuild = true;
    }

    /// Applies the promoted records through the batch's stage, mounting its layers on the kernel for
    /// each record. Returns how many were accepted; a refused later record is quarantined and the
    /// state rebuilt, as the single-change path does.
    fn apply_promoted(&mut self, promoted: &[ChangeId]) -> Result<usize> {
        let mut accepted = 0usize;
        let mut touched = Touched::default();
        for (index, id) in promoted.iter().enumerate() {
            let Some(record) = self.runtime.graph.record(id) else {
                continue;
            };
            let places = record.body().operations().iter().any(|operation| {
                matches!(
                    operation,
                    Operation::ComponentPlacement(_) | Operation::ScopePolicySet(_)
                )
            });
            touched.add_record(record);
            if places && !self.layers.has_placement_fork() {
                self.runtime.snapshot_cache = std::sync::OnceLock::new();
                self.runtime
                    .component_kernel
                    .fork_placement(&mut self.layers);
            }
            let mounted = self.runtime.component_kernel.mount(&mut self.layers);
            let pre_shifts = {
                let (texts_before, _) = self
                    .stage
                    .reads(&self.runtime.texts, &self.runtime.comments);
                pre_apply_dictionary_shifts(
                    record.body().actor_id(),
                    record.body().operations(),
                    self.runtime.component_kernel.explicit_placement_log().len(),
                    false,
                    |text_id| texts_before.get(&text_id),
                )
            };
            if places {
                // The reducer reports what the placements touched, for the growth bound of the record.
                self.runtime.component_kernel.begin_placement_delta();
            }
            let applied = apply_record_to_materialized(
                &self.runtime.graph,
                self.stage.refs_mut(
                    &mut self.runtime.component_kernel,
                    &self.runtime.texts,
                    &self.runtime.comments,
                ),
                *id,
            );
            let delta = places.then(|| self.runtime.component_kernel.take_placement_delta());
            if applied.is_ok() {
                self.promoted_ids.push(*id);
                let (bytes, values) = change_size(record);
                self.growth
                    .change(bytes, values, record.body().dependencies().len());
                self.growth
                    .operations(record.body().operations(), &self.runtime.component_kernel);
                self.growth.add(pre_shifts);
                if let Some(delta) = &delta {
                    self.touched_components
                        .extend(delta.before.keys().chain(delta.after.keys()).copied());
                    self.touched_slots.extend(
                        delta
                            .slot_max_lens
                            .keys()
                            .chain(delta.slots_before.keys())
                            .chain(delta.slots_after.keys())
                            .cloned(),
                    );
                    self.growth.placement_delta(delta);
                }
            }
            self.runtime
                .component_kernel
                .unmount(&mut self.layers, mounted);
            match applied {
                Ok(()) => {
                    self.runtime.dependency_journal.record(*id);
                    accepted += 1;
                }
                Err(error) if index == 0 => {
                    // The incoming record itself failed semantically: fail the batch. The drop
                    // discards the stage, which is the same pre-batch state the historical replay
                    // rebuild produced.
                    return Err(error);
                }
                Err(_) => {
                    // A promoted pending record failed: exactly like the single-change path,
                    // quarantine its branch and rebuild the live state from the staged graph
                    // (which already contains the earlier records of this batch). The rebuild
                    // replays the later promoted records, so they are counted and not applied
                    // again.
                    let (rebuilt, survivors) = quarantine_failed_promotion(
                        &mut self.runtime.graph,
                        &self.runtime.config,
                        *id,
                        self.runtime.rebuild_base.as_ref(),
                        &promoted[index + 1..],
                    )?;
                    self.replace_with_rebuild(rebuilt);
                    return Ok(accepted + survivors);
                }
            }
        }
        // The touched entries are validated over the staged stores, as one change.
        let mounted = self.runtime.component_kernel.mount(&mut self.layers);
        let validated = {
            let causal = GraphCausalContext::new(&self.runtime.graph);
            let (texts, comments) = self
                .stage
                .reads(&self.runtime.texts, &self.runtime.comments);
            validate_staged_change(
                &self.runtime.component_kernel,
                texts,
                comments,
                self.runtime.scope_id,
                &touched,
                &causal,
            )
        };
        self.runtime
            .component_kernel
            .unmount(&mut self.layers, mounted);
        validated?;
        Ok(accepted)
    }

    pub(crate) fn apply_inner(
        &mut self,
        record: std::sync::Arc<ChangeRecord>,
    ) -> Result<SilentApplyResult> {
        record.validate_limits(&self.runtime.config)?;
        if record.body().document_id() != self.runtime.document_id
            || record.body().scope_id() != self.runtime.scope_id
        {
            return Err(CollabError::Structural(
                "change targets a different document or scope".into(),
            ));
        }
        if known_record(&self.runtime.graph, &record.id()) {
            return Ok(SilentApplyResult {
                accepted_changes: 0,
                pending_changes: self.runtime.graph.pending().len()
                    + self.runtime.queued_remote_changes.len()
                    + self.queued_for_open_tx.len(),
            });
        }
        if self.runtime.has_live_open_transaction() {
            if !self
                .runtime
                .queued_remote_changes
                .iter()
                .any(|r| r.id() == record.id())
                && !self
                    .queued_for_open_tx
                    .iter()
                    .any(|r| r.id() == record.id())
            {
                let max_pending = self.runtime.config.effective_max_pending_changes();
                let next_len = self
                    .runtime
                    .queued_remote_changes
                    .len()
                    .saturating_add(self.queued_for_open_tx.len())
                    .saturating_add(1);
                if next_len > max_pending {
                    return Err(CollabError::limit_exceeded(
                        LimitKind::PendingChanges,
                        next_len,
                        max_pending,
                    ));
                }
                self.queued_for_open_tx.push((*record).clone());
            }
            return Ok(SilentApplyResult {
                accepted_changes: 0,
                pending_changes: self.runtime.graph.pending().len()
                    + self.runtime.queued_remote_changes.len()
                    + self.queued_for_open_tx.len(),
            });
        }
        self.runtime.ensure_mutation_capacity()?;
        let accepted_before = self.runtime.graph.accepted().len();
        let was_quarantined = self.runtime.graph.quarantined().contains(&record.id());
        match self
            .runtime
            .graph
            .ingest_for_runtime(Arc::clone(&record), &self.runtime.config)?
        {
            IngestStatus::Accepted {
                promoted,
                rebuild_required,
            } => {
                self.mutated = true;
                let mut candidate_promoted: BTreeSet<ChangeId> = promoted.iter().copied().collect();
                let mut accepted_changes = if rebuild_required {
                    let (rebuilt, extra_promoted) = rebuild_and_quarantine_invalid_promotions(
                        &mut self.runtime.graph,
                        &self.runtime.config,
                        self.runtime.rebuild_base.as_ref(),
                        Some(record.id()),
                    )?;
                    candidate_promoted.extend(extra_promoted);
                    self.replace_with_rebuild(rebuilt);
                    candidate_promoted
                        .iter()
                        .filter(|id| self.runtime.graph.accepted().contains_key(id))
                        .count()
                } else {
                    self.apply_promoted(&promoted)?
                };
                let (settled_replaced, settled_promoted) = settle_ready_pending_forks(
                    &mut self.runtime.graph,
                    &self.runtime.config,
                    self.runtime.rebuild_base.as_ref(),
                )?;
                if settled_replaced {
                    let (rebuilt, extra_promoted) = rebuild_and_quarantine_invalid_promotions(
                        &mut self.runtime.graph,
                        &self.runtime.config,
                        self.runtime.rebuild_base.as_ref(),
                        None,
                    )?;
                    candidate_promoted.extend(settled_promoted);
                    candidate_promoted.extend(extra_promoted);
                    self.replace_with_rebuild(rebuilt);
                    accepted_changes = candidate_promoted
                        .iter()
                        .filter(|id| self.runtime.graph.accepted().contains_key(id))
                        .count();
                }
                Ok(SilentApplyResult {
                    accepted_changes,
                    pending_changes: self.runtime.graph.pending().len(),
                })
            }
            IngestStatus::Pending => {
                // The Pending path can only REMOVE accepted records (a
                // lower-identity fork can quarantine a materialized winner
                // while itself staying pending), never add them, so an
                // accepted-count change is exactly equivalent to the
                // accepted-identity-set comparison the historical
                // single-change path performed against its untouched graph.
                if self.runtime.graph.accepted().len() != accepted_before {
                    self.mutated = true;
                    let rebuilt = rebuild_materialized_state(
                        &self.runtime.graph,
                        self.runtime.rebuild_base.as_ref(),
                    )?;
                    self.replace_with_rebuild(rebuilt);
                }
                Ok(SilentApplyResult {
                    accepted_changes: 0,
                    pending_changes: self.runtime.graph.pending().len(),
                })
            }
            IngestStatus::Duplicate => Ok(SilentApplyResult {
                accepted_changes: 0,
                pending_changes: self.runtime.graph.pending().len(),
            }),
            IngestStatus::Quarantined { quarantined, .. } => {
                if !was_quarantined && quarantined == record.id() {
                    validate_fork_loser_against_causal_past(
                        &self.runtime.graph,
                        &self.runtime.config,
                        self.runtime.rebuild_base.as_ref(),
                        &record,
                    )?;
                }
                self.mutated = true;
                Ok(SilentApplyResult {
                    accepted_changes: 0,
                    pending_changes: self.runtime.graph.pending().len(),
                })
            }
        }
    }

    /// The registry diagnostics (rule R-e) of the state that the batch staged: the layers are
    /// mounted on the kernel for the read, so the registry is the one the batch's operations 131
    /// built, and the runtime is untouched.
    pub fn staged_registry_diagnostics(
        &mut self,
    ) -> Vec<collab_snapshot::kernel::RegistryDiagnostic> {
        let mounted = self.runtime.component_kernel.mount(&mut self.layers);
        let diagnostics = self.runtime.component_kernel.registry().diagnostics();
        self.runtime
            .component_kernel
            .unmount(&mut self.layers, mounted);
        diagnostics
    }

    /// The placement diagnostics of the state that the batch staged (ADR-0027 durability gate).
    pub fn staged_placement_diagnostics(&mut self) -> Vec<collab_types::PlacementDiagnostic> {
        let mounted = self.runtime.component_kernel.mount(&mut self.layers);
        let diagnostics = self
            .runtime
            .component_kernel
            .placement_diagnostics()
            .map(<[collab_types::PlacementDiagnostic]>::to_vec)
            .unwrap_or_default();
        self.runtime
            .component_kernel
            .unmount(&mut self.layers, mounted);
        diagnostics
    }

    /// The scope-policy state staged by this batch (ADR-0027).
    pub fn staged_scope_policy(&mut self) -> collab_types::ScopePolicyState {
        let mounted = self.runtime.component_kernel.mount(&mut self.layers);
        let state = self.runtime.component_kernel.scope_policy().clone();
        self.runtime
            .component_kernel
            .unmount(&mut self.layers, mounted);
        state
    }

    /// Whether the staged graph holds `id` as proven history (live accepted
    /// or compacted snapshot coverage); the relay's unresolved-dependency
    /// test. Compacted coverage matters once rooms recover from snapshots:
    /// a redelivered change the snapshot already covers ingests as Duplicate
    /// without entering the live accepted set, and must still count as
    /// resolved exactly as it does on a full-replay room.
    pub fn contains_change(&self, id: &ChangeId) -> bool {
        self.runtime.graph.contains_change(id)
    }

    /// Why the staged graph quarantined `record`, if it did: an actor fork
    /// against the change that holds its actor clock position, or descent
    /// from a quarantined branch. A quarantined change can never be accepted,
    /// so the relay must not report it as a missing dependency.
    pub fn quarantine_reason(&self, record: &ChangeRecord) -> Option<CollabError> {
        let id = record.id();
        if !self.runtime.graph.quarantined().contains(&id) {
            return None;
        }
        let body = record.body();
        Some(
            match self
                .runtime
                .graph
                .change_id_for_actor_clock(body.actor_id(), body.actor_sequence())
                .filter(|canonical| *canonical != id)
            {
                Some(canonical) => CollabError::ActorFork {
                    canonical,
                    quarantined: id,
                },
                None => CollabError::Structural("change descends from a quarantined branch".into()),
            },
        )
    }

    /// Keeps the staged graph and installs the staged stores; the batch's changes
    /// become the runtime's state. The revision bumps once per mutated batch
    /// (a duplicates-only batch syncs without bumping, matching the
    /// single-change duplicate arm).
    pub fn commit(mut self) {
        // A batch whose apply() returned an error must never keep its
        // graph: the failing record was admitted to the graph but
        // its operations never reached the stores. The poisoned batch rolls
        // back (via drop) instead; the debug assertion surfaces the caller
        // bug in test builds.
        debug_assert!(
            !self.poisoned,
            "SilentRecordBatch::commit called after apply() returned an error"
        );
        if self.poisoned {
            return;
        }
        self.runtime.graph.release(self.savepoint);
        for queued in std::mem::take(&mut self.queued_for_open_tx) {
            if !self
                .runtime
                .queued_remote_changes
                .iter()
                .any(|r| r.id() == queued.id())
            {
                self.runtime.queued_remote_changes.push(queued);
            }
        }
        if self.mutated {
            // The snapshot cache is released first, so the stores have one owner and the install
            // writes them in place.
            self.runtime.snapshot_cache = std::sync::OnceLock::new();
            std::mem::take(&mut self.stage)
                .install(&mut self.runtime.texts, &mut self.runtime.comments);
            self.runtime
                .component_kernel
                .absorb(std::mem::take(&mut self.layers));
            self.saved = None;
            if self.needs_journal_rebuild {
                self.runtime.rebuild_dependency_edges_from_graph();
            }
            // Rule B-1: the batch's records were admitted whatever the budgets are. The running
            // bound of the runtime becomes the exact measure the last check made when nothing was
            // applied since, else it grows by the records' bound.
            match self.measured {
                Some((exact, grown)) if grown == self.growth.upper() => {
                    self.runtime.budget_upper.set_exact(exact);
                }
                _ => self.runtime.budget_upper.grow(self.growth.upper()),
            }
            self.runtime.sync_next_sequence();
            self.runtime.bump_revision();
        } else {
            self.runtime.sync_next_sequence();
        }
        self.committed = true;
    }

    /// Keeps the staged graph, installs the staged stores, and computes the exact patch sequence
    /// between the pre-batch and post-batch materialized states: scoped to touched entries when
    /// no rebuild ran, or a full materialized diff when a rebuild replaced the stores.
    pub fn commit_with_patches(mut self) -> Result<Vec<Patch>> {
        debug_assert!(
            !self.poisoned,
            "SilentRecordBatch::commit_with_patches called after apply() returned an error"
        );
        if self.poisoned {
            return Ok(Vec::new());
        }
        for queued in std::mem::take(&mut self.queued_for_open_tx) {
            if !self
                .runtime
                .queued_remote_changes
                .iter()
                .any(|r| r.id() == queued.id())
            {
                self.runtime.queued_remote_changes.push(queued);
            }
        }
        if !self.mutated {
            self.runtime.graph.release(self.savepoint);
            self.runtime.sync_next_sequence();
            self.committed = true;
            return Ok(Vec::new());
        }
        if let Some(before) = self.saved.take() {
            let graph_before = self.runtime.graph.clone_as_of(self.savepoint);
            self.runtime.graph.release(self.savepoint);
            self.runtime.snapshot_cache = std::sync::OnceLock::new();
            std::mem::take(&mut self.stage)
                .install(&mut self.runtime.texts, &mut self.runtime.comments);
            self.runtime
                .component_kernel
                .absorb(std::mem::take(&mut self.layers));
            if self.needs_journal_rebuild {
                self.runtime.rebuild_dependency_edges_from_graph();
            }
            match self.measured {
                Some((exact, grown)) if grown == self.growth.upper() => {
                    self.runtime.budget_upper.set_exact(exact);
                }
                _ => self.runtime.budget_upper.grow(self.growth.upper()),
            }
            self.runtime.sync_next_sequence();
            self.runtime.bump_revision();
            self.committed = true;

            let placement = crate::apply::rebuild_placement(
                self.runtime.scope_id,
                (&graph_before, materialized_state_refs(&before)),
                (&self.runtime.graph, self.runtime.materialized_refs()),
            )?;
            return crate::patches::diff_materialized_to_patches(
                materialized_state_refs(&before),
                self.runtime.materialized_refs(),
                placement.as_ref().map(|(left, right)| (left, right)),
                (&graph_before, &self.runtime.graph),
            );
        }

        let affected =
            crate::affected::affected_keys_from_records(&self.runtime.graph, &self.promoted_ids);
        let mut before = crate::affected::AffectedBefore::default();
        for id in &self.promoted_ids {
            if let Some(record) = self.runtime.graph.record(id) {
                before.capture_record(record, self.runtime.materialized_refs());
            }
        }
        let mut placement_before = BTreeMap::new();
        let mut slots_before = BTreeMap::new();
        let mut slot_before_lens = BTreeMap::new();
        let mut any_attached_before = false;
        if affected.placement {
            for component_id in &self.touched_components {
                if let Some(lifecycle) = self
                    .runtime
                    .component_kernel
                    .placement_lifecycle(*component_id)
                {
                    if matches!(lifecycle, ComponentLifecycleState::Attached { .. }) {
                        any_attached_before = true;
                    }
                    placement_before.insert(*component_id, lifecycle);
                }
            }
            for target in &self.touched_slots {
                if any_attached_before {
                    let children = self
                        .runtime
                        .component_kernel
                        .placement_children_vec(target)
                        .unwrap_or_default();
                    slot_before_lens.insert(target.clone(), children.len());
                    slots_before.insert(target.clone(), children);
                } else {
                    let len = self
                        .runtime
                        .component_kernel
                        .placement_children_len(target)
                        .unwrap_or(0);
                    slot_before_lens.insert(target.clone(), len);
                }
            }
        }

        self.runtime.graph.release(self.savepoint);
        self.runtime.snapshot_cache = std::sync::OnceLock::new();
        std::mem::take(&mut self.stage)
            .install(&mut self.runtime.texts, &mut self.runtime.comments);
        self.runtime
            .component_kernel
            .absorb(std::mem::take(&mut self.layers));
        if self.needs_journal_rebuild {
            self.runtime.rebuild_dependency_edges_from_graph();
        }
        match self.measured {
            Some((exact, grown)) if grown == self.growth.upper() => {
                self.runtime.budget_upper.set_exact(exact);
            }
            _ => self.runtime.budget_upper.grow(self.growth.upper()),
        }
        self.runtime.sync_next_sequence();
        self.runtime.bump_revision();
        self.committed = true;

        let delta = if affected.placement {
            let mut placement_after = BTreeMap::new();
            for component_id in &self.touched_components {
                if let Some(lifecycle) = self
                    .runtime
                    .component_kernel
                    .placement_lifecycle(*component_id)
                {
                    placement_after.insert(*component_id, lifecycle);
                }
            }
            let mut slots_after = BTreeMap::new();
            let mut slot_max_lens = BTreeMap::new();
            for target in &self.touched_slots {
                let before_len = slot_before_lens.get(target).copied().unwrap_or(0);
                if any_attached_before {
                    let children = self
                        .runtime
                        .component_kernel
                        .placement_children_vec(target)
                        .unwrap_or_default();
                    slot_max_lens.insert(target.clone(), before_len.max(children.len()));
                    slots_after.insert(target.clone(), children);
                } else {
                    let after_len = self
                        .runtime
                        .component_kernel
                        .placement_children_len(target)
                        .unwrap_or(0);
                    slot_max_lens.insert(target.clone(), before_len.max(after_len));
                }
            }
            Some(collab_snapshot::kernel::PlacementDelta {
                before: placement_before,
                after: placement_after,
                slots_before,
                slots_after,
                slot_max_lens,
                reordered: BTreeSet::new(),
            })
        } else {
            None
        };

        Ok(crate::patches::diff_affected_before_to_patches(
            &before,
            self.runtime.materialized_refs(),
            &affected,
            delta.as_ref().map(crate::patches::PlacementChange::Delta),
            &GraphCausalContext::new(&self.runtime.graph),
        ))
    }
}

impl Drop for SilentRecordBatch<'_> {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        // The batch did not commit: the graph rolls back to the savepoint that the batch opened (a
        // batch that mutated nothing has nothing to undo).
        self.runtime.graph.rollback_to(self.savepoint);
        if !self.mutated {
            return;
        }
        // Unless a rebuild replaced them, the runtime's stores were never written, so putting back
        // the state moved aside (when there is one) and re-deriving the dependency journal from the
        // rolled-back graph returns the runtime to its exact pre-batch state. All steps are
        // infallible.
        if let Some(saved) = self.saved.take() {
            self.runtime.install_materialized(saved);
        }
        self.runtime.rebuild_dependency_edges_from_graph();
        self.runtime.snapshot_cache = std::sync::OnceLock::new();
    }
}

pub(crate) fn apply_record_to_materialized(
    graph: &ChangeGraph,
    mut materialized: MaterializedRefsMut<'_>,
    id: ChangeId,
) -> Result<()> {
    let record = graph.record(&id).ok_or(CollabError::UnknownChange)?;
    let causal = GraphCausalContext::new(graph);
    for (index, operation) in record.body().operations().iter().enumerate() {
        let operation_id = record.body().operation_id(index)?;
        apply_operation_to_materialized(
            materialized.reborrow(),
            operation_id,
            record.body().scope_id(),
            operation,
            &causal,
        )?;
    }
    Ok(())
}

pub(crate) fn materialized_state_refs(state: &MaterializedState) -> MaterializedRefs<'_> {
    MaterializedRefs {
        component_kernel: &state.component_kernel,
        texts: state.texts.as_map(),
        comments: state.comments.as_map(),
    }
}
