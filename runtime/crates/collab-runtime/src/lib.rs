#[cfg(test)]
mod counters;
#[cfg(test)]
mod kernel_tests;
mod projection;
pub use projection::*;
#[cfg(test)]
thread_local! { static STATE_HASH_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
// Overlay entry copies made while a change is staged (RM4.2 item 4, RM4.6 P3): the first touch of an
// entry copies its handle into the overlay, and the entry is cloned when that copy is first written
// (a text-state clone is counted in collab-text, a component clone in collab-snapshot, both under the
// clone-instrumentation feature).
#[cfg(test)]
thread_local! { pub(crate) static VALUE_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// Records one value clone for the counter above (test builds only).
#[cfg(test)]
pub(crate) fn count_value_clone() {
    VALUE_CLONES.with(|clones| clones.set(clones.get() + 1));
}

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use collab_history::{ChangeBody, ChangeBodyInit, ChangeGraph, ChangeRecord, IngestStatus};
use collab_snapshot::{
    CommentEntry, SnapshotMaterializedRefs, SnapshotSharedComponents, TextEntry,
};
use collab_text::{CausalContext, ProductionTextState};
use collab_types::{
    AnchorAssociation, AtomInterval, BlockRef, ChangeId, ChangeMetadata, ChartPoint,
    ChartProjection, CollabError, Command, CommandResult, CommentId, CommentMessage, CommentStatus,
    CommentThread, ComponentId, ComponentKernelError, ComponentLifecycleState,
    ComponentPlacementOp, ComponentSetField, CreatedIdentity, DatasetCellValue, DatasetFieldType,
    DocumentId, IndexUnit, KernelStateHash, LimitKind, MarkBoundaryMode, MarkValue, MetadataValue,
    Operation, OperationId, Patch, PlacementAction, PlacementTarget, RegistryAppend, RemovedState,
    Result, RuntimeConfig, ScopeId, SharedMap, TableProjection, TableProjectionRow, TextAnchor,
    TextDeleteAtoms, TextId, TextInsertInline, TextInsertRun, TextMarkSpan, TextRange,
    TransactionHandle, TransactionId, TransactionMetadata, Utf16Range,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitResult {
    pub change_id: ChangeId,
    pub outbound_change: Vec<u8>,
    pub patches: Vec<Patch>,
    pub state_hash: KernelStateHash,
    /// The identities created by the change, in creation order (ADR-0022 decision 2.1).
    pub created: Vec<CreatedIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredCommitResult {
    pub change_id: ChangeId,
    pub outbound_change: Vec<u8>,
    pub patches: Vec<Patch>,
    pub created: Vec<CreatedIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyResult {
    pub accepted_changes: usize,
    pub pending_changes: usize,
    pub patches: Vec<Patch>,
    pub state_hash: KernelStateHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredApplyResult {
    pub accepted_changes: usize,
    pub pending_changes: usize,
    pub patches: Vec<Patch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SilentApplyResult {
    pub accepted_changes: usize,
    pub pending_changes: usize,
}

impl DeferredCommitResult {
    fn with_state_hash(self, state_hash: KernelStateHash) -> CommitResult {
        CommitResult {
            change_id: self.change_id,
            outbound_change: self.outbound_change,
            patches: self.patches,
            state_hash,
            created: self.created,
        }
    }
}

impl DeferredApplyResult {
    fn with_state_hash(self, state_hash: KernelStateHash) -> ApplyResult {
        ApplyResult {
            accepted_changes: self.accepted_changes,
            pending_changes: self.pending_changes,
            patches: self.patches,
            state_hash,
        }
    }
}

mod affected;
mod apply;
mod budget;
mod causal;
mod command;
mod document;
mod lower;
mod materialize;
mod ordering;
mod overlay;
mod patches;
mod placement;
mod policy;
mod queries;
mod read;
mod replay;
mod stage;
pub mod successor;
pub mod sugar;
#[cfg(test)]
mod tests;
mod undo;
mod undo_stack;
mod validate;
mod views;

#[cfg(test)]
pub(crate) use materialize::{next_reservation_sequence, transaction_id_for};
pub(crate) use overlay::MaterializedCowReads;
pub(crate) use undo::visible_delete_intervals_for_run;

pub use apply::RebuildBaseHandle;
pub use budget::{
    BudgetLimit, BudgetMetric, BudgetReport, BudgetUpper, BudgetUsage, BudgetWarningLevel,
};
pub use collab_snapshot::{Snapshot, ValidatedSnapshot};
pub use command::{
    ChunkedCommitResult, DeferredChunkedCommitResult, StagedCommitError,
    ATOMIC_GROUP_EXTENSION_KIND, CHUNK_MAX_BYTES, CHUNK_MAX_OPS,
};
pub use document::DocumentRuntime;
pub use ordering::TextBlockView;
pub use policy::{ScopePolicyBatchReport, ScopePolicyRefusal};
pub use replay::SilentRecordBatch;
pub use successor::{
    derive_successor_seed_actor, plan_refused_changes_reapplication,
    plan_refused_commands_reapplication, seed_successor_from_snapshot,
    seed_successor_from_snapshot_with_options, seed_successor_from_snapshot_with_restore_metadata,
    CheckpointRestoreExtension, CommitOutcome, SeedSuccessorOptions, SeedTextRunSpan,
    SeededSuccessor, SuccessorIdMap, CHECKPOINT_RESTORE_EXTENSION_KIND,
};
pub use undo_stack::{DeferredUndoToMarkResult, UndoStack, UndoToMarkResult};
