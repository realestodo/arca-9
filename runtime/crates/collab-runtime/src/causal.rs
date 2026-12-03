//! Causal contexts used to resolve text and register writes (RM4.2 items 1, 5, and 6).

use super::*;

/// Causal context of the change being applied. Every query answers from the graph's
/// per-change version vectors (RM4.2 item 5): no dependency set is walked per query.
pub(crate) struct GraphCausalContext<'a> {
    pub(crate) graph: &'a ChangeGraph,
}

impl<'a> GraphCausalContext<'a> {
    pub(crate) fn new(graph: &'a ChangeGraph) -> Self {
        Self { graph }
    }
}

impl CausalContext for GraphCausalContext<'_> {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        // Text operations and component registers carry only OperationIds, so cross-actor
        // causality resolves the candidate's accepted change here.
        if candidate.actor_id == current.actor_id {
            return (candidate.actor_sequence, candidate.operation_index)
                < (current.actor_sequence, current.operation_index);
        }
        let Some(candidate_change) = self
            .graph
            .change_id_for_actor_clock(candidate.actor_id, candidate.actor_sequence)
        else {
            return false;
        };
        // RM4.2 items 5 and 7 (C4): the answer is for the change of `current`, resolved in
        // every build profile, not for the change the context was built for. An unknown
        // `current` is related to nothing, as an unknown candidate is.
        let Some(current_change) = self
            .graph
            .change_id_for_actor_clock(current.actor_id, current.actor_sequence)
        else {
            return false;
        };
        self.graph.happens_before(candidate_change, current_change)
    }
}

/// Causal context of the local execute path (RM4.2 item 6). The authoring change
/// depends on every head of `graph` (SPEC-002 section 5), so every accepted operation
/// precedes the new authoring operation. An operation that is not accepted (pending,
/// quarantined, or unknown) is related to nothing, and the new authoring operation
/// precedes nothing already accepted.
pub(crate) struct AuthoringCausalContext<'a> {
    graph: &'a ChangeGraph,
    actor_id: collab_types::ActorId,
    actor_sequence: u64,
}

impl<'a> AuthoringCausalContext<'a> {
    /// Context for the authoring operation `(actor_id, actor_sequence)` over `graph`.
    pub(crate) fn new(
        graph: &'a ChangeGraph,
        actor_id: collab_types::ActorId,
        actor_sequence: u64,
    ) -> Self {
        Self {
            graph,
            actor_id,
            actor_sequence,
        }
    }
}

impl CausalContext for AuthoringCausalContext<'_> {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == current.actor_id {
            // One actor stream is a chain: the (sequence, index) order decides.
            return (candidate.actor_sequence, candidate.operation_index)
                < (current.actor_sequence, current.operation_index);
        }
        let Some(candidate_change) = self
            .graph
            .change_id_for_actor_clock(candidate.actor_id, candidate.actor_sequence)
        else {
            return false;
        };
        if current.actor_id == self.actor_id && current.actor_sequence == self.actor_sequence {
            if self.graph.head_count() <= collab_types::MAX_DIRECT_DEPENDENCIES_V1 {
                return true;
            }
            let deps = self.graph.canonical_dependencies_for_actor(self.actor_id);
            return deps.iter().any(|&dep| {
                dep == candidate_change || self.graph.happens_before(candidate_change, dep)
            });
        }
        let Some(current_change) = self
            .graph
            .change_id_for_actor_clock(current.actor_id, current.actor_sequence)
        else {
            return false;
        };
        self.graph.happens_before(candidate_change, current_change)
    }
}
