//! Undo of one change (RM4.2 item 1 split).

use super::*;
use crate::affected::{AffectedBefore, AffectedKeys};
use crate::causal::GraphCausalContext;
use crate::materialize::transaction_id_for;
use crate::patches::{diff_affected_before_to_patches, diff_materialized_to_patches};
use crate::replay::materialized_state_refs;
use collab_types::TextInsertInline;

pub(crate) fn undo_operations_for_change(
    graph: &ChangeGraph,
    texts: &BTreeMap<TextId, TextEntry>,
    target_change_id: ChangeId,
) -> Result<Vec<Operation>> {
    let record = graph
        .record(&target_change_id)
        .ok_or(CollabError::UnknownChange)?;
    if !graph.accepted().contains_key(&target_change_id) {
        return Err(CollabError::UnknownChange);
    }
    match undo_intent(record.body().metadata()) {
        Ok(Some(false)) => {
            return Err(CollabError::UndoUnavailable {
                reason: collab_types::UndoReason::Disabled,
            })
        }
        Err(()) => {
            return Err(CollabError::UndoUnavailable {
                reason: collab_types::UndoReason::InvalidMetadata,
            })
        }
        _ => {}
    }
    let mut intervals_by_text: BTreeMap<TextId, Vec<AtomInterval>> = BTreeMap::new();
    for (index, operation) in record.body().operations().iter().enumerate() {
        match operation {
            // An inline atom is undone like an insertion run (ADR-0024 decision 1): a deletion of
            // its one atom if it is still visible.
            Operation::TextInsertRun(TextInsertRun { text_id, .. })
            | Operation::TextInsertInline(TextInsertInline { text_id, .. }) => {
                let operation_id = record.body().operation_id(index)?;
                let text = texts.get(text_id).ok_or(CollabError::InvalidRange)?;
                let intervals = visible_delete_intervals_for_run(text, operation_id);
                if !intervals.is_empty() {
                    intervals_by_text
                        .entry(*text_id)
                        .or_default()
                        .extend(intervals);
                }
            }
            // A created text stays (ADR-0022 decision 2.3): undo removes the atoms that the
            // change inserted, and a change that only creates a text has none to remove.
            Operation::MergeBarrier | Operation::RootTextCreate => {}
            Operation::TextDeleteAtoms(_) => {
                return Err(CollabError::UnsupportedUndo(
                    "durable deletion restore is not frozen",
                ));
            }
            Operation::TextMarkSpan(_) => {
                return Err(CollabError::UnsupportedUndo(
                    "mark undo is not frozen for M1",
                ));
            }
            Operation::CommentCreate(_)
            | Operation::CommentAppendMessage(_)
            | Operation::CommentSetStatus(_) => {
                return Err(CollabError::UnsupportedUndo(
                    "comment undo is not frozen for M1",
                ));
            }
            Operation::ComponentPlacement(_) => {
                return Err(CollabError::UnsupportedUndo(
                    "component placement undo requires explicit placement commands",
                ));
            }
            Operation::RegistryAppend(_) => {
                return Err(CollabError::UnsupportedUndo(
                    "registry append undo is not available: the registry only grows",
                ));
            }
            Operation::ScopePolicySet(_) => {
                return Err(CollabError::UnsupportedUndo(
                    "scope policy undo is not available: scope policy is immutable once set",
                ));
            }
            Operation::ComponentCreate(_) | Operation::ComponentSetField(_) => {
                return Err(CollabError::UnsupportedUndo(
                    "generic component undo (blocks, datasets, and views) is not frozen",
                ));
            }
        }
    }
    let operations = intervals_by_text
        .into_iter()
        .map(|(text_id, mut intervals)| {
            intervals.sort_by_key(|interval| (interval.run_id, interval.start_scalar));
            Operation::TextDeleteAtoms(TextDeleteAtoms { text_id, intervals })
        })
        .collect::<Vec<_>>();
    if operations.is_empty() {
        return Err(CollabError::UnsupportedUndo(
            "target insertion has no visible atoms to delete",
        ));
    }
    Ok(operations)
}

pub(crate) fn visible_delete_intervals_for_run(
    text: &ProductionTextState,
    run_id: OperationId,
) -> Vec<AtomInterval> {
    text.visible_intervals_for_run(run_id)
}

impl DocumentRuntime {
    pub fn undo_change(
        &mut self,
        target_change_id: ChangeId,
        metadata: TransactionMetadata,
    ) -> Result<CommitResult> {
        let result = self.undo_change_deferred_hash(target_change_id, metadata)?;
        Ok(result.with_state_hash(self.state_hash()?))
    }

    pub fn undo_change_deferred_hash(
        &mut self,
        target_change_id: ChangeId,
        metadata: TransactionMetadata,
    ) -> Result<DeferredCommitResult> {
        self.ensure_mutation_capacity()?;
        self.next_sequence
            .checked_add(1)
            .ok_or(CollabError::ActorSequenceExhausted)?;
        let operations =
            undo_operations_for_change(&self.graph, self.texts.as_map(), target_change_id)?;
        let actor_sequence = self.next_sequence;
        let transaction_id = transaction_id_for(self.actor_id, actor_sequence);
        let body = self.new_change_body(ChangeBodyInit {
            document_id: self.document_id,
            scope_id: self.scope_id,
            actor_id: self.actor_id,
            actor_sequence,
            dependencies: self.graph.canonical_dependencies_for_actor(self.actor_id),
            transaction_id,
            metadata: self.resolve_change_metadata(metadata),
            operations: operations.clone(),
        })?;
        let record = ChangeRecord::from_body(body)?;
        let change_id = record.id();
        let outbound_change = record.canonical_bytes().to_vec();
        // Local authors can satisfy remote pending dependencies. Reuse the
        // shared promotion/quarantine/rollback path so the committed patches
        // include every promoted effect, not just the authored commands.
        if !self.graph.pending().is_empty() {
            self.require_local_acceptance(&record)?;
            self.require_local_reserve_on_stage(&record, &operations)?;
            let applied = self.apply_drained_remote_record(record)?;
            return Ok(DeferredCommitResult {
                change_id,
                outbound_change,
                patches: applied.patches,
                created: Vec::new(),
            });
        }
        record.validate_limits(&self.config)?;
        // The diff's "before" values come from the stores before anything is staged, so the patches
        // are computed at edit-size cost against the installed state.
        let mut affected = AffectedKeys::default();
        affected.add_record(&record);
        let mut before = AffectedBefore::default();
        before.capture_record(&record, self.materialized_refs());
        let (stage, staged) = self.stage_authored_checked(&record, &operations)?;
        let rebuilt_before =
            self.finish_authored(record, change_id, actor_sequence, stage, staged)?;
        let patches = match rebuilt_before {
            // A rebuild is not expected after a local change; the full diff covers it.
            Some(rebuilt_before) => diff_materialized_to_patches(
                materialized_state_refs(&rebuilt_before),
                self.materialized_refs(),
                // An undo change holds text deletions only, so a rebuild after it cannot change a
                // placement, and no mark is added or removed: both sides read the one graph.
                None,
                (&self.graph, &self.graph),
            )?,
            None => diff_affected_before_to_patches(
                &before,
                self.materialized_refs(),
                &affected,
                None,
                &GraphCausalContext::new(&self.graph),
            ),
        };
        Ok(DeferredCommitResult {
            change_id,
            outbound_change,
            patches,
            created: Vec::new(),
        })
    }
}
