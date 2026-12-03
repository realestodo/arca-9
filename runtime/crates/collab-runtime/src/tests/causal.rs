//! Runtime tests: causal (RM4.2 item 1 split).

use super::*;
use crate::causal::{AuthoringCausalContext, GraphCausalContext};

/// Authoring causal context for the test replica. The helper is the single construction
/// point, so the test checks the context the local execute path uses.
fn authoring_context(
    runtime: &DocumentRuntime,
    local_actor: collab_types::ActorId,
    local_sequence: u64,
) -> AuthoringCausalContext<'_> {
    AuthoringCausalContext::new(runtime.graph(), local_actor, local_sequence)
}

/// Failure detected (RM4.2 item 6): the authoring context violates the causal
/// contract of `CausalContext::operation_happens_before` in one of these cases.
/// (a) An accepted operation does not precede the new authoring operation.
/// (b) The reverse order answers true: the new authoring operation precedes an
///     accepted one. (c) Two concurrent accepted operations answer true in either
///     order. (d) An operation answers true for itself. (e) A pending operation,
///     whose change is not accepted and whose dependency is missing, answers true as
///     a candidate. (f) An accepted seed does not precede accepted x, or x precedes seed.
///     The local execute path asks with the new authoring operation as
///     `current`, so (b) and (c) are not reached by the current call sites; the test
///     pins the full contract so the context is exact for every caller.
#[test]
fn authoring_context_matches_the_causal_contract_in_both_orders() {
    use collab_text::CausalContext;
    let document = DocumentId::default();
    let scope = ScopeId::default();
    let actor_a = actor("0000000000000000000000000000000a");
    let actor_b = actor("0000000000000000000000000000000b");
    let actor_c = actor("0000000000000000000000000000000c");
    let actor_e = actor("0000000000000000000000000000000e");

    let mut a = DocumentRuntime::new(document, scope, actor_a);
    let seed = a.seed_root_text("base").unwrap();
    let text_id = created_root_text_of(&seed);
    let insert = |scalar_index: usize, text: &str| Command::InsertText {
        text_id,
        scalar_index,
        text: text.into(),
    };
    let mut b = DocumentRuntime::new(document, scope, actor_b);
    b.apply_change(&seed.outbound_change).unwrap();
    let mut c = DocumentRuntime::new(document, scope, actor_c);
    c.apply_change(&seed.outbound_change).unwrap();
    // x and y are concurrent; y2 depends on y, so a replica without y holds y2 pending.
    let x = b
        .transact(TransactionMetadata::default(), &[insert(0, "x")])
        .unwrap();
    let y = c
        .transact(TransactionMetadata::default(), &[insert(0, "y")])
        .unwrap();
    let y2 = c
        .transact(TransactionMetadata::default(), &[insert(0, "z")])
        .unwrap();
    a.apply_change(&x.outbound_change).unwrap();
    a.apply_change(&y.outbound_change).unwrap();

    let seed_op = OperationId::new(actor_a, 1, 0).unwrap();
    let x_op = OperationId::new(actor_b, 1, 0).unwrap();
    let y_op = OperationId::new(actor_c, 1, 0).unwrap();
    let y2_op = OperationId::new(actor_c, 2, 0).unwrap();
    let authoring_op = OperationId::new(actor_a, 2, 0).unwrap();
    let context = authoring_context(&a, actor_a, 2);
    let mut violations = Vec::new();
    for (name, op) in [("seed", seed_op), ("x", x_op), ("y", y_op)] {
        if !context.operation_happens_before(op, authoring_op) {
            violations.push(format!(
                "(a) accepted {name} must precede the authoring operation"
            ));
        }
        if context.operation_happens_before(authoring_op, op) {
            violations.push(format!(
                "(b) authoring operation must not precede accepted {name}"
            ));
        }
    }
    if context.operation_happens_before(x_op, y_op) || context.operation_happens_before(y_op, x_op)
    {
        violations.push("(c) concurrent accepted x and y must be unrelated in both orders".into());
    }
    if context.operation_happens_before(x_op, x_op) {
        violations.push("(d) x must not precede itself".into());
    }
    // (f) An existing ordered accepted pair: x was authored on a replica that already held
    // seed, so seed precedes x and x does not precede seed (RM4.2 item 8).
    if !context.operation_happens_before(seed_op, x_op) {
        violations.push("(f) accepted seed must precede accepted x".into());
    }
    if context.operation_happens_before(x_op, seed_op) {
        violations.push("(f) accepted x must not precede accepted seed".into());
    }

    let mut e = DocumentRuntime::new(document, scope, actor_e);
    e.apply_change(&seed.outbound_change).unwrap();
    e.apply_change(&y2.outbound_change).unwrap();
    assert_eq!(
        e.graph().pending().len(),
        1,
        "y2 must be pending on a replica without y"
    );
    let e_authoring = OperationId::new(actor_e, 2, 0).unwrap();
    let e_context = authoring_context(&e, actor_e, 2);
    if e_context.operation_happens_before(y2_op, e_authoring) {
        violations.push("(e) pending y2 must not precede the authoring operation".into());
    }
    if e_context.operation_happens_before(y2_op, seed_op) {
        violations.push("(e) pending y2 must not precede accepted seed".into());
    }
    if e_context.operation_happens_before(seed_op, y2_op) {
        violations.push("(e) accepted seed must not precede pending y2".into());
    }
    assert!(
        violations.is_empty(),
        "authoring causal contract violated:\n{}",
        violations.join("\n")
    );
}

/// Failure detected (RM4.2 item 5, C4): the causal context answers for the change it was
/// built for, and a reroute to the version vectors that stopped checking the current
/// change would answer from the wrong vector. The history is X (actor A), Y (actor B,
/// depends on X), and Z (actor C, concurrent with both). The context for Y must report
/// X before Y, must not report Z before Y, and must not report Y before itself, for the
/// candidate in every position a caller can name.
#[test]
fn graph_causal_context_answers_for_its_change_in_both_orders() {
    let config = RuntimeConfig::default();
    let actor_a = actor("000000000000000000000000000000a1");
    let actor_b = actor("000000000000000000000000000000b2");
    let actor_c = actor("000000000000000000000000000000c3");
    let record = |actor_id, dependencies: Vec<ChangeId>, nonce: u8| {
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id,
                actor_sequence: 1,
                dependencies,
                transaction_id: TransactionId::from_bytes([nonce; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap()
    };
    let x = record(actor_a, Vec::new(), 1);
    let y = record(actor_b, vec![x.id()], 2);
    let z = record(actor_c, Vec::new(), 3);
    let (x_id, y_id, z_id) = (x.id(), y.id(), z.id());
    let mut graph = ChangeGraph::default();
    for record in [x, y, z] {
        graph.ingest_validated_record(record, &config).unwrap();
    }
    let context = GraphCausalContext::new(&graph);
    let x_op = OperationId::new(actor_a, 1, 0).unwrap();
    let y_op = OperationId::new(actor_b, 1, 0).unwrap();
    let z_op = OperationId::new(actor_c, 1, 0).unwrap();
    assert!(context.operation_happens_before(x_op, y_op), "X precedes Y");
    assert!(
        !context.operation_happens_before(z_op, y_op),
        "concurrent Z must not precede Y"
    );
    assert!(
        !context.operation_happens_before(y_op, y_op),
        "Y must not precede itself"
    );
    // RM4.5 R2c: the context no longer exposes change-level ancestry (it served the typed dataset
    // registers, which are generic registers now), so the same relation is asserted on the graph.
    assert!(graph.happens_before(x_id, y_id), "X is an ancestor of Y");
    assert!(
        !graph.happens_before(z_id, y_id),
        "Z is not an ancestor of Y"
    );
    assert!(
        !graph.happens_before(y_id, y_id),
        "Y is not its own ancestor"
    );
}

/// Failure detected (RM4.2 item 7, C4): a context built for change Y answers
/// `operation_happens_before(candidate, current)` for the change of `current`, not for Y.
/// An implementation that ignores `current` and always asks about Y answers Y for every
/// pair that has a different change as `current`, so the table below fails for the pair
/// (X as candidate, Z as current) and for (Z as candidate, X as current) alike. The check
/// runs in release builds as well, because the resolution is not behind a debug guard.
#[test]
fn graph_causal_context_resolves_current_for_every_pair() {
    let config = RuntimeConfig::default();
    let actor_a = actor("000000000000000000000000000000a4");
    let actor_b = actor("000000000000000000000000000000b5");
    let actor_c = actor("000000000000000000000000000000c6");
    let record = |actor_id, dependencies: Vec<ChangeId>, nonce: u8| {
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id,
                actor_sequence: 1,
                dependencies,
                transaction_id: TransactionId::from_bytes([nonce; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap()
    };
    let x = record(actor_a, Vec::new(), 4);
    let y = record(actor_b, vec![x.id()], 5);
    let z = record(actor_c, Vec::new(), 6);
    let (x_id, y_id, z_id) = (x.id(), y.id(), z.id());
    let mut graph = ChangeGraph::default();
    for record in [x, y, z] {
        graph.ingest_validated_record(record, &config).unwrap();
    }
    // Every pair below names its own change as `current` (RM4.5 R2c: the context holds no change
    // of its own any more, so the answer can only come from the change of `current`).
    let context = GraphCausalContext::new(&graph);
    let ops = [
        (OperationId::new(actor_a, 1, 0).unwrap(), x_id),
        (OperationId::new(actor_b, 1, 0).unwrap(), y_id),
        (OperationId::new(actor_c, 1, 0).unwrap(), z_id),
    ];
    let mut checked = 0;
    for (candidate, candidate_change) in ops {
        for (current, current_change) in ops {
            let expected = graph.happens_before(candidate_change, current_change);
            assert_eq!(
                context.operation_happens_before(candidate, current),
                expected,
                "candidate {candidate:?} against current {current:?}"
            );
            checked += 1;
        }
    }
    assert_eq!(
        checked, 9,
        "every ordered pair of the three changes is checked"
    );
    assert!(graph.happens_before(x_id, y_id) && !graph.happens_before(z_id, x_id));
}
