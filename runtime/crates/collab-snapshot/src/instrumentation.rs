//! Test-support counters of the commit, undo, and apply paths (RM4.6 P3, BK5).
//!
//! The cost of a commit is proven by deterministic counts and never by timing: a document of ten
//! blocks and one of a thousand must report the same counts for the same edit. Every counter is a
//! thread-local cell that exists only under the `clone-instrumentation` feature, which only
//! collab-runtime's dev-dependencies enable, so a normal or release build has neither the cells nor
//! the calls (`count` is an empty inline function without the feature).

/// What a counter counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counter {
    /// Deep clones of a generic component entry.
    ComponentClones,
    /// Deep clones of a placement reducer (a transaction that places forks it once).
    ReducerClones,
    /// Deep clones of a registry entry.
    RegistryEntryClones,
    /// Copies of the outer map of a kernel store: one pointer per entry, never an entry.
    SpineCopies,
    /// Runs of `Snapshot::validate`, the full validation that admission and restore use.
    FullSnapshotValidations,
    /// Builds of a history-wide causal structure: a snapshot assembled from a graph, a state
    /// derived from a graph, a placement causal graph, and a cold snapshot built from shared parts.
    CausalStructureBuilds,
    /// Derivations of the whole component state (an envelope for every component).
    StateDerivations,
}

#[cfg(feature = "clone-instrumentation")]
mod on {
    use super::Counter;
    use std::cell::Cell;

    const COUNTERS: usize = 7;

    thread_local! {
        static COUNTS: Cell<[usize; COUNTERS]> = const { Cell::new([0; COUNTERS]) };
    }

    #[inline]
    pub fn count(counter: Counter) {
        COUNTS.with(|counts| {
            let mut values = counts.get();
            values[counter as usize] += 1;
            counts.set(values);
        });
    }

    /// The value of `counter` on this thread since the last `reset`.
    pub fn read(counter: Counter) -> usize {
        COUNTS.with(|counts| counts.get()[counter as usize])
    }

    /// Resets every counter of this thread.
    pub fn reset() {
        COUNTS.with(|counts| counts.set([0; COUNTERS]));
    }
}

#[cfg(feature = "clone-instrumentation")]
pub use on::{count, read, reset};

/// Without the feature the call is an empty inline function. The stores that live outside this
/// crate (the texts and comments of the runtime) report their outer-map copies through it.
#[cfg(not(feature = "clone-instrumentation"))]
#[inline(always)]
pub fn count(_counter: Counter) {}

/// Makes the outer map of a store unique and returns it. A copy happens only when another owner
/// still holds the allocation, and it is counted: it copies one pointer per entry and never an entry.
pub(crate) fn make_spine<T: Clone>(store: &mut std::sync::Arc<T>) -> &mut T {
    if std::sync::Arc::strong_count(store) > 1 {
        count(Counter::SpineCopies);
    }
    std::sync::Arc::make_mut(store)
}
