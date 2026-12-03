//! Causal multi-value registers of the generic component contract (ADR-0022 decision 4).
//!
//! Every `profile_state` value and every `profile_map` entry is one register. The algorithm is
//! the one of ADR-0013 with the dataset cell replaced by any register: candidates form an
//! antichain sorted by OperationId, the visible value is the greatest surviving OperationId, and
//! no register is ever capped or truncated (rules R1 to R3, R5, and R6).

use crate::{CollabError, MarkValue, OperationId, Result};

/// One candidate of a register: the write that produced it and the value it wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate<V> {
    operation_id: OperationId,
    value: V,
}

impl<V> Candidate<V> {
    pub fn operation_id(&self) -> OperationId {
        self.operation_id
    }

    pub fn value(&self) -> &V {
        &self.value
    }
}

/// The outcome of applying one write (rule R2 and rule R6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterApplied {
    /// The same OperationId with the same value was already a candidate (rule R2.1).
    Idempotent,
    /// The write happens before an existing candidate and is discarded (rule R2.2).
    Discarded,
    /// The write is inserted and the dominated candidates are removed (rule R2.3). The canonical
    /// state changed. `visible_changed` is false when the greatest surviving OperationId is
    /// unchanged, so the write emits no patch (rule R6).
    Applied { visible_changed: bool },
}

/// A causal register over any value type: a non-empty antichain of candidates sorted by
/// OperationId bytes. `ProfileRegister` is the register of mark-values that component fields use;
/// status registers (ADR-0024 decisions 5 and 6) use the same type with their own value type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Register<V> {
    candidates: Vec<Candidate<V>>,
}

/// One candidate of a component field register.
pub type ProfileCandidate = Candidate<MarkValue>;

/// The register of a `profile_state` value or a `profile_map` entry (ADR-0022 decision 4).
pub type ProfileRegister = Register<MarkValue>;

impl<V: PartialEq> Register<V> {
    /// A register holding one write.
    pub fn new(operation_id: OperationId, value: V) -> Self {
        Self {
            candidates: vec![Candidate {
                operation_id,
                value,
            }],
        }
    }

    /// Builds a register from candidates in canonical order (rule R1). The candidates must be
    /// non-empty, strictly ascending by OperationId, and pairwise causally concurrent under
    /// `happens_before`. Any other shape is structurally invalid.
    pub fn from_sorted_candidates(
        candidates: Vec<(OperationId, V)>,
        happens_before: impl Fn(OperationId, OperationId) -> bool,
    ) -> Result<Self> {
        if candidates.is_empty() {
            return Err(CollabError::Structural(
                "register must hold at least one candidate".into(),
            ));
        }
        if candidates.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(CollabError::Structural(
                "register candidates must be strictly ascending by OperationId".into(),
            ));
        }
        for (index, (left, _)) in candidates.iter().enumerate() {
            for (right, _) in &candidates[index + 1..] {
                if happens_before(*left, *right) || happens_before(*right, *left) {
                    return Err(CollabError::Structural(
                        "register candidates must be pairwise causally concurrent".into(),
                    ));
                }
            }
        }
        Ok(Self {
            candidates: candidates
                .into_iter()
                .map(|(operation_id, value)| Candidate {
                    operation_id,
                    value,
                })
                .collect(),
        })
    }

    /// The candidates in canonical (OperationId) order.
    pub fn candidates(&self) -> &[Candidate<V>] {
        &self.candidates
    }

    /// The number of surviving candidates. It is never truncated (rule R5).
    pub fn candidate_count(&self) -> usize {
        self.candidates.len()
    }

    /// The greatest surviving OperationId (rule R3).
    pub fn visible_operation_id(&self) -> OperationId {
        self.candidates
            .last()
            .expect("a register is never empty")
            .operation_id
    }

    /// The value written by the greatest surviving OperationId (rule R3).
    pub fn visible_candidate_value(&self) -> &V {
        &self
            .candidates
            .last()
            .expect("a register is never empty")
            .value
    }

    /// Applies one write (rule R2). `happens_before(a, b)` is the causal order over OperationIds
    /// (per-actor sequence and index, and the change graph across actors).
    pub fn apply(
        &mut self,
        operation_id: OperationId,
        value: V,
        happens_before: impl Fn(OperationId, OperationId) -> bool,
    ) -> Result<RegisterApplied> {
        if let Ok(index) = self
            .candidates
            .binary_search_by(|candidate| candidate.operation_id.cmp(&operation_id))
        {
            if self.candidates[index].value == value {
                return Ok(RegisterApplied::Idempotent);
            }
            return Err(CollabError::Structural(
                "register operation identity has conflicting values".into(),
            ));
        }
        if self
            .candidates
            .iter()
            .any(|candidate| happens_before(operation_id, candidate.operation_id))
        {
            return Ok(RegisterApplied::Discarded);
        }
        let before = self.visible_operation_id();
        self.candidates
            .retain(|candidate| !happens_before(candidate.operation_id, operation_id));
        let index = self
            .candidates
            .binary_search_by(|candidate| candidate.operation_id.cmp(&operation_id))
            .expect_err("duplicate candidates were rejected above");
        self.candidates.insert(
            index,
            Candidate {
                operation_id,
                value,
            },
        );
        Ok(RegisterApplied::Applied {
            visible_changed: self.visible_operation_id() != before,
        })
    }
}

impl Register<MarkValue> {
    /// The visible value (rule R3): `None` when the greatest candidate is Clear.
    pub fn visible_value(&self) -> Option<&crate::CanonicalValue> {
        match self.visible_candidate_value() {
            MarkValue::Clear => None,
            MarkValue::Set(value) => Some(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActorId, CanonicalValue};

    fn op(actor: u8, sequence: u64, index: u32) -> OperationId {
        OperationId {
            actor_id: ActorId::from_bytes([actor; 16]),
            actor_sequence: sequence,
            operation_index: index,
        }
    }

    fn set(text: &str) -> MarkValue {
        MarkValue::Set(CanonicalValue::Text(text.to_owned()))
    }

    /// A causal graph over changes. Each change has an actor, a sequence, and direct
    /// dependencies. Operations of one change share its actor and sequence and differ by index.
    struct Graph {
        changes: Vec<(u8, u64, Vec<usize>)>,
        reach: Vec<Vec<bool>>,
    }

    impl Graph {
        fn new(changes: Vec<(u8, u64, Vec<usize>)>) -> Self {
            let count = changes.len();
            let mut reach = vec![vec![false; count]; count];
            // Changes are listed in topological order: a dependency has a smaller index. Each
            // change also follows the previous change of its own actor.
            for (index, (actor, _, deps)) in changes.iter().enumerate() {
                let mut direct = deps.clone();
                if let Some(previous) = (0..index).rev().find(|j| changes[*j].0 == *actor) {
                    direct.push(previous);
                }
                for dep in direct {
                    reach[dep][index] = true;
                    for row in reach.iter_mut() {
                        if row[dep] {
                            row[index] = true;
                        }
                    }
                }
            }
            Self { changes, reach }
        }

        fn change_of(&self, operation: OperationId) -> usize {
            let actor = operation.actor_id.as_bytes()[0];
            self.changes
                .iter()
                .position(|(a, seq, _)| *a == actor && *seq == operation.actor_sequence)
                .expect("the operation belongs to a change of the graph")
        }

        fn happens_before(&self, left: OperationId, right: OperationId) -> bool {
            if left.actor_id == right.actor_id {
                return (left.actor_sequence, left.operation_index)
                    < (right.actor_sequence, right.operation_index);
            }
            self.reach[self.change_of(left)][self.change_of(right)]
        }
    }

    /// A tiny deterministic generator (xorshift64) so every seeded case is reproducible.
    struct Seeded(u64);

    impl Seeded {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn permutations(items: &[usize]) -> Vec<Vec<usize>> {
        if items.len() <= 1 {
            return vec![items.to_vec()];
        }
        let mut out = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let mut rest = items.to_vec();
            rest.remove(index);
            for mut tail in permutations(&rest) {
                tail.insert(0, *item);
                out.push(tail);
            }
        }
        out
    }

    #[test]
    fn register_redelivery_and_conflicting_value() {
        let graph = Graph::new(vec![(1, 1, vec![])]);
        let mut register = ProfileRegister::new(op(1, 1, 0), set("a"));
        let before = register.clone();
        let outcome = register
            .apply(op(1, 1, 0), set("a"), |l, r| graph.happens_before(l, r))
            .unwrap();
        assert_eq!(
            outcome,
            RegisterApplied::Idempotent,
            "R2.1: redelivery is a no-op"
        );
        assert_eq!(register, before);
        assert!(
            register
                .apply(op(1, 1, 0), set("b"), |l, r| graph.happens_before(l, r))
                .is_err(),
            "R2.1: one OperationId with two values is structurally invalid"
        );
    }

    #[test]
    fn register_discards_write_before_candidate() {
        // Change 1 (actor 1) is followed by change 2 (actor 2, depends on 1).
        let graph = Graph::new(vec![(1, 1, vec![]), (2, 1, vec![0])]);
        let mut register = ProfileRegister::new(op(2, 1, 0), set("later"));
        let outcome = register
            .apply(op(1, 1, 0), set("earlier"), |l, r| {
                graph.happens_before(l, r)
            })
            .unwrap();
        assert_eq!(outcome, RegisterApplied::Discarded, "R2.2");
        assert_eq!(register.candidate_count(), 1);
        assert_eq!(
            register.visible_value(),
            Some(&CanonicalValue::Text("later".into()))
        );
    }

    #[test]
    fn register_removes_dominated_candidates() {
        // Change 0 (actor 1) and change 1 (actor 1, later) are ordered by sequence. Change 2
        // (actor 2) is concurrent with both.
        let graph = Graph::new(vec![(1, 1, vec![]), (1, 2, vec![]), (2, 1, vec![])]);
        let mut register = ProfileRegister::new(op(1, 1, 0), set("first"));
        assert_eq!(
            register
                .apply(op(2, 1, 0), set("concurrent"), |l, r| graph
                    .happens_before(l, r))
                .unwrap(),
            RegisterApplied::Applied {
                visible_changed: true
            }
        );
        assert_eq!(register.candidate_count(), 2);
        let outcome = register
            .apply(op(1, 2, 0), set("second"), |l, r| {
                graph.happens_before(l, r)
            })
            .unwrap();
        assert!(matches!(outcome, RegisterApplied::Applied { .. }), "R2.3");
        let surviving: Vec<OperationId> = register
            .candidates()
            .iter()
            .map(ProfileCandidate::operation_id)
            .collect();
        assert_eq!(
            surviving.len(),
            2,
            "the dominated candidate is removed, the concurrent one stays"
        );
        assert!(
            !surviving.contains(&op(1, 1, 0)),
            "R2.3 removes what happens before the write"
        );
        assert!(surviving.contains(&op(2, 1, 0)));
        assert!(surviving.contains(&op(1, 2, 0)));
    }

    #[test]
    fn register_visible_value_and_clear() {
        let graph = Graph::new(vec![(1, 1, vec![]), (2, 1, vec![])]);
        let mut register = ProfileRegister::new(op(1, 1, 0), set("low"));
        register
            .apply(op(2, 1, 0), MarkValue::Clear, |l, r| {
                graph.happens_before(l, r)
            })
            .unwrap();
        // R3: the greatest OperationId wins, and a Clear candidate has no visible value.
        assert_eq!(register.visible_operation_id(), op(2, 1, 0));
        assert_eq!(register.visible_value(), None);
        assert_eq!(
            register.candidate_count(),
            2,
            "R3 keeps the Clear candidate as state"
        );
        let mut only_clear = ProfileRegister::new(op(1, 1, 0), MarkValue::Clear);
        assert_eq!(only_clear.visible_value(), None);
        only_clear
            .apply(op(1, 1, 1), set("same change"), |l, r| {
                graph.happens_before(l, r)
            })
            .unwrap();
        assert_eq!(
            only_clear.visible_value(),
            Some(&CanonicalValue::Text("same change".into()))
        );
    }

    #[test]
    fn register_keeps_300_concurrent_candidates() {
        // R5: no cap. Three hundred writes from three hundred actors are pairwise concurrent, so
        // all of them survive. Actor identities are distinct, so no two writes are ordered.
        let writes: Vec<OperationId> = (0..300u32)
            .map(|index| OperationId {
                actor_id: ActorId::from_bytes([
                    (index >> 8) as u8,
                    index as u8,
                    1,
                    2,
                    3,
                    4,
                    5,
                    6,
                    7,
                    8,
                    9,
                    10,
                    11,
                    12,
                    13,
                    14,
                ]),
                actor_sequence: 1,
                operation_index: 0,
            })
            .collect();
        let concurrent = |l: OperationId, r: OperationId| {
            l.actor_id == r.actor_id
                && (l.actor_sequence, l.operation_index) < (r.actor_sequence, r.operation_index)
        };
        let mut register = ProfileRegister::new(writes[0], set("0"));
        for (index, write) in writes.iter().enumerate().skip(1) {
            register
                .apply(*write, set(&index.to_string()), concurrent)
                .unwrap();
        }
        assert_eq!(register.candidate_count(), 300);
        let ids: Vec<OperationId> = register
            .candidates()
            .iter()
            .map(ProfileCandidate::operation_id)
            .collect();
        assert!(
            ids.windows(2).all(|pair| pair[0] < pair[1]),
            "R1: sorted by OperationId"
        );
    }

    #[test]
    fn hidden_candidate_changes_alter_state_without_a_visible_change() {
        // R6: a concurrent write that does not win the greatest OperationId changes the
        // antichain, and the visible value and the patch decision do not change.
        let graph = Graph::new(vec![(1, 1, vec![]), (2, 1, vec![])]);
        let mut register = ProfileRegister::new(op(2, 1, 0), set("winner"));
        let before = register.clone();
        let outcome = register
            .apply(op(1, 1, 0), set("hidden"), |l, r| {
                graph.happens_before(l, r)
            })
            .unwrap();
        assert_eq!(
            outcome,
            RegisterApplied::Applied {
                visible_changed: false
            }
        );
        assert_ne!(register, before, "the antichain changed");
        assert_eq!(
            register.visible_value(),
            Some(&CanonicalValue::Text("winner".into()))
        );
    }

    #[test]
    fn register_converges_under_every_permutation() {
        // Seeded write sets over a random causal graph with several actors, Clear writes, and
        // same-change writes (two operations of one change). Every delivery permutation, with
        // one redelivery appended, must reach the same antichain (rules R2 and R3).
        let mut generator = Seeded(0x9E37_79B9_7F4A_7C15);
        let mut cases = 0usize;
        for _seed in 0..40 {
            let change_count = 4 + (generator.next() % 2) as usize;
            let mut changes: Vec<(u8, u64, Vec<usize>)> = Vec::new();
            let mut sequences = [0u64; 3];
            for index in 0..change_count {
                let actor = (generator.next() % 3) as u8 + 1;
                sequences[usize::from(actor - 1)] += 1;
                let deps: Vec<usize> = (0..index)
                    .filter(|_| generator.next().is_multiple_of(3))
                    .collect();
                changes.push((actor, sequences[usize::from(actor - 1)], deps));
            }
            let graph = Graph::new(changes.clone());
            // Two or three writes per change: index 0 is a value, index 1 is a Clear or a value.
            let mut writes: Vec<(OperationId, MarkValue)> = Vec::new();
            for (actor, sequence, _) in &changes {
                let count = 1 + (generator.next() % 2) as u32;
                for index in 0..count {
                    let value = if generator.next().is_multiple_of(4) {
                        MarkValue::Clear
                    } else {
                        set(&format!("v{}{}", sequence, index))
                    };
                    writes.push((op(*actor, *sequence, index), value));
                }
            }
            writes.truncate(5);
            let order: Vec<usize> = (0..writes.len()).collect();
            let mut expected: Option<ProfileRegister> = None;
            for permutation in permutations(&order) {
                let mut register: Option<ProfileRegister> = None;
                for &index in &permutation {
                    let (id, value) = writes[index].clone();
                    let outcome = match &mut register {
                        None => {
                            register = Some(ProfileRegister::new(id, value.clone()));
                            RegisterApplied::Applied {
                                visible_changed: true,
                            }
                        }
                        Some(current) => current
                            .apply(id, value.clone(), |l, r| graph.happens_before(l, r))
                            .unwrap(),
                    };
                    // Redelivery right after the write: an inserted write is an idempotent
                    // no-op, and a discarded write is discarded again (rule R2).
                    let current = register
                        .as_mut()
                        .expect("the first write created the register");
                    let redelivered = current
                        .apply(id, value, |l, r| graph.happens_before(l, r))
                        .unwrap();
                    match outcome {
                        RegisterApplied::Discarded => {
                            assert_eq!(redelivered, RegisterApplied::Discarded)
                        }
                        _ => assert_eq!(redelivered, RegisterApplied::Idempotent),
                    }
                }
                let register = register.expect("at least one write");
                match &expected {
                    None => expected = Some(register),
                    Some(reference) => assert_eq!(&register, reference, "R2 convergence"),
                }
                cases += 1;
            }
        }
        assert!(
            cases > 1000,
            "the seeded permutation check covers every order: {cases}"
        );
    }

    #[test]
    fn from_sorted_candidates_refuses_each_r1_violation() {
        let graph = Graph::new(vec![(1, 1, vec![]), (2, 1, vec![]), (3, 1, vec![0])]);
        let hb = |l: OperationId, r: OperationId| graph.happens_before(l, r);
        assert!(
            ProfileRegister::from_sorted_candidates(Vec::new(), hb).is_err(),
            "empty"
        );
        assert!(
            ProfileRegister::from_sorted_candidates(
                vec![(op(2, 1, 0), set("b")), (op(1, 1, 0), set("a"))],
                hb
            )
            .is_err(),
            "unsorted"
        );
        assert!(
            ProfileRegister::from_sorted_candidates(
                vec![(op(1, 1, 0), set("a")), (op(1, 1, 0), set("a"))],
                hb
            )
            .is_err(),
            "duplicate"
        );
        assert!(
            ProfileRegister::from_sorted_candidates(
                vec![(op(1, 1, 0), set("a")), (op(3, 1, 0), set("c"))],
                hb
            )
            .is_err(),
            "a causal pair is not an antichain"
        );
        let valid = ProfileRegister::from_sorted_candidates(
            vec![(op(1, 1, 0), set("a")), (op(2, 1, 0), set("b"))],
            hb,
        )
        .unwrap();
        assert_eq!(valid.candidate_count(), 2);
    }

    // The five tests below migrate properties of the removed typed dataset cell register (RM4.5
    // R3) to the generic register that replaced it: the visited candidates, the sorted order, the
    // amortized growth, the agreement with a reference reducer, and the agreement of the
    // constructors.

    #[test]
    fn register_apply_queries_only_its_own_candidates() {
        // Migrated from dataset_reducer_visits_only_the_addressed_cell_candidates. A write asks
        // the causal order about the candidates of its own register and about nothing else.
        use std::cell::RefCell;
        use std::collections::BTreeSet;

        let own: Vec<(OperationId, MarkValue)> = (1..=32u8)
            .map(|actor| (op(actor, 1, 0), set(&format!("v{actor}"))))
            .collect();
        let own_ids: BTreeSet<OperationId> = own.iter().map(|(id, _)| *id).collect();
        let mut register = ProfileRegister::from_sorted_candidates(own, |_, _| false).unwrap();
        let incoming = op(99, 1, 0);
        let visited = RefCell::new(BTreeSet::new());
        let outcome = register
            .apply(incoming, set("new"), |left, right| {
                for id in [left, right] {
                    if id != incoming {
                        visited.borrow_mut().insert(id);
                    }
                }
                false
            })
            .unwrap();
        assert_eq!(
            outcome,
            RegisterApplied::Applied {
                visible_changed: true
            }
        );
        assert_eq!(*visited.borrow(), own_ids);
        assert_eq!(register.candidate_count(), 33);
    }

    #[test]
    fn register_keeps_candidates_sorted_under_out_of_order_insertion() {
        // Migrated from append_fast_path_preserves_order_and_middle_insertion.
        let mut register = ProfileRegister::new(op(1, 1, 0), set("v1"));
        for actor in [3u8, 4, 2, 5] {
            register
                .apply(op(actor, 1, 0), set(&format!("v{actor}")), |_, _| false)
                .unwrap();
        }
        let actors: Vec<u8> = register
            .candidates()
            .iter()
            .map(|candidate| candidate.operation_id().actor_id.as_bytes()[0])
            .collect();
        assert_eq!(actors, vec![1, 2, 3, 4, 5]);
        assert_eq!(register.visible_operation_id(), op(5, 1, 0));
    }

    #[test]
    fn register_growth_to_width_32_is_amortized() {
        // Migrated from width_32_register_uses_bounded_reallocations. The typed register
        // pre-sized its candidate vector; the generic register uses the standard doubling. A
        // register starts with capacity 1 and grows 1 to 4 (the smallest non-zero capacity), then
        // 8, 16, and 32, so a width of 32 costs exactly four capacity changes.
        let mut register = ProfileRegister::new(op(1, 1, 0), set("v1"));
        let mut previous_capacity = register.candidates.capacity();
        let mut capacity_changes = 0;
        for actor in 2..=32u8 {
            register
                .apply(op(actor, 1, 0), set(&format!("v{actor}")), |_, _| false)
                .unwrap();
            if register.candidates.capacity() != previous_capacity {
                capacity_changes += 1;
                previous_capacity = register.candidates.capacity();
            }
        }
        assert!(
            capacity_changes <= 4,
            "observed {capacity_changes} capacity changes"
        );
        assert_eq!(register.candidate_count(), 32);
        assert!(register
            .candidates()
            .iter()
            .map(|candidate| candidate.operation_id())
            .is_sorted());
    }

    #[test]
    fn register_matches_the_reference_reducer_under_random_delivery() {
        // Migrated from arbitrary_delivery_matches_reference_reducer. The reference is the
        // candidate map of ADR-0013 reduced over a BTreeMap with the same rules.
        use std::collections::BTreeMap;

        fn reference_apply(
            candidates: &mut BTreeMap<OperationId, MarkValue>,
            operation_id: OperationId,
            value: MarkValue,
            happens_before: impl Fn(OperationId, OperationId) -> bool,
        ) {
            if candidates.contains_key(&operation_id) {
                return;
            }
            if candidates
                .keys()
                .any(|candidate| happens_before(operation_id, *candidate))
            {
                return;
            }
            candidates.retain(|candidate, _| !happens_before(*candidate, operation_id));
            candidates.insert(operation_id, value);
        }

        let happens_before = |left: OperationId, right: OperationId| {
            left.actor_id == right.actor_id
                && (left.actor_sequence < right.actor_sequence
                    || (left.actor_sequence == right.actor_sequence
                        && left.operation_index < right.operation_index))
        };
        let mut generator = Seeded(42);
        for _ in 0..100 {
            let mut register: Option<ProfileRegister> = None;
            let mut reference = BTreeMap::new();
            for _ in 0..12 {
                let operation_id = op(
                    (generator.next() % 3 + 1) as u8,
                    generator.next() % 4 + 1,
                    (generator.next() % 2) as u32,
                );
                let value = set(&format!("v{}", generator.next() % 100));
                match &mut register {
                    None => {
                        register = Some(ProfileRegister::new(operation_id, value.clone()));
                        reference_apply(&mut reference, operation_id, value, happens_before);
                    }
                    Some(register) => {
                        // A duplicate identity carries the recorded value, so the idempotent path
                        // is exercised and never the conflicting-value refusal.
                        let value = register
                            .candidates()
                            .iter()
                            .find(|candidate| candidate.operation_id() == operation_id)
                            .map(|candidate| candidate.value().clone())
                            .unwrap_or(value);
                        register
                            .apply(operation_id, value.clone(), happens_before)
                            .unwrap();
                        reference_apply(&mut reference, operation_id, value, happens_before);
                    }
                }
            }
            let register = register.unwrap();
            let held: Vec<(OperationId, MarkValue)> = register
                .candidates()
                .iter()
                .map(|candidate| (candidate.operation_id(), candidate.value().clone()))
                .collect();
            let expected: Vec<(OperationId, MarkValue)> = reference.into_iter().collect();
            assert_eq!(held, expected);
        }
    }

    #[test]
    fn register_sorted_and_incremental_construction_agree() {
        // Migrated from sorted_and_map_register_constructors_agree_on_randomized_candidates.
        let mut generator = Seeded(42);
        for _ in 0..200 {
            let count = (generator.next() % 6 + 1) as usize;
            let mut candidates = std::collections::BTreeMap::new();
            while candidates.len() < count {
                let operation_id = op(
                    (generator.next() % 5 + 1) as u8,
                    generator.next() % 7 + 1,
                    (generator.next() % 4) as u32,
                );
                candidates.insert(operation_id, set(&format!("v{}", generator.next() % 100)));
            }
            let sorted: Vec<(OperationId, MarkValue)> = candidates.clone().into_iter().collect();
            // No two candidates are causally related, so the sorted constructor admits them.
            let from_sorted =
                ProfileRegister::from_sorted_candidates(sorted.clone(), |_, _| false).unwrap();
            let mut incremental = ProfileRegister::new(sorted[0].0, sorted[0].1.clone());
            for (operation_id, value) in sorted.iter().skip(1).rev() {
                incremental
                    .apply(*operation_id, value.clone(), |_, _| false)
                    .unwrap();
            }
            assert_eq!(from_sorted, incremental);
            assert_eq!(from_sorted.candidate_count(), candidates.len());
            let (greatest_id, greatest_value) = candidates.last_key_value().unwrap();
            assert_eq!(from_sorted.visible_operation_id(), *greatest_id);
            assert_eq!(
                from_sorted.candidates().last().unwrap().value(),
                greatest_value
            );
        }
    }

    #[test]
    fn generic_register_resolves_a_plain_value_by_the_same_rules() {
        // Change 0 (actor 1) and change 1 (actor 2) are concurrent. Change 2 (actor 3) follows both.
        let graph = Graph::new(vec![(1, 1, vec![]), (2, 1, vec![]), (3, 1, vec![0, 1])]);
        let hb = |l, r| graph.happens_before(l, r);
        let mut register: Register<u8> = Register::new(op(1, 1, 0), 0);
        assert_eq!(*register.visible_candidate_value(), 0);
        // A concurrent write with a greater OperationId becomes visible (rule R3).
        assert_eq!(
            register.apply(op(2, 1, 0), 1, hb).unwrap(),
            RegisterApplied::Applied {
                visible_changed: true
            }
        );
        assert_eq!(register.candidate_count(), 2);
        assert_eq!(*register.visible_candidate_value(), 1);
        // A write that follows both removes them (rule R2.3).
        assert_eq!(
            register.apply(op(3, 1, 0), 0, hb).unwrap(),
            RegisterApplied::Applied {
                visible_changed: true
            }
        );
        assert_eq!(register.candidate_count(), 1);
        assert_eq!(register.visible_operation_id(), op(3, 1, 0));
        assert_eq!(*register.visible_candidate_value(), 0);
        // A late delivery of a dominated write is discarded (rule R2.2).
        assert_eq!(
            register.apply(op(1, 1, 0), 0, hb).unwrap(),
            RegisterApplied::Discarded
        );
        assert_eq!(register.candidate_count(), 1);
    }

    #[test]
    fn generic_register_compares_values_for_redelivery_and_conflict() {
        let graph = Graph::new(vec![(1, 1, vec![])]);
        let hb = |l, r| graph.happens_before(l, r);
        let mut register: Register<u8> = Register::new(op(1, 1, 0), 1);
        assert_eq!(
            register.apply(op(1, 1, 0), 1, hb).unwrap(),
            RegisterApplied::Idempotent
        );
        assert!(register.apply(op(1, 1, 0), 0, hb).is_err());
        assert_eq!(*register.visible_candidate_value(), 1);
    }

    #[test]
    fn generic_register_from_sorted_candidates_refuses_each_r1_violation() {
        // Change 0 (actor 1) and change 1 (actor 2) are concurrent. Change 2 (actor 3) follows change 0.
        let graph = Graph::new(vec![(1, 1, vec![]), (2, 1, vec![]), (3, 1, vec![0])]);
        let hb = |l, r| graph.happens_before(l, r);
        assert!(Register::<u8>::from_sorted_candidates(vec![], hb).is_err());
        assert!(Register::<u8>::from_sorted_candidates(
            vec![(op(2, 1, 0), 1), (op(1, 1, 0), 0)],
            hb
        )
        .is_err());
        assert!(Register::<u8>::from_sorted_candidates(
            vec![(op(1, 1, 0), 0), (op(3, 1, 0), 1)],
            hb
        )
        .is_err());
        let register =
            Register::<u8>::from_sorted_candidates(vec![(op(1, 1, 0), 0), (op(2, 1, 0), 1)], hb)
                .unwrap();
        assert_eq!(register.candidate_count(), 2);
        assert_eq!(*register.visible_candidate_value(), 1);
    }
}
