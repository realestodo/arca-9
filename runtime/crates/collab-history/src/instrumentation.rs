//! Test-support counters of the change graph (RM4.6 P5): how many times a graph is cloned and how
//! many whole-graph undo copies the staging journal takes. The cost of a remote apply is proven by
//! these counts and never by timing: a remote apply that touches no rare path must report zero of
//! both whatever the length of the history. Every counter is a thread-local cell that exists only
//! under the `clone-instrumentation` feature (or in this crate's own tests); without it `count` is
//! an empty inline function and the cells do not exist.

/// What a counter counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counter {
    /// Clones of a `ChangeGraph` (counted in the clone of its journal slot, which every clone
    /// passes through, so a whole-graph undo copy counts here too).
    GraphClones,
    /// Full copies that the staging journal took before a rare whole-graph mutation.
    FullUndoCopies,
}

#[cfg(any(test, feature = "clone-instrumentation"))]
mod on {
    use super::Counter;
    use std::cell::Cell;

    const COUNTERS: usize = 2;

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

#[cfg(any(test, feature = "clone-instrumentation"))]
pub use on::{count, read, reset};

/// Without the feature the call is an empty inline function.
#[cfg(not(any(test, feature = "clone-instrumentation")))]
#[inline(always)]
pub fn count(_counter: Counter) {}
