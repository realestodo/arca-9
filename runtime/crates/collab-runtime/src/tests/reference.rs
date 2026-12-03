//! The reference path of RM4.6 P3 (BK5): the old clone-and-full-validate path, kept only as a test
//! reference. This module is compiled in test builds only (it is declared from `tests`, which is
//! `#[cfg(test)]`), so no production build contains it or can reach it.
//!
//! The reference runs one production entry (a commit, an undo, a remote apply, or a silent batch)
//! on a clone of the runtime, then validates the candidate completely, exactly as the removed
//! `with_kernel_candidate` did: a `Snapshot::from_parts` over the candidate and `Snapshot::validate`
//! over it. The candidate replaces the runtime only when both the entry and the full validation
//! accept. A change that the production path (staged overlay, incremental validation) decides
//! differently from this path is a bug of the incremental validation.

use super::*;
use crate::document::DocumentRuntime;

impl DocumentRuntime {
    /// The full validation of the old path: a snapshot assembled from the candidate and validated in
    /// full (`Snapshot::from_parts`, which copies the state of every component, and
    /// `Snapshot::validate`, which rebuilds the component state, checks every register, every text
    /// operation, every anchor, and encodes the whole snapshot). Production no longer runs it per
    /// commit; snapshot admission and restore still do.
    pub(crate) fn validate_kernel_candidate(&self, graph: &ChangeGraph) -> Result<()> {
        Snapshot::from_parts(
            self.document_id,
            self.scope_id,
            graph,
            self.snapshot_materialized_refs(),
            self.component_kernel.clone(),
        )
        .validate()?;
        Ok(())
    }

    /// Runs `entry` on a clone of the runtime and validates the whole candidate before it replaces
    /// the runtime.
    pub(crate) fn reference_step<T>(
        &mut self,
        entry: impl FnOnce(&mut DocumentRuntime) -> Result<T>,
    ) -> Result<T> {
        let mut candidate = self.clone();
        let result = entry(&mut candidate)?;
        candidate.validate_kernel_candidate(&candidate.graph)?;
        *self = candidate;
        Ok(result)
    }
}
