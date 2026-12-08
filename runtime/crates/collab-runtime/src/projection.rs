//! Instance-scoped, hash-optional projection contract (ADR-0015).

use super::*;
#[cfg(test)]
use collab_types::ResyncReason;
use collab_types::{AnchoredTextCommand, CanonicalValue, UndoCapability, UndoReason};
pub use collab_types::{
    BatchDisposition, PatchBatchV1, ProjectionCursor, ProjectionDiagnostic, ProjectionInstance,
    ProjectionRevision,
};

#[derive(Debug)]
pub(crate) struct ProjectionState {
    pub(crate) instance: ProjectionInstance,
    pub(crate) revision: u64,
}
impl Default for ProjectionState {
    fn default() -> Self {
        Self {
            instance: ProjectionInstance::new(),
            revision: 0,
        }
    }
}
// Public runtime clones are independent streams, not shared renderer handles.
impl Clone for ProjectionState {
    fn clone(&self) -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone)]
pub struct ProjectionSnapshot {
    pub cursor: ProjectionCursor,
    pub snapshot: Snapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateAttestation {
    pub cursor: ProjectionCursor,
    pub canonical_state_epoch: u16,
    pub hash: KernelStateHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionCommand {
    AtRevision {
        cursor: ProjectionCursor,
        command: Command,
    },
    Anchored(AnchoredTextCommand),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionCommitResult {
    pub change_id: ChangeId,
    pub outbound_change: Vec<u8>,
    pub batch: PatchBatchV1,
    pub undo: UndoCapability,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionApplyResult {
    pub accepted_changes: usize,
    pub pending_changes: usize,
    pub batch: PatchBatchV1,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewPatchSet {
    pub patches: Vec<Patch>,
}

/// Opaque candidate used by durable authoring. It cannot be installed on a
/// different or interveningly mutated runtime, even when actor counters match.
#[derive(Debug, Clone)]
pub struct PreparedProjectionCommit {
    origin: ProjectionCursor,
    base_revision: u64,
    next_transaction_handle: u64,
    config: RuntimeConfig,
    actor_id: collab_types::ActorId,
    candidate: DocumentRuntime,
    result: ProjectionCommitResult,
}
impl PreparedProjectionCommit {
    pub fn change_id(&self) -> ChangeId {
        self.result.change_id
    }
    pub fn outbound_change(&self) -> &[u8] {
        &self.result.outbound_change
    }
    /// The identities created by this candidate change, in creation order (ADR-0022 decision 2.1).
    pub fn created_identities(&self) -> Result<Vec<collab_types::CreatedIdentity>> {
        let body = collab_history::ChangeBody::decode_canonical(&self.result.outbound_change)?;
        let creating = self.candidate.creating_operation_ids(
            body.actor_id(),
            body.actor_sequence(),
            body.operations(),
        );
        Ok(self.candidate.created_identities(&creating))
    }
    pub fn preview(&self) -> PreviewPatchSet {
        PreviewPatchSet {
            patches: self.result.batch.patches.clone(),
        }
    }
    /// Hash of a private candidate, not an attestation of installed state.
    pub fn candidate_state_hash(&self) -> Result<KernelStateHash> {
        self.candidate.state_hash()
    }
}

impl DocumentRuntime {
    pub(crate) fn ensure_mutation_capacity(&self) -> Result<()> {
        self.ensure_not_sealed()?;
        self.revision
            .checked_add(1)
            .ok_or(CollabError::RevisionExhausted)?;
        self.projection
            .revision
            .checked_add(1)
            .ok_or(CollabError::RevisionExhausted)?;
        Ok(())
    }

    /// Finish restoration before publishing a handle. Old projection cursors
    /// and transaction previews belong to the consumed handle, not this stream.
    pub fn into_fresh_projection(mut self) -> Self {
        self.projection = ProjectionState::default();
        self.open_transactions.clear();
        self
    }

    pub fn projection_cursor(&self) -> ProjectionCursor {
        ProjectionCursor::new(
            self.projection.instance.clone(),
            ProjectionRevision(self.projection.revision),
        )
    }
    pub fn projection_snapshot(&self) -> ProjectionSnapshot {
        ProjectionSnapshot {
            cursor: self.projection_cursor(),
            snapshot: self.current_snapshot(),
        }
    }
    pub fn attest_state(&self) -> Result<StateAttestation> {
        Ok(StateAttestation {
            cursor: self.projection_cursor(),
            canonical_state_epoch: collab_snapshot::CANONICAL_STATE_EPOCH,
            hash: self.state_hash()?,
        })
    }
    fn check_cursor(&self, cursor: &ProjectionCursor) -> Result<()> {
        if cursor.instance() != &self.projection.instance {
            return Err(CollabError::ProjectionInstanceMismatch);
        }
        if cursor.revision().0 != self.projection.revision {
            return Err(CollabError::StaleProjectionRevision {
                expected: cursor.revision().0,
                actual: self.projection.revision,
            });
        }
        Ok(())
    }
    fn checked_command(&self, command: &ProjectionCommand) -> Result<Command> {
        match command {
            ProjectionCommand::AtRevision { cursor, command } => {
                self.check_cursor(cursor)?;
                Ok(command.clone())
            }
            ProjectionCommand::Anchored(command) => {
                Ok(Command::AnchoredText(Box::new(command.clone())))
            }
        }
    }
    fn make_batch(
        &self,
        base: ProjectionRevision,
        patches: Vec<Patch>,
        diagnostics: Vec<ProjectionDiagnostic>,
    ) -> PatchBatchV1 {
        PatchBatchV1 {
            batch_version: 1,
            patch_format_version: 1,
            instance: self.projection.instance.clone(),
            base_revision: base,
            revision: ProjectionRevision(self.projection.revision),
            patches,
            diagnostics,
        }
    }
    pub(crate) fn build_projected_commit_result(
        &self,
        base: ProjectionRevision,
        result: DeferredCommitResult,
        previous_quarantine: &BTreeSet<ChangeId>,
    ) -> ProjectionCommitResult {
        self.projected_commit(base, result, previous_quarantine)
    }

    fn projected_commit(
        &self,
        base: ProjectionRevision,
        result: DeferredCommitResult,
        previous_quarantine: &BTreeSet<ChangeId>,
    ) -> ProjectionCommitResult {
        ProjectionCommitResult {
            change_id: result.change_id,
            outbound_change: result.outbound_change,
            undo: self.undo_status(result.change_id),
            batch: self.make_batch(
                base,
                result.patches,
                self.projection_diagnostics(previous_quarantine),
            ),
        }
    }

    fn projection_diagnostics(&self, previous: &BTreeSet<ChangeId>) -> Vec<ProjectionDiagnostic> {
        let mut diagnostics = Vec::new();
        if !self.graph.pending().is_empty() {
            diagnostics.push(ProjectionDiagnostic::PendingDependencies {
                count: self.graph.pending().len(),
            });
        }
        let changes: Vec<_> = self
            .graph
            .quarantined()
            .difference(previous)
            .copied()
            .collect();
        if !changes.is_empty() {
            diagnostics.push(ProjectionDiagnostic::Quarantined { changes });
        }
        diagnostics
    }

    pub fn transact_projected(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[ProjectionCommand],
    ) -> Result<ProjectionCommitResult> {
        let commands = commands
            .iter()
            .map(|c| self.checked_command(c))
            .collect::<Result<Vec<_>>>()?;
        let base = self.projection_cursor().revision();
        let previous = self.graph.quarantined().clone();
        let result = self.transact_deferred_hash(metadata, &commands)?;
        Ok(self.projected_commit(base, result, &previous))
    }
    pub fn execute_projected(
        &mut self,
        handle: TransactionHandle,
        command: &ProjectionCommand,
    ) -> Result<PreviewPatchSet> {
        let command = self.checked_command(command)?;
        Ok(PreviewPatchSet {
            patches: self.execute(handle, command)?.patches,
        })
    }
    pub fn commit_projected(
        &mut self,
        handle: TransactionHandle,
    ) -> Result<ProjectionCommitResult> {
        let base = self.projection_cursor().revision();
        let previous = self.graph.quarantined().clone();
        let result = self.commit_deferred_hash(handle)?;
        Ok(self.projected_commit(base, result, &previous))
    }
    pub fn apply_projected(&mut self, bytes: &[u8]) -> Result<ProjectionApplyResult> {
        let record = ChangeRecord::decode_with_config(bytes, &self.config)?;
        let input = record.id();
        let actor = record.body().actor_id();
        let sequence = record.body().actor_sequence();
        let previous = self.graph.quarantined().clone();
        let base = self.projection_cursor().revision();
        let result = self.apply_change_record_deferred_hash(record)?;
        let mut diagnostics = Vec::new();
        if result.pending_changes != 0 {
            diagnostics.push(ProjectionDiagnostic::PendingDependencies {
                count: result.pending_changes,
            });
        }
        if let Some(canonical) = self.graph.change_id_for_actor_clock(actor, sequence) {
            if canonical != input && self.graph.quarantined().contains(&input) {
                diagnostics.push(ProjectionDiagnostic::ActorFork {
                    actor_id: actor,
                    canonical,
                    quarantined: input,
                });
            }
        }
        let changes: Vec<_> = self
            .graph
            .quarantined()
            .difference(&previous)
            .copied()
            .collect();
        if !changes.is_empty() {
            diagnostics.push(ProjectionDiagnostic::Quarantined { changes });
        }
        Ok(ProjectionApplyResult {
            accepted_changes: result.accepted_changes,
            pending_changes: result.pending_changes,
            batch: self.make_batch(base, result.patches, diagnostics),
        })
    }
    pub fn apply_changes_projected<I, B>(&mut self, changes: I) -> Result<ProjectionApplyResult>
    where
        I: IntoIterator<Item = B>,
        B: AsRef<[u8]>,
    {
        self.ensure_not_sealed()?;
        let base = self.projection_cursor().revision();
        let mut iter = changes.into_iter().peekable();
        if iter.peek().is_none() {
            let pending_changes = self.graph.pending().len() + self.queued_remote_changes.len();
            let mut diagnostics = Vec::new();
            if pending_changes != 0 {
                diagnostics.push(ProjectionDiagnostic::PendingDependencies {
                    count: pending_changes,
                });
            }
            return Ok(ProjectionApplyResult {
                accepted_changes: 0,
                pending_changes,
                batch: self.make_batch(base, Vec::new(), diagnostics),
            });
        }
        let previous = self.graph.quarantined().clone();
        let config = self.config;
        let mut accepted_changes = 0_usize;
        let mut inputs = Vec::new();
        let patches = {
            let mut batch = self.begin_silent_record_batch();
            for bytes in iter {
                let record = ChangeRecord::decode_with_config(bytes.as_ref(), &config)?;
                inputs.push((
                    record.id(),
                    record.body().actor_id(),
                    record.body().actor_sequence(),
                ));
                let step = batch.apply(std::sync::Arc::new(record))?;
                accepted_changes += step.accepted_changes;
            }
            batch.commit_with_patches()?
        };
        let pending_changes = self.graph.pending().len() + self.queued_remote_changes.len();
        let mut diagnostics = Vec::new();
        if pending_changes != 0 {
            diagnostics.push(ProjectionDiagnostic::PendingDependencies {
                count: pending_changes,
            });
        }
        for (input, actor, sequence) in inputs {
            if let Some(canonical) = self.graph.change_id_for_actor_clock(actor, sequence) {
                if canonical != input && self.graph.quarantined().contains(&input) {
                    let diag = ProjectionDiagnostic::ActorFork {
                        actor_id: actor,
                        canonical,
                        quarantined: input,
                    };
                    if !diagnostics.contains(&diag) {
                        diagnostics.push(diag);
                    }
                }
            }
        }
        let changes: Vec<_> = self
            .graph
            .quarantined()
            .difference(&previous)
            .copied()
            .collect();
        if !changes.is_empty() {
            diagnostics.push(ProjectionDiagnostic::Quarantined { changes });
        }
        Ok(ProjectionApplyResult {
            accepted_changes,
            pending_changes,
            batch: self.make_batch(base, patches, diagnostics),
        })
    }
    pub fn undo_projected(
        &mut self,
        change: ChangeId,
        metadata: TransactionMetadata,
    ) -> Result<ProjectionCommitResult> {
        let capability = self.undo_status(change);
        if !capability.effective {
            return Err(CollabError::UndoUnavailable {
                reason: capability.reason,
            });
        }
        let base = self.projection_cursor().revision();
        let previous = self.graph.quarantined().clone();
        let result = self.undo_change_deferred_hash(change, metadata)?;
        Ok(self.projected_commit(base, result, &previous))
    }

    pub fn prepare_projected(
        &self,
        metadata: TransactionMetadata,
        commands: &[ProjectionCommand],
    ) -> Result<PreparedProjectionCommit> {
        self.ensure_not_sealed()?;
        if !self.open_transactions.is_empty() {
            return Err(CollabError::StaleTransaction);
        }
        let mut candidate = self.clone();
        candidate.projection = ProjectionState {
            instance: self.projection.instance.clone(),
            revision: self.projection.revision,
        };
        let result = candidate.transact_projected(metadata, commands)?;
        Ok(PreparedProjectionCommit {
            origin: self.projection_cursor(),
            base_revision: self.revision,
            next_transaction_handle: self.next_transaction_handle,
            config: self.config,
            actor_id: self.actor_id,
            candidate,
            result,
        })
    }
    pub fn validate_prepared_projection(&self, prepared: &PreparedProjectionCommit) -> Result<()> {
        self.ensure_not_sealed()?;
        self.check_cursor(&prepared.origin)?;
        if self.revision != prepared.base_revision
            || self.config != prepared.config
            || self.actor_id != prepared.actor_id
            || self.next_transaction_handle != prepared.next_transaction_handle
            || !self.open_transactions.is_empty()
        {
            return Err(CollabError::StaleTransaction);
        }
        Ok(())
    }
    pub fn install_prepared_projection(
        &mut self,
        mut prepared: PreparedProjectionCommit,
    ) -> Result<ProjectionCommitResult> {
        self.validate_prepared_projection(&prepared)?;
        // Cloning the opaque candidate may fork its internal runtime identity.
        // Only this checked installation can restore the originating stream.
        prepared.candidate.projection = ProjectionState {
            instance: self.projection.instance.clone(),
            revision: prepared.result.batch.revision.0,
        };
        *self = prepared.candidate;
        Ok(prepared.result)
    }

    pub fn undo_status(&self, id: ChangeId) -> UndoCapability {
        let Some(record) = self.graph.record(&id) else {
            return undo_capability(
                None,
                if self.graph.contains_change(&id) {
                    UndoReason::HistoryCompacted
                } else {
                    UndoReason::UnknownChange
                },
            );
        };
        if !self.graph.accepted().contains_key(&id) {
            return undo_capability(None, UndoReason::UnknownChange);
        }
        let requested = match undo_intent(record.body().metadata()) {
            Ok(value) => value,
            Err(()) => return undo_capability(None, UndoReason::InvalidMetadata),
        };
        if requested == Some(false) {
            return undo_capability(requested, UndoReason::Disabled);
        }
        if record.body().operations().iter().any(|op| {
            !matches!(
                op,
                Operation::TextInsertRun(_)
                    | Operation::TextInsertInline(_)
                    | Operation::MergeBarrier
                    | Operation::RootTextCreate
            )
        }) {
            return undo_capability(requested, UndoReason::UnsupportedOperations);
        }
        let has_effect = record
            .body()
            .operations()
            .iter()
            .enumerate()
            .any(|(index, op)| {
                let (Operation::TextInsertRun(TextInsertRun { text_id, .. })
                | Operation::TextInsertInline(TextInsertInline { text_id, .. })) = op
                else {
                    return false;
                };
                let Ok(run) = record.body().operation_id(index) else {
                    return false;
                };
                self.texts
                    .get(text_id)
                    .is_some_and(|text| !visible_delete_intervals_for_run(text, run).is_empty())
            });
        undo_capability(
            requested,
            if has_effect {
                UndoReason::Available
            } else {
                UndoReason::NoVisibleEffect
            },
        )
    }
}

fn undo_capability(requested: Option<bool>, reason: UndoReason) -> UndoCapability {
    UndoCapability {
        requested,
        effective: reason == UndoReason::Available,
        reason,
    }
}

pub(crate) fn undo_intent(metadata: &ChangeMetadata) -> std::result::Result<Option<bool>, ()> {
    let Some(CanonicalValue::Map(entries)) = &metadata.extension else {
        return Ok(None);
    };
    let Some((_, value)) = entries
        .iter()
        .find(|(key, _)| key == &CanonicalValue::Text("arcanine.undo".into()))
    else {
        return Ok(None);
    };
    match value {
        CanonicalValue::Array(values)
            if values.len() == 2 && values[0] == CanonicalValue::Int(1) =>
        {
            match values[1] {
                CanonicalValue::Bool(value) => Ok(Some(value)),
                _ => Err(()),
            }
        }
        _ => Err(()),
    }
}

pub(crate) fn known_record(graph: &ChangeGraph, id: &ChangeId) -> bool {
    graph.contains_change(id)
        || graph.pending().contains_key(id)
        || graph.quarantined().contains(id)
}

pub(crate) fn resolve_anchored_command(
    command: &AnchoredTextCommand,
    reads: MaterializedCowReads<'_>,
) -> Result<Command> {
    let resolve = |anchor: &collab_types::TextAnchor| -> Result<usize> {
        let text = reads
            .texts
            .get(&anchor.text_id)
            .ok_or(CollabError::InvalidAnchor)?;
        text.validate_anchor(anchor)?;
        text.resolve_anchor_scalar(anchor)
    };
    let range = |range: &TextRange| -> Result<(TextId, usize, usize)> {
        if range.start.text_id != range.end.text_id {
            return Err(CollabError::InvalidAnchor);
        }
        let start = resolve(&range.start)?;
        let end = resolve(&range.end)?;
        if start >= end {
            return Err(CollabError::InvalidRange);
        }
        Ok((range.start.text_id, start, end))
    };
    Ok(match command {
        AnchoredTextCommand::Insert { anchor, text } => Command::InsertText {
            text_id: anchor.text_id,
            scalar_index: resolve(anchor)?,
            text: text.clone(),
        },
        AnchoredTextCommand::Delete { range: target } => {
            let (text_id, start_scalar, end_scalar) = range(target)?;
            Command::DeleteText {
                text_id,
                start_scalar,
                end_scalar,
            }
        }
        AnchoredTextCommand::SetMark {
            range: target,
            key,
            value,
            boundary_mode,
        } => {
            let (text_id, start_scalar, end_scalar) = range(target)?;
            Command::SetMark {
                text_id,
                start_scalar,
                end_scalar,
                key: key.clone(),
                value: value.clone(),
                boundary_mode: *boundary_mode,
            }
        }
        AnchoredTextCommand::ClearMark {
            range: target,
            key,
            boundary_mode,
        } => {
            let (text_id, start_scalar, end_scalar) = range(target)?;
            Command::ClearMark {
                text_id,
                start_scalar,
                end_scalar,
                key: key.clone(),
                boundary_mode: *boundary_mode,
            }
        }
        AnchoredTextCommand::Comment {
            range: target,
            body,
            created_by,
            quoted_context,
        } => {
            let (text_id, start_scalar, end_scalar) = range(target)?;
            Command::CreateTextComment {
                text_id,
                start_scalar,
                end_scalar,
                body: body.clone(),
                created_by: created_by.clone(),
                quoted_context: quoted_context.clone(),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_types::{ActorId, AnchorAssociation, TextAnchor};

    fn runtime(actor: u8) -> DocumentRuntime {
        DocumentRuntime::new(
            DocumentId::default(),
            ScopeId::default(),
            ActorId::from_bytes([actor; 16]),
        )
    }
    /// The root text that the first change of `actor` creates (ADR-0022 decision 2.3): the
    /// identity is derived from the OperationId of its operation 36, so a host that puts the
    /// creation first in the first change of an actor names it in that same change (rule I4).
    fn first_root_of(actor: ActorId) -> TextId {
        collab_history::root_text_id_for_create(OperationId::new(actor, 1, 0).unwrap()).unwrap()
    }
    /// The text of every document of this module: the root text that actor 1 creates first.
    fn doc_text() -> TextId {
        first_root_of(ActorId::from_bytes([1; 16]))
    }
    fn insert(index: usize, text: &str) -> Command {
        Command::InsertText {
            text_id: doc_text(),
            scalar_index: index,
            text: text.into(),
        }
    }
    /// The commands of a first change that creates the root text and then runs `command`.
    fn with_root_text(cursor: &ProjectionCursor, command: Command) -> Vec<ProjectionCommand> {
        vec![
            ProjectionCommand::AtRevision {
                cursor: cursor.clone(),
                command: Command::CreateRootText,
            },
            ProjectionCommand::AtRevision {
                cursor: cursor.clone(),
                command,
            },
        ]
    }
    /// The first edit of a document: creates its root text and inserts `body` in one change.
    fn edit_first(runtime: &mut DocumentRuntime, body: &str) -> ProjectionCommitResult {
        let cursor = runtime.projection_cursor();
        let command = Command::InsertText {
            text_id: first_root_of(runtime.actor_id()),
            scalar_index: 0,
            text: body.into(),
        };
        runtime
            .transact_projected(
                TransactionMetadata::default(),
                &with_root_text(&cursor, command),
            )
            .unwrap()
    }
    fn edit(runtime: &mut DocumentRuntime, command: Command) -> ProjectionCommitResult {
        runtime
            .transact_projected(
                TransactionMetadata::default(),
                &[ProjectionCommand::AtRevision {
                    cursor: runtime.projection_cursor(),
                    command,
                }],
            )
            .unwrap()
    }
    fn anchor(
        runtime: &DocumentRuntime,
        index: usize,
        association: AnchorAssociation,
    ) -> TextAnchor {
        runtime
            .text(doc_text())
            .unwrap()
            .anchor_at(index, association)
            .unwrap()
    }

    #[test]
    fn batches_detect_loss_order_versions_and_foreign_instances() {
        let mut author = runtime(1);
        let mut cursor = author.projection_cursor();
        let first = edit_first(&mut author, "a");
        let second = edit(&mut author, insert(1, "b"));
        assert_eq!(first.batch.base_revision, ProjectionRevision(0));
        assert_eq!(first.batch.revision, ProjectionRevision(1));
        let saved = cursor.clone();
        assert!(matches!(
            cursor.advance(&second.batch),
            Err(CollabError::ResyncRequired {
                reason: ResyncReason::SequenceMismatch
            })
        ));
        assert_eq!(cursor, saved);
        assert_eq!(
            cursor.advance(&first.batch).unwrap(),
            BatchDisposition::Apply
        );
        assert_eq!(
            cursor.advance(&second.batch).unwrap(),
            BatchDisposition::Apply
        );
        assert_eq!(
            cursor.advance(&first.batch).unwrap(),
            BatchDisposition::IgnoredOld
        );
        let mut wrong = second.batch.clone();
        wrong.batch_version = 2;
        assert!(matches!(
            cursor.classify(&wrong),
            Err(CollabError::ResyncRequired {
                reason: ResyncReason::UnsupportedVersion
            })
        ));
        wrong = second.batch.clone();
        wrong.revision = ProjectionRevision(8);
        assert!(matches!(
            cursor.classify(&wrong),
            Err(CollabError::ResyncRequired {
                reason: ResyncReason::InvalidBatch
            })
        ));
        let clone = author.clone();
        assert_eq!(clone.projection_cursor().revision(), ProjectionRevision(0));
        assert!(matches!(
            clone.projection_cursor().classify(&first.batch),
            Err(CollabError::ResyncRequired {
                reason: ResyncReason::DifferentInstance
            })
        ));
        let snapshot = author.projection_snapshot();
        cursor = snapshot.cursor;
        assert_eq!(cursor, author.projection_cursor());
        let restored = DocumentRuntime::from_snapshot(
            snapshot.snapshot.validate().unwrap(),
            ActorId::from_bytes([2; 16]),
        )
        .unwrap();
        assert_eq!(
            restored.projection_cursor().revision(),
            ProjectionRevision(0)
        );
        assert_ne!(restored.projection_cursor().instance(), cursor.instance());
    }

    #[test]
    fn pending_quarantine_and_silent_batches_advance_once_and_redelivery_does_not() {
        let mut author = runtime(1);
        let first = edit_first(&mut author, "a");
        let second = edit(&mut author, insert(1, "b"));
        let mut receiver = runtime(2);
        let pending = receiver.apply_projected(&second.outbound_change).unwrap();
        assert_eq!(pending.batch.revision, ProjectionRevision(0));
        assert!(pending.batch.patches.is_empty());
        assert_eq!(
            pending.batch.diagnostics,
            vec![ProjectionDiagnostic::PendingDependencies { count: 1 }]
        );
        assert_eq!(
            receiver
                .apply_projected(&second.outbound_change)
                .unwrap()
                .batch
                .revision,
            ProjectionRevision(0)
        );
        let promoted = receiver.apply_projected(&first.outbound_change).unwrap();
        assert_eq!(promoted.accepted_changes, 2);
        assert_eq!(promoted.batch.revision, ProjectionRevision(1));
        let mut batched = runtime(3);
        {
            let mut batch = batched.begin_silent_record_batch();
            batch
                .apply(Arc::new(
                    ChangeRecord::decode(&first.outbound_change).unwrap(),
                ))
                .unwrap();
            batch
                .apply(Arc::new(
                    ChangeRecord::decode(&second.outbound_change).unwrap(),
                ))
                .unwrap();
            batch.commit();
        }
        assert_eq!(
            batched.projection_cursor().revision(),
            ProjectionRevision(1)
        );
        {
            let mut batch = batched.begin_silent_record_batch();
            batch
                .apply(Arc::new(
                    ChangeRecord::decode(&first.outbound_change).unwrap(),
                ))
                .unwrap();
            batch.commit();
        }
        assert_eq!(
            batched.projection_cursor().revision(),
            ProjectionRevision(1)
        );
        let cursor = batched.projection_cursor();
        batched.compact_proven_history().unwrap();
        assert_eq!(batched.projection_cursor(), cursor);
        assert_eq!(
            batched.undo_status(first.change_id).reason,
            UndoReason::HistoryCompacted
        );

        let other = edit_first(&mut runtime(1), "fork");
        let (winner, loser) = if first.change_id < other.change_id {
            (&first, &other)
        } else {
            (&other, &first)
        };
        let mut fork_receiver = runtime(4);
        fork_receiver
            .apply_projected(&winner.outbound_change)
            .unwrap();
        let quarantined = fork_receiver
            .apply_projected(&loser.outbound_change)
            .unwrap();
        assert_eq!(quarantined.batch.revision, ProjectionRevision(2));
        assert!(quarantined
            .batch
            .diagnostics
            .contains(&ProjectionDiagnostic::ActorFork {
                actor_id: ActorId::from_bytes([1; 16]),
                canonical: winner.change_id,
                quarantined: loser.change_id
            }));
        let duplicate = fork_receiver
            .apply_projected(&loser.outbound_change)
            .unwrap();
        assert_eq!(duplicate.batch.base_revision, duplicate.batch.revision);
        assert!(duplicate.batch.patches.is_empty());
    }

    #[test]
    fn stale_indexes_reject_atomically_while_anchors_follow_concurrent_text() {
        let mut author = runtime(1);
        edit_first(&mut author, "abc");
        let range = TextRange {
            start: anchor(&author, 1, AnchorAssociation::AfterConcurrent),
            end: anchor(&author, 2, AnchorAssociation::BeforeConcurrent),
        };
        let old = author.projection_cursor();
        let mut peer = author.clone();
        peer.set_actor(ActorId::from_bytes([2; 16]));
        let concurrent = edit(&mut peer, insert(0, "X"));
        author.apply_projected(&concurrent.outbound_change).unwrap();
        let saved = author.current_snapshot().snapshot_blob_bytes().unwrap();
        let cursor = author.projection_cursor();
        assert!(matches!(
            author.transact_projected(
                TransactionMetadata::default(),
                &[ProjectionCommand::AtRevision {
                    cursor: old,
                    command: insert(1, "bad")
                }]
            ),
            Err(CollabError::StaleProjectionRevision { .. })
        ));
        assert_eq!(author.projection_cursor(), cursor);
        assert_eq!(
            author.current_snapshot().snapshot_blob_bytes().unwrap(),
            saved
        );
        author
            .transact_projected(
                TransactionMetadata::default(),
                &[ProjectionCommand::Anchored(AnchoredTextCommand::Delete {
                    range,
                })],
            )
            .unwrap();
        assert_eq!(author.visible_text(doc_text()), "Xac");
        let invalid = TextRange {
            start: range.end,
            end: range.start,
        };
        let cursor = author.projection_cursor();
        assert!(author
            .transact_projected(
                TransactionMetadata::default(),
                &[ProjectionCommand::Anchored(AnchoredTextCommand::Delete {
                    range: invalid
                })]
            )
            .is_err());
        assert_eq!(author.projection_cursor(), cursor);
    }

    #[test]
    fn clear_marks_reuse_the_existing_operation_and_explicit_associations() {
        for boundary_mode in [
            MarkBoundaryMode::Fixed,
            MarkBoundaryMode::Expanding,
            MarkBoundaryMode::Explicit,
        ] {
            let mut author = runtime(1);
            edit_first(&mut author, "abc");
            edit(
                &mut author,
                Command::SetMark {
                    text_id: doc_text(),
                    start_scalar: 0,
                    end_scalar: 3,
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode,
                },
            );
            let range = TextRange {
                start: anchor(&author, 0, AnchorAssociation::BeforeConcurrent),
                end: anchor(&author, 3, AnchorAssociation::AfterConcurrent),
            };
            let cleared = author
                .transact_projected(
                    TransactionMetadata::default(),
                    &[ProjectionCommand::Anchored(
                        AnchoredTextCommand::ClearMark {
                            range,
                            key: "core.bold".into(),
                            boundary_mode,
                        },
                    )],
                )
                .unwrap();
            let record = ChangeRecord::decode(&cleared.outbound_change).unwrap();
            let Operation::TextMarkSpan(span) = &record.body().operations()[0] else {
                panic!("clear must use mark span")
            };
            assert_eq!(span.value, MarkValue::Clear);
            assert_eq!(span.boundary_mode, boundary_mode);
            if boundary_mode == MarkBoundaryMode::Explicit {
                assert_eq!(span.start.association, range.start.association);
                assert_eq!(span.end.association, range.end.association);
            }
            assert!(author
                .projected_mark_ranges(doc_text(), "core.bold")
                .unwrap()
                .is_empty());
            assert!(matches!(
                cleared.batch.patches.as_slice(),
                [Patch::MarksChanged { .. }]
            ));
        }
    }

    #[test]
    fn previews_are_uncommitted_and_transaction_errors_are_typed() {
        let mut author = runtime(1);
        let handle = author
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let cursor = author.projection_cursor();
        author
            .execute_projected(
                handle,
                &ProjectionCommand::AtRevision {
                    cursor: cursor.clone(),
                    command: Command::CreateRootText,
                },
            )
            .unwrap();
        let preview = author
            .execute_projected(
                handle,
                &ProjectionCommand::AtRevision {
                    cursor: cursor.clone(),
                    command: insert(0, "a"),
                },
            )
            .unwrap();
        assert!(!preview.patches.is_empty());
        assert_eq!(author.projection_cursor(), cursor);
        assert_eq!(author.visible_text(doc_text()), "");
        author.commit_projected(handle).unwrap();
        assert_eq!(
            author.commit_projected(handle).unwrap_err(),
            CollabError::UnknownTransaction
        );
        let stale = author
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        edit(&mut author, insert(1, "b"));
        assert_eq!(
            author
                .execute_projected(
                    stale,
                    &ProjectionCommand::AtRevision {
                        cursor: author.projection_cursor(),
                        command: insert(2, "c")
                    }
                )
                .unwrap_err(),
            CollabError::StaleTransaction
        );
        assert_eq!(
            author.commit_projected(stale).unwrap_err(),
            CollabError::EmptyOperations
        );
    }

    #[test]
    fn exhaustion_rejects_before_mutation_but_allows_duplicate_delivery() {
        let mut author = runtime(1);
        let first = edit_first(&mut author, "a");
        author.projection.revision = u64::MAX;
        author.revision = u64::MAX;
        let cursor = author.projection_cursor();
        let saved = author.current_snapshot().snapshot_blob_bytes().unwrap();
        let handle_counter = author.next_transaction_handle;
        assert_eq!(
            author
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[insert(1, "b"), insert(2, "c")]
                )
                .unwrap_err(),
            CollabError::RevisionExhausted
        );
        assert!(author.open_transactions.is_empty());
        assert_eq!(author.next_transaction_handle, handle_counter);
        assert_eq!(
            author
                .transact_projected(
                    TransactionMetadata::default(),
                    &[ProjectionCommand::AtRevision {
                        cursor: cursor.clone(),
                        command: insert(1, "b")
                    }]
                )
                .unwrap_err(),
            CollabError::RevisionExhausted
        );
        let duplicate = author.apply_projected(&first.outbound_change).unwrap();
        assert_eq!(duplicate.batch.base_revision, duplicate.batch.revision);
        let remote = edit_first(&mut runtime(2), "x");
        assert_eq!(
            author.apply_projected(&remote.outbound_change).unwrap_err(),
            CollabError::RevisionExhausted
        );
        assert_eq!(author.projection_cursor(), cursor);
        assert_eq!(
            author.current_snapshot().snapshot_blob_bytes().unwrap(),
            saved
        );
    }

    #[test]
    fn projection_never_hashes_unless_attestation_is_requested() {
        let mut author = runtime(1);
        let initial_calls = super::super::STATE_HASH_CALLS.with(|calls| calls.get());
        let first = edit_first(&mut author, "a");
        let _snapshot = author.projection_snapshot();
        let mut peer = runtime(2);
        peer.apply_projected(&first.outbound_change).unwrap();
        author
            .undo_projected(first.change_id, TransactionMetadata::default())
            .unwrap();
        assert_eq!(
            super::super::STATE_HASH_CALLS.with(|calls| calls.get()),
            initial_calls
        );
        let attestation = author.attest_state().unwrap();
        assert_eq!(attestation.cursor, author.projection_cursor());
        assert_eq!(
            attestation.hash,
            author.current_snapshot().state_hash().unwrap()
        );
        assert_eq!(
            super::super::STATE_HASH_CALLS.with(|calls| calls.get()),
            initial_calls + 1
        );
    }

    #[test]
    fn prepared_candidate_preserves_origin_and_rejects_intervening_work() {
        let mut author = runtime(1);
        let cursor = author.projection_cursor();
        let prepared = author
            .prepare_projected(
                TransactionMetadata::default(),
                &with_root_text(&cursor, insert(0, "a")),
            )
            .unwrap();
        let mut foreign = author.clone();
        assert!(matches!(
            foreign.install_prepared_projection(prepared.clone()),
            Err(CollabError::ProjectionInstanceMismatch)
        ));
        let result = author.install_prepared_projection(prepared).unwrap();
        assert_eq!(result.batch.instance, *cursor.instance());
        assert_eq!(author.projection_cursor().instance(), cursor.instance());
        let prepared = author
            .prepare_projected(
                TransactionMetadata::default(),
                &[ProjectionCommand::AtRevision {
                    cursor: author.projection_cursor(),
                    command: insert(1, "b"),
                }],
            )
            .unwrap();
        edit(&mut author, insert(1, "c"));
        assert!(matches!(
            author.install_prepared_projection(prepared),
            Err(CollabError::StaleProjectionRevision { .. })
        ));
        assert_eq!(author.visible_text(doc_text()), "ac");
    }
    #[test]
    fn local_commit_batches_include_promoted_remote_effects_and_quarantine_failures() {
        let mut predictor = runtime(1);
        let local = edit_first(&mut predictor, "a");
        let mut remote = runtime(2);
        remote.apply_projected(&local.outbound_change).unwrap();
        let dependent = edit(&mut remote, insert(1, "b"));
        let record = ChangeRecord::decode(&dependent.outbound_change).unwrap();
        let mut operations = record.body().operations().to_vec();
        let Operation::TextInsertRun(insert) = &mut operations[0] else {
            unreachable!()
        };
        insert.text_id = TextId::from_bytes([9; 16]);
        let bad = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: ActorId::from_bytes([2; 16]),
                actor_sequence: 1,
                dependencies: vec![local.change_id],
                transaction_id: record.body().transaction_id(),
                metadata: record.body().metadata().clone(),
                operations,
            })
            .unwrap(),
        )
        .unwrap();
        for (pending, expected) in [
            (dependent.outbound_change.as_slice(), "ab"),
            (bad.canonical_bytes(), "a"),
        ] {
            let mut receiver = runtime(1);
            receiver.apply_projected(pending).unwrap();
            let committed = edit_first(&mut receiver, "a");
            assert_eq!(committed.change_id, local.change_id);
            assert_eq!(receiver.visible_text(doc_text()), expected);
            assert_eq!(
                committed.batch.patches,
                vec![Patch::TextInserted {
                    text_id: doc_text(),
                    range: Utf16Range::new(0, expected.len()),
                    text: expected.into()
                }]
            );
            assert_eq!(committed.batch.revision, ProjectionRevision(1));
            assert!(receiver.graph().pending().is_empty());
        }
    }
    #[test]
    fn undo_intent_is_effective_and_absent_intent_remains_supported() {
        let mut author = runtime(1);
        let disabled = author
            .transact_projected(
                TransactionMetadata {
                    undoable: false,
                    ..Default::default()
                },
                &with_root_text(&author.projection_cursor(), insert(0, "seed")),
            )
            .unwrap();
        assert_eq!(
            disabled.undo,
            undo_capability(Some(false), UndoReason::Disabled)
        );
        let before = author.projection_cursor();
        assert_eq!(
            author
                .undo_projected(disabled.change_id, TransactionMetadata::default())
                .unwrap_err(),
            CollabError::UndoUnavailable {
                reason: UndoReason::Disabled
            }
        );
        assert_eq!(
            author
                .undo_change(disabled.change_id, TransactionMetadata::default())
                .unwrap_err(),
            CollabError::UndoUnavailable {
                reason: UndoReason::Disabled
            }
        );
        assert_eq!(author.projection_cursor(), before);
        let enabled = edit(&mut author, insert(4, "a"));
        assert_eq!(
            enabled.undo,
            undo_capability(Some(true), UndoReason::Available)
        );
        author
            .undo_projected(enabled.change_id, TransactionMetadata::default())
            .unwrap();
        assert_eq!(
            author.undo_status(enabled.change_id).reason,
            UndoReason::NoVisibleEffect
        );
        let marked = edit(
            &mut author,
            Command::ClearMark {
                text_id: doc_text(),
                start_scalar: 0,
                end_scalar: 1,
                key: "core.bold".into(),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        );
        assert_eq!(marked.undo.reason, UndoReason::UnsupportedOperations);
        assert_eq!(
            author.undo_status(ChangeId::from_bytes([9; 32])).reason,
            UndoReason::UnknownChange
        );

        let fresh = edit_first(&mut runtime(8), "plain");
        let record = ChangeRecord::decode(&fresh.outbound_change).unwrap();
        for (extension, expected) in [
            (None, UndoReason::Available),
            (
                Some(CanonicalValue::Map(vec![(
                    CanonicalValue::Text("arcanine.undo".into()),
                    CanonicalValue::Array(vec![CanonicalValue::Int(2), CanonicalValue::Bool(true)]),
                )])),
                UndoReason::InvalidMetadata,
            ),
        ] {
            let mut metadata = record.body().metadata().clone();
            metadata.extension = extension;
            let without_intent = ChangeRecord::from_body(
                ChangeBody::new(ChangeBodyInit {
                    document_id: record.body().document_id(),
                    scope_id: record.body().scope_id(),
                    actor_id: record.body().actor_id(),
                    actor_sequence: 1,
                    dependencies: Vec::new(),
                    transaction_id: record.body().transaction_id(),
                    metadata,
                    operations: record.body().operations().to_vec(),
                })
                .unwrap(),
            )
            .unwrap();
            let mut receiver = runtime(2);
            receiver
                .apply_projected(without_intent.canonical_bytes())
                .unwrap();
            assert_eq!(receiver.undo_status(without_intent.id()).reason, expected);
            if expected == UndoReason::Available {
                receiver
                    .undo_projected(without_intent.id(), TransactionMetadata::default())
                    .unwrap();
                assert_eq!(receiver.visible_text(doc_text()), "");
            }
        }
    }

    #[test]
    fn transaction_identity_includes_every_actor_byte() {
        let mut a = [0; 16];
        a[15] = 1;
        let mut b = a;
        b[15] = 2;
        assert_ne!(
            transaction_id_for(ActorId::from_bytes(a), 1),
            transaction_id_for(ActorId::from_bytes(b), 1)
        );
        assert_ne!(
            transaction_id_for(ActorId::from_bytes(a), 1),
            transaction_id_for(ActorId::from_bytes(a), 2)
        );
    }

    #[test]
    fn pending_actor_conflict_cannot_be_reported_as_a_local_commit() {
        let mut predictor = runtime(1);
        let expected = edit_first(&mut predictor, "local");
        let body = ChangeRecord::decode(&expected.outbound_change).unwrap();
        let pending = (1u16..=1024)
            .find_map(|nonce| {
                let mut dep = [0; 32];
                dep[..2].copy_from_slice(&nonce.to_be_bytes());
                let record = ChangeRecord::from_body(
                    ChangeBody::new(ChangeBodyInit {
                        document_id: DocumentId::default(),
                        scope_id: ScopeId::default(),
                        actor_id: ActorId::from_bytes([1; 16]),
                        actor_sequence: 1,
                        dependencies: vec![ChangeId::from_bytes(dep)],
                        transaction_id: body.body().transaction_id(),
                        metadata: body.body().metadata().clone(),
                        operations: body.body().operations().to_vec(),
                    })
                    .unwrap(),
                )
                .unwrap();
                (record.id() < expected.change_id).then_some(record)
            })
            .expect("deterministic lower-identity pending fork");
        let mut receiver = runtime(1);
        receiver.apply_projected(pending.canonical_bytes()).unwrap();
        let cursor = receiver.projection_cursor();
        let result = receiver.transact_projected(
            TransactionMetadata::default(),
            &with_root_text(&cursor, insert(0, "local")),
        );
        assert!(matches!(result, Err(CollabError::ActorFork { .. })));
        assert_eq!(receiver.projection_cursor(), cursor);
        assert!(receiver.graph().pending().contains_key(&pending.id()));
        assert!(receiver.graph().quarantined().is_empty());
        assert_eq!(receiver.visible_text(doc_text()), "");
    }
    #[test]
    fn terminal_actor_clock_does_not_wrap_local_reservations() {
        assert_eq!(next_reservation_sequence(0), 1);
        assert_eq!(next_reservation_sequence(u64::MAX - 1), u64::MAX);
        assert_eq!(next_reservation_sequence(u64::MAX), u64::MAX);
        let mut receiver = runtime(1);
        receiver.next_sequence = next_reservation_sequence(u64::MAX);
        let cursor = receiver.projection_cursor();
        let handle_counter = receiver.next_transaction_handle;
        assert_eq!(
            receiver
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[insert(0, "a"), insert(1, "b")]
                )
                .unwrap_err(),
            CollabError::ActorSequenceExhausted
        );
        assert!(receiver.open_transactions.is_empty());
        assert_eq!(receiver.next_transaction_handle, handle_counter);
        assert_eq!(
            receiver
                .transact_projected(
                    TransactionMetadata::default(),
                    &[ProjectionCommand::AtRevision {
                        cursor: cursor.clone(),
                        command: insert(0, "no wrap")
                    }]
                )
                .unwrap_err(),
            CollabError::ActorSequenceExhausted
        );
        assert_eq!(receiver.projection_cursor(), cursor);
        assert_eq!(receiver.next_sequence, u64::MAX);
        assert!(receiver.graph().accepted().is_empty());
    }
    #[test]
    fn concurrent_clear_and_set_converge_in_both_delivery_orders() {
        let mut base = runtime(1);
        edit_first(&mut base, "abc");
        edit(
            &mut base,
            Command::SetMark {
                text_id: doc_text(),
                start_scalar: 0,
                end_scalar: 3,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        );
        let mut clearer = base.clone();
        clearer.set_actor(ActorId::from_bytes([2; 16]));
        let mut setter = base.clone();
        setter.set_actor(ActorId::from_bytes([3; 16]));
        let cleared = edit(
            &mut clearer,
            Command::ClearMark {
                text_id: doc_text(),
                start_scalar: 0,
                end_scalar: 3,
                key: "core.bold".into(),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        );
        let set = edit(
            &mut setter,
            Command::SetMark {
                text_id: doc_text(),
                start_scalar: 1,
                end_scalar: 2,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Expanding,
            },
        );
        let mut first = base.clone();
        first.apply_projected(&cleared.outbound_change).unwrap();
        first.apply_projected(&set.outbound_change).unwrap();
        let mut second = base;
        second.apply_projected(&set.outbound_change).unwrap();
        second.apply_projected(&cleared.outbound_change).unwrap();
        assert_eq!(
            first.attest_state().unwrap().hash,
            second.attest_state().unwrap().hash
        );
        assert_eq!(
            first
                .projected_mark_ranges(doc_text(), "core.bold")
                .unwrap(),
            vec![(1, 2, CanonicalValue::Bool(true))]
        );
        assert_eq!(
            first.current_snapshot().snapshot_blob_bytes().unwrap(),
            second.current_snapshot().snapshot_blob_bytes().unwrap()
        );
    }

    #[test]
    fn anchored_commands_read_prior_transaction_previews() {
        let mut author = runtime(1);
        edit_first(&mut author, "ab");
        let at_end = anchor(&author, 2, AnchorAssociation::AfterConcurrent);
        let cursor = author.projection_cursor();
        let committed = author
            .transact_projected(
                TransactionMetadata::default(),
                &[
                    ProjectionCommand::AtRevision {
                        cursor: cursor.clone(),
                        command: insert(0, "X"),
                    },
                    ProjectionCommand::Anchored(AnchoredTextCommand::Insert {
                        anchor: at_end,
                        text: "!".into(),
                    }),
                ],
            )
            .unwrap();
        assert_eq!(author.visible_text(doc_text()), "Xab!");
        assert_eq!(committed.batch.base_revision, cursor.revision());
        assert_eq!(committed.batch.revision.0, cursor.revision().0 + 1);
        assert!(
            matches!(&committed.batch.patches[1], Patch::TextInserted { range, text, .. } if range.start == 3 && text == "!")
        );
    }

    #[test]
    fn projection_instance_is_unique_non_zero_16_bytes_and_rejects_zero() {
        assert!(matches!(
            ProjectionInstance::from_bytes([0u8; 16]),
            Err(CollabError::Structural(_))
        ));
        let custom = ProjectionInstance::from_bytes([0x42; 16]).unwrap();
        assert_eq!(custom.as_bytes(), &[0x42; 16]);

        let r1 = runtime(1);
        let r2 = runtime(2);
        let r1_clone = r1.clone();
        assert_ne!(r1.projection_cursor().instance().as_bytes(), &[0u8; 16]);
        assert_ne!(r2.projection_cursor().instance().as_bytes(), &[0u8; 16]);
        assert_ne!(
            r1.projection_cursor().instance(),
            r2.projection_cursor().instance()
        );
        assert_ne!(
            r1.projection_cursor().instance(),
            r1_clone.projection_cursor().instance()
        );
        assert_eq!(
            r1_clone.projection_cursor().revision(),
            ProjectionRevision(0)
        );
        let fresh = r1.into_fresh_projection();
        assert_ne!(fresh.projection_cursor().instance().as_bytes(), &[0u8; 16]);
        assert_eq!(fresh.projection_cursor().revision(), ProjectionRevision(0));
    }

    #[test]
    fn patch_batch_v1_cbor_round_trips_and_cursor_classify_cbor_enforces_invariants() {
        let mut r = runtime(1);
        let cursor0 = r.projection_cursor();
        let instance = cursor0.instance().clone();

        // 1. No-change batch round-trip + IgnoredOld classification.
        let noop_batch = PatchBatchV1 {
            batch_version: 1,
            patch_format_version: 1,
            instance: instance.clone(),
            base_revision: ProjectionRevision(0),
            revision: ProjectionRevision(0),
            patches: Vec::new(),
            diagnostics: vec![ProjectionDiagnostic::PendingDependencies { count: 3 }],
        };
        let noop_bytes = noop_batch.encode_cbor_v1().unwrap();
        assert_eq!(
            PatchBatchV1::decode_cbor_v1(&noop_bytes).unwrap(),
            noop_batch
        );
        assert_eq!(
            cursor0.classify_cbor(&noop_bytes).unwrap(),
            (cursor0.clone(), BatchDisposition::IgnoredOld)
        );

        // 2. Mutation batch with typed + unrecognized patches and all 3 diagnostic variants.
        let committed = edit_first(&mut r, "hi");
        let unknown_patch_raw = collab_codec::encode(&collab_codec::CborValue::Array(vec![
            collab_codec::CborValue::Int(99),
            collab_codec::CborValue::Array(vec![collab_codec::CborValue::Bytes(vec![0xaa; 16])]),
        ]))
        .unwrap();
        let unknown_patch =
            Patch::from_cbor_v1(collab_codec::decode_canonical(&unknown_patch_raw).unwrap())
                .unwrap();
        let mut patches = committed.batch.patches.clone();
        patches.push(unknown_patch);

        let cid_low = ChangeId::from_bytes([0x10; 32]);
        let cid_high = ChangeId::from_bytes([0x20; 32]);
        let full_batch = PatchBatchV1 {
            batch_version: 1,
            patch_format_version: 1,
            instance: instance.clone(),
            base_revision: ProjectionRevision(0),
            revision: ProjectionRevision(1),
            patches,
            diagnostics: vec![
                ProjectionDiagnostic::PendingDependencies { count: 1 },
                ProjectionDiagnostic::ActorFork {
                    actor_id: ActorId::from_bytes([0x05; 16]),
                    canonical: cid_low,
                    quarantined: cid_high,
                },
                ProjectionDiagnostic::Quarantined {
                    changes: vec![cid_low, cid_high],
                },
            ],
        };
        let full_bytes = full_batch.encode_cbor_v1().unwrap();
        assert_eq!(
            PatchBatchV1::decode_cbor_v1(&full_bytes).unwrap(),
            full_batch
        );

        let (cursor1, disp) = cursor0.classify_cbor(&full_bytes).unwrap();
        assert_eq!(disp, BatchDisposition::Apply);
        assert_eq!(cursor1.instance(), &instance);
        assert_eq!(cursor1.revision(), ProjectionRevision(1));
        assert_eq!(cursor0.revision(), ProjectionRevision(0));

        // Re-classifying already-applied batch at cursor1 -> IgnoredOld.
        assert_eq!(
            cursor1.classify_cbor(&full_bytes).unwrap(),
            (cursor1.clone(), BatchDisposition::IgnoredOld)
        );

        // 3. DifferentInstance.
        let other_cursor = runtime(2).projection_cursor();
        assert!(matches!(
            other_cursor.classify_cbor(&full_bytes),
            Err(CollabError::ResyncRequired {
                reason: ResyncReason::DifferentInstance
            })
        ));

        // 4. SequenceMismatch (base > cursor.revision).
        let gap_batch = PatchBatchV1 {
            batch_version: 1,
            patch_format_version: 1,
            instance: instance.clone(),
            base_revision: ProjectionRevision(2),
            revision: ProjectionRevision(3),
            patches: Vec::new(),
            diagnostics: Vec::new(),
        };
        let gap_bytes = gap_batch.encode_cbor_v1().unwrap();
        assert!(matches!(
            cursor1.classify_cbor(&gap_bytes),
            Err(CollabError::ResyncRequired {
                reason: ResyncReason::SequenceMismatch
            })
        ));

        // 5. UnsupportedVersion & InvalidBatch & Structural wire cases.
        use collab_codec::CborValue as V;
        let encode_raw =
            |bv: i128, pv: i128, inst: &[u8], base: i128, rev: i128, patches: V, diags: V| {
                collab_codec::encode(&V::Array(vec![
                    V::Int(bv),
                    V::Int(pv),
                    V::Bytes(inst.to_vec()),
                    V::Int(base),
                    V::Int(rev),
                    patches,
                    diags,
                ]))
                .unwrap()
            };

        for bad_ver in [
            encode_raw(
                2,
                1,
                instance.as_bytes(),
                0,
                0,
                V::Array(vec![]),
                V::Array(vec![]),
            ),
            encode_raw(
                1,
                2,
                instance.as_bytes(),
                0,
                0,
                V::Array(vec![]),
                V::Array(vec![]),
            ),
        ] {
            assert!(matches!(
                cursor0.classify_cbor(&bad_ver),
                Err(CollabError::ResyncRequired {
                    reason: ResyncReason::UnsupportedVersion
                })
            ));
        }

        let one_patch = V::Array(vec![committed.batch.patches[0].to_cbor_v1()]);
        for invalid_batch in [
            // base == revision with non-empty patches
            encode_raw(
                1,
                1,
                instance.as_bytes(),
                0,
                0,
                one_patch.clone(),
                V::Array(vec![]),
            ),
            // revision > base + 1
            encode_raw(1, 1, instance.as_bytes(), 0, 2, one_patch, V::Array(vec![])),
            // revision < base
            encode_raw(
                1,
                1,
                instance.as_bytes(),
                2,
                1,
                V::Array(vec![]),
                V::Array(vec![]),
            ),
        ] {
            assert!(matches!(
                cursor0.classify_cbor(&invalid_batch),
                Err(CollabError::ResyncRequired {
                    reason: ResyncReason::InvalidBatch
                })
            ));
        }

        // All-zero instance ID, empty Quarantined, unsorted Quarantined, duplicate Quarantined.
        let zero_inst = encode_raw(1, 1, &[0u8; 16], 0, 0, V::Array(vec![]), V::Array(vec![]));
        assert!(matches!(
            PatchBatchV1::decode_cbor_v1(&zero_inst),
            Err(CollabError::Structural(_))
        ));

        let empty_quar = encode_raw(
            1,
            1,
            instance.as_bytes(),
            0,
            0,
            V::Array(vec![]),
            V::Array(vec![V::Array(vec![V::Int(2), V::Array(vec![])])]),
        );
        assert!(matches!(
            PatchBatchV1::decode_cbor_v1(&empty_quar),
            Err(CollabError::Structural(_))
        ));

        let unsorted_quar = encode_raw(
            1,
            1,
            instance.as_bytes(),
            0,
            0,
            V::Array(vec![]),
            V::Array(vec![V::Array(vec![
                V::Int(2),
                V::Array(vec![
                    V::Bytes(cid_high.as_bytes().to_vec()),
                    V::Bytes(cid_low.as_bytes().to_vec()),
                ]),
            ])]),
        );
        assert!(matches!(
            PatchBatchV1::decode_cbor_v1(&unsorted_quar),
            Err(CollabError::Structural(_))
        ));
    }
}
