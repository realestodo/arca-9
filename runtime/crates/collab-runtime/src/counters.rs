//! Deterministic cost counters of the commit, undo, and apply paths (RM4.6 P3, BK5; test builds
//! only). The runtime-level counters live here, and `read` joins them with the counters of
//! collab-text and collab-snapshot (their `clone-instrumentation` feature, which this crate enables
//! through its dev-dependencies), so one call reports the whole cost of a step. The cost of a commit
//! is proven by these counts and never by timing.

use std::cell::Cell;

thread_local! {
    static RUNTIME_CLONES: Cell<usize> = const { Cell::new(0) };
    static ENTRY_VALIDATIONS: Cell<usize> = const { Cell::new(0) };
    static SNAPSHOT_ENCODES: Cell<usize> = const { Cell::new(0) };
}

fn bump(cell: &'static std::thread::LocalKey<Cell<usize>>) {
    cell.with(|value| value.set(value.get() + 1));
}

/// One `DocumentRuntime::clone`.
pub(crate) fn count_runtime_clone() {
    bump(&RUNTIME_CLONES);
}

/// One entry (a text, a comment, a component, a registry change) checked by the incremental
/// validation of a staged change.
#[allow(dead_code)]
pub(crate) fn count_entry_validation() {
    bump(&ENTRY_VALIDATIONS);
}

/// One snapshot blob that the runtime assembled (a cold `current_snapshot`, which an exact budget
/// measure builds). The budget checks must not make one far below a budget (RM4.6 P4).
pub(crate) fn count_snapshot_encode() {
    bump(&SNAPSHOT_ENCODES);
}

/// Every counter of one step, read together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CostCounts {
    pub(crate) runtime_clones: usize,
    /// Clones of the change graph (collab-history): a remote apply stages the graph through a
    /// journal and clones none (RM4.6 P5); a rare path (a quarantine, a fork) clones it.
    pub(crate) graph_clones: usize,
    /// Whole-graph copies that the staging journal took before a rare mutation of the graph.
    pub(crate) graph_full_undo_copies: usize,
    /// First-touch copies of an overlay entry (a handle copy; the deep clone is counted below).
    pub(crate) overlay_entry_copies: usize,
    pub(crate) state_hashes: usize,
    pub(crate) entry_validations: usize,
    /// Deep clones of a text state (collab-text).
    pub(crate) text_state_clones: usize,
    pub(crate) component_clones: usize,
    pub(crate) reducer_clones: usize,
    pub(crate) registry_entry_clones: usize,
    pub(crate) spine_copies: usize,
    pub(crate) full_snapshot_validations: usize,
    pub(crate) causal_structure_builds: usize,
    pub(crate) state_derivations: usize,
    /// Snapshot blobs that the runtime assembled.
    pub(crate) snapshot_encodes: usize,
}

impl CostCounts {
    /// Deep clones of any entry: texts, components, registry entries, and reducers.
    pub(crate) fn entry_clones(&self) -> usize {
        self.text_state_clones
            + self.component_clones
            + self.registry_entry_clones
            + self.reducer_clones
    }
}

/// Resets every counter of this thread.
pub(crate) fn reset() {
    RUNTIME_CLONES.with(|value| value.set(0));
    ENTRY_VALIDATIONS.with(|value| value.set(0));
    SNAPSHOT_ENCODES.with(|value| value.set(0));
    crate::VALUE_CLONES.with(|value| value.set(0));
    crate::STATE_HASH_CALLS.with(|value| value.set(0));
    collab_text::reset_text_state_clones();
    collab_snapshot::instrumentation::reset();
    collab_history::instrumentation::reset();
}

/// Every counter of this thread since the last `reset`.
pub(crate) fn read() -> CostCounts {
    use collab_snapshot::instrumentation::{read as snapshot, Counter};
    CostCounts {
        runtime_clones: RUNTIME_CLONES.with(Cell::get),
        graph_clones: collab_history::instrumentation::read(
            collab_history::instrumentation::Counter::GraphClones,
        ),
        graph_full_undo_copies: collab_history::instrumentation::read(
            collab_history::instrumentation::Counter::FullUndoCopies,
        ),
        overlay_entry_copies: crate::VALUE_CLONES.with(Cell::get),
        state_hashes: crate::STATE_HASH_CALLS.with(Cell::get),
        entry_validations: ENTRY_VALIDATIONS.with(Cell::get),
        text_state_clones: collab_text::text_state_clones(),
        component_clones: snapshot(Counter::ComponentClones),
        reducer_clones: snapshot(Counter::ReducerClones),
        registry_entry_clones: snapshot(Counter::RegistryEntryClones),
        spine_copies: snapshot(Counter::SpineCopies),
        full_snapshot_validations: snapshot(Counter::FullSnapshotValidations),
        causal_structure_builds: snapshot(Counter::CausalStructureBuilds),
        state_derivations: snapshot(Counter::StateDerivations),
        snapshot_encodes: SNAPSHOT_ENCODES.with(Cell::get),
    }
}
