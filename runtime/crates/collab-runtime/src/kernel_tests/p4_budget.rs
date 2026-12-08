//! RM4.6 P4 (BK7): the budgets of ADR-0022 decision 8.5.
//!
//! * B-1: a valid, causally ready change is never refused for a budget, on every apply path.
//! * B-2: local authoring keeps a reserve (99% of a count or of the values, within 1 MiB of the
//!   bytes), judged on the staged state, and a refused command changes nothing.
//! * B-4: a snapshot past a budget is refused at admission.
//! * The accounting (`budget.rs`) is derived and never canonical: the three counts are exact, and the
//!   values and bytes are a running upper bound that a full encode resets to the exact numbers and
//!   that is proven sound against the exact measure over a seeded sequence of every operation kind.
//!
//! The thresholds are lowered with `budget_override` (test builds): a runtime captures the budgets in
//! force when it is built, so a small state reaches a budget.

use super::*;
use crate::budget::{breach, BudgetLimit, BudgetUsage};
use crate::counters;
use crate::tests::Sugar;
use collab_snapshot::kernel::{budget_override, Budgets, LOCAL_DEFINITION_RESERVE};
use collab_types::inline_catalog::InlineKind;
use collab_types::{CollabError, LimitKind, MarkBoundaryMode, MetadataValue, PlacementTarget};

fn limit(kind: LimitKind, actual: usize, maximum: usize) -> CollabError {
    CollabError::limit_exceeded(kind, actual, maximum)
}

/// A runtime built under the budgets in force on this thread.
fn author(actor: u8) -> DocumentRuntime {
    runtime(actor)
}

fn commit_dataset(runtime: &mut DocumentRuntime) -> Result<DeferredCommitResult> {
    let create = runtime.dataset_command(&fields());
    runtime.transact_deferred_hash(TransactionMetadata::default(), &[create])
}

/// Everything a refused command must leave as it was.
#[derive(Debug, PartialEq, Eq)]
struct Observed {
    state_hash: collab_types::KernelStateHash,
    snapshot: Vec<u8>,
    next_sequence: u64,
    accepted: usize,
    revision: u64,
    usage: BudgetUsage,
}

fn observed(runtime: &DocumentRuntime) -> Observed {
    Observed {
        state_hash: runtime.state_hash().unwrap(),
        snapshot: runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
        next_sequence: runtime.next_sequence,
        accepted: runtime.graph().accepted().len(),
        revision: runtime.revision,
        usage: runtime.budget_usage(),
    }
}

// ---- the decision, at its boundaries ------------------------------------------------------------

#[test]
fn the_decision_follows_the_five_budgets_at_their_boundaries() {
    // Rule B-2 (RM4.4 run 8, R3, migrated from the registry-only measure to the whole state): the
    // three counts, the values, and the bytes. A count and the values at ceil(0.99 x budget) and the
    // bytes at 63 MiB are the largest admitted states of the local reserve; one more is refused. The
    // hard budgets of rule B-3 and rule B-4 are the table of ADR-0022 decision 8.5.
    let mib = 1024 * 1024;
    let reserve = Budgets::HARD.local_reserve();
    assert_eq!(reserve.bytes, 63 * mib, "64 MiB less 1 MiB");
    assert_eq!(
        reserve.values, 1_038_091,
        "ceil(0.99 x 1,048,576), the total-values limit of SPEC-002"
    );
    assert_eq!(reserve.definitions, LOCAL_DEFINITION_RESERVE);
    for (thresholds, name) in [(reserve, "reserve"), (Budgets::HARD, "hard")] {
        let usage = |live, tombstoned, definitions, values: usize, bytes: usize| BudgetUsage {
            live_components: live,
            tombstoned_components: tombstoned,
            definitions,
            values_upper: values as u64,
            bytes_upper: bytes as u64,
        };
        let at = (
            thresholds.live_components,
            thresholds.tombstoned_components,
            thresholds.definitions,
            thresholds.values,
            thresholds.bytes,
        );
        assert_eq!(
            breach(&usage(at.0, at.1, at.2, at.3, at.4), &thresholds),
            None,
            "{name}: every budget at its threshold is admitted"
        );
        let cases = [
            (
                usage(at.0 + 1, at.1, at.2, at.3, at.4),
                limit(LimitKind::LiveComponents, at.0 + 1, at.0),
            ),
            (
                usage(at.0, at.1 + 1, at.2, at.3, at.4),
                limit(LimitKind::TombstonedComponents, at.1 + 1, at.1),
            ),
            (
                usage(at.0, at.1, at.2 + 1, at.3, at.4),
                limit(LimitKind::ComponentDefinitions, at.2 + 1, at.2),
            ),
            (
                usage(at.0, at.1, at.2, at.3 + 1, at.4),
                limit(LimitKind::SnapshotValues, at.3 + 1, at.3),
            ),
            (
                usage(at.0, at.1, at.2, at.3, at.4 + 1),
                limit(LimitKind::SnapshotBytes, at.4 + 1, at.4),
            ),
        ];
        for (over, expected) in cases {
            assert_eq!(
                breach(&over, &thresholds),
                Some(expected.clone()),
                "{name}: one over is refused with {expected:?}"
            );
        }
    }
}

// ---- B-1 and B-4: a replicated change is admitted, the snapshot of the state is refused ----------

#[test]
fn remote_change_past_the_live_budget_is_admitted_and_its_snapshot_is_refused() {
    // Rule B-1: a valid, causally ready change creating a component past the budget is admitted by
    // `apply_change`. Rule B-4: the snapshot of the resulting state is refused with LimitExceeded.
    // The remote author is built before the override, so it holds the hard budgets and creates
    // three components; the receiver holds live = 2.
    let mut remote = author(0x61);
    let mut changes = Vec::new();
    for _ in 0..3 {
        let created = commit_dataset(&mut remote).unwrap();
        changes.push(created.outbound_change);
    }
    let _lowered = budget_override(Budgets {
        live_components: 2,
        ..Budgets::HARD
    });
    let mut receiver = author(0x62);
    for change in &changes {
        receiver
            .apply_change(change)
            .expect("change admission admits the third component");
    }
    assert_eq!(receiver.budget_usage().live_components, 3);
    assert_eq!(
        receiver.check_budget(BudgetLimit::Hard).unwrap_err(),
        limit(LimitKind::LiveComponents, 3, 2),
        "the installed state is past the budget"
    );
    let expected = CollabError::ComponentKernel(ComponentKernelError::LimitExceeded {
        resource: "live components per scope",
        actual: 3,
        maximum: 2,
    });
    let snapshot = receiver.current_snapshot();
    let blob = snapshot.snapshot_blob_bytes().unwrap();
    assert_eq!(
        snapshot.clone().validate().map(|_| ()),
        Err(expected.clone())
    );
    assert_eq!(
        collab_snapshot::Snapshot::decode_canonical(&blob).map(|_| ()),
        Err(expected),
        "the blob of the state is refused at admission"
    );
    // The state keeps working: it is hashed, read, and extended by another valid replicated change.
    receiver.state_hash().unwrap();
    assert_eq!(receiver.component_state().unwrap().components().len(), 3);
}

#[test]
fn a_remote_change_is_admitted_past_the_local_reserve() {
    // Rule B-1 against rule B-2: the reserve binds local authoring only. The receiver holds live =
    // 10 (reserve 10) and applies twelve replicated components; its own next command is refused.
    let mut remote = author(0x63);
    let changes: Vec<Vec<u8>> = (0..12)
        .map(|_| commit_dataset(&mut remote).unwrap().outbound_change)
        .collect();
    let _lowered = budget_override(Budgets {
        live_components: 10,
        ..Budgets::HARD
    });
    let mut receiver = author(0x64);
    for change in &changes {
        receiver
            .apply_change(change)
            .expect("admitted past the reserve");
    }
    assert_eq!(receiver.budget_usage().live_components, 12);
    assert_eq!(
        commit_dataset(&mut receiver).unwrap_err(),
        limit(LimitKind::LiveComponents, 13, 10),
        "a local command past the reserve is refused"
    );
    // The silent path and a silent batch admit the same changes.
    let mut silent = author(0x65);
    for change in &changes {
        silent.apply_change_silent_deferred_hash(change).unwrap();
    }
    assert_eq!(silent.budget_usage().live_components, 12);
    let mut batched = author(0x66);
    {
        let mut batch = batched.begin_silent_record_batch();
        for change in &changes {
            batch
                .apply(std::sync::Arc::new(ChangeRecord::decode(change).unwrap()))
                .unwrap();
        }
        batch.commit();
    }
    assert_eq!(batched.budget_usage().live_components, 12);
}

#[test]
fn a_placement_log_past_the_old_cap_is_admitted_by_apply() {
    // The cap of 16,384 placement entries is gone from the apply path (rule B-1): a replica applies
    // 16,401 entries of one component, each its own change, and takes them all.
    let actor = ActorId::from_bytes([0x77; 16]);
    let (document_id, scope_id) = registry_document();
    let mut receiver = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([0x78; 16]));
    let definition = sugar::pinned_definition(&receiver, "core.dataset").unwrap();
    let create = Operation::ComponentCreate(collab_types::ComponentCreate {
        definition,
        initial_fields: BTreeMap::from([("columns".to_owned(), sugar::columns_value(&fields()))]),
        references: BTreeMap::new(),
    });
    let first = remote_change(actor, 1, Vec::new(), vec![create]);
    let component =
        collab_history::component_id_for_create(first.operation_id(0).unwrap()).unwrap();
    let mut previous = first.change_id().unwrap();
    let mut records = vec![ChangeRecord::from_body(first).unwrap()];
    let at_root = |action: fn(PlacementTarget, BlockRef, BlockRef) -> PlacementAction| {
        action(PlacementTarget::ScopeRoot, BlockRef::Start, BlockRef::End)
    };
    let attach = at_root(|target, before, after| PlacementAction::Attach {
        target,
        before,
        after,
    });
    let restore = at_root(|target, before, after| PlacementAction::Restore {
        target,
        before,
        after,
    });
    let actions: Vec<PlacementAction> = std::iter::once(attach)
        .chain((0..8_200).flat_map(|_| [PlacementAction::Tombstone, restore.clone()]))
        .collect();
    assert!(actions.len() > 16_384);
    for (index, action) in actions.into_iter().enumerate() {
        let body = remote_change(
            actor,
            index as u64 + 2,
            vec![previous],
            vec![Operation::ComponentPlacement(
                collab_types::ComponentPlacementOp {
                    component_id: component,
                    action,
                },
            )],
        );
        previous = body.change_id().unwrap();
        records.push(ChangeRecord::from_body(body).unwrap());
    }
    {
        let mut batch = receiver.begin_silent_record_batch();
        for record in records {
            batch.apply(std::sync::Arc::new(record)).unwrap();
        }
        batch.commit();
    }
    assert_eq!(
        receiver.component_kernel.explicit_placement_log().len(),
        16_401
    );
    assert_eq!(receiver.budget_usage().live_components, 1);
}

// ---- B-2: the local reserve, per budget -----------------------------------------------------------

#[test]
fn local_reserve_refuses_live_components_at_reserve_plus_one_and_admits_at_reserve() {
    // Live budget 10, reserve ceil(0.99 x 10) = 10: the tenth component is admitted, the eleventh is
    // refused with LiveComponents, and the refusal changes nothing.
    let _lowered = budget_override(Budgets {
        live_components: 10,
        ..Budgets::HARD
    });
    let mut runtime = author(0x71);
    for expected in 1..=10 {
        commit_dataset(&mut runtime).expect("at the reserve");
        assert_eq!(runtime.budget_usage().live_components, expected);
    }
    let before = observed(&runtime);
    assert_eq!(
        commit_dataset(&mut runtime).unwrap_err(),
        limit(LimitKind::LiveComponents, 11, 10)
    );
    assert_eq!(
        observed(&runtime),
        before,
        "a refused command changes nothing"
    );
    // The same command through the stepped transaction is refused at its step, and the stepped
    // transaction stays usable.
    let create = runtime.dataset_command(&fields());
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    assert_eq!(
        runtime.execute(handle, create).unwrap_err(),
        limit(LimitKind::LiveComponents, 11, 10)
    );
    runtime.abort(handle).unwrap();
    assert_eq!(observed(&runtime), before);
    // A command that does not add a live component is admitted at the reserve: a text, and a
    // tombstone, which moves one component from live to tombstoned.
    let root =
        runtime.transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText]);
    assert!(root.is_ok(), "a root text is not a component: {root:?}");
}

#[test]
fn local_reserve_refuses_tombstoned_components_at_reserve_plus_one_and_admits_at_reserve() {
    let _lowered = budget_override(Budgets {
        tombstoned_components: 10,
        ..Budgets::HARD
    });
    let mut runtime = author(0x72);
    let components: Vec<ComponentId> = (0..11)
        .map(|_| created_components(&commit_dataset(&mut runtime).unwrap().created)[0])
        .collect();
    let tombstone = |runtime: &mut DocumentRuntime, component_id| {
        runtime.transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::TombstoneComponent { component_id }],
        )
    };
    for (index, component) in components.iter().take(10).enumerate() {
        tombstone(&mut runtime, *component).expect("at the reserve");
        assert_eq!(runtime.budget_usage().tombstoned_components, index + 1);
    }
    assert_eq!(runtime.budget_usage().live_components, 1);
    let before = observed(&runtime);
    assert_eq!(
        tombstone(&mut runtime, components[10]).unwrap_err(),
        limit(LimitKind::TombstonedComponents, 11, 10)
    );
    assert_eq!(
        observed(&runtime),
        before,
        "a refused command changes nothing"
    );
    // A restore lowers the tombstoned count and is admitted at the reserve.
    runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::RestoreComponent {
                component_id: components[0],
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .expect("a restore at the reserve");
    assert_eq!(runtime.budget_usage().tombstoned_components, 9);
}

#[test]
fn local_reserve_refuses_definitions_at_reserve_plus_one_and_admits_at_reserve() {
    // The definition budget is the official set plus fifteen. Below 100 the reserve, which is
    // ceil(0.99 x budget), equals the budget.
    let official = collab_snapshot::kernel::ComponentRegistry::official()
        .definitions()
        .count();
    let budget = official + 15;
    let _lowered = budget_override(Budgets {
        definitions: budget,
        ..Budgets::HARD
    });
    let mut runtime = author(0x73);
    assert_eq!(runtime.budget_usage().definitions, official);
    let fill: Vec<CanonicalValue> = (0..15)
        .map(|index| custom_dataset_definition(&format!("example.fill-{index:02}")))
        .collect();
    runtime
        .transact_deferred_hash(TransactionMetadata::default(), &[append_command(fill)])
        .expect("the official set and fifteen are at the reserve");
    assert_eq!(runtime.budget_usage().definitions, budget);
    let before = observed(&runtime);
    assert_eq!(
        runtime
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[append_command(vec![custom_dataset_definition(
                    "example.over"
                )])],
            )
            .unwrap_err(),
        limit(LimitKind::ComponentDefinitions, budget + 1, budget)
    );
    assert_eq!(
        observed(&runtime),
        before,
        "a refused command changes nothing"
    );
    // Provenance alone adds no entry, so the count stays at the budget and the append is admitted.
    runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[append_command(vec![custom_dataset_definition(
                "example.fill-00",
            )])],
        )
        .expect("a provenance-only append at the reserve is admitted");
    assert_eq!(runtime.budget_usage().definitions, budget);
}

/// The values budget whose local reserve is `reserve`: the reserve is ceil(0.99 x budget), which
/// takes every integer value as the budget grows by one.
fn values_budget_for_reserve(reserve: usize) -> Budgets {
    (1usize..)
        .map(|values| Budgets {
            values,
            ..Budgets::HARD
        })
        .find(|budgets| budgets.local_reserve().values == reserve)
        .expect("every reserve is reached")
}

/// The bytes budget whose local reserve is `reserve`: the budget less 1/64 of it, which takes every
/// integer value as the budget grows by one.
fn bytes_budget_for_reserve(reserve: usize) -> Budgets {
    (1usize..)
        .map(|bytes| Budgets {
            bytes,
            ..Budgets::HARD
        })
        .find(|budgets| budgets.local_reserve().bytes == reserve)
        .expect("every reserve is reached")
}

#[test]
fn values_and_bytes_are_judged_on_the_exact_staged_state() {
    // The values and the bytes are not counts. The cheap bound only decides whether to measure: a
    // staged change whose bound crosses a threshold is judged by the exact measure of its staged
    // state, so a command is admitted exactly when the state after it is within the reserve.
    let mut base = author(0x74);
    commit_dataset(&mut base).unwrap();
    let exact = base.exact_budget_usage().unwrap();

    // At rest: threshold == exact admits, threshold == exact - 1 refuses.
    let values_at = values_budget_for_reserve(exact.values_upper as usize);
    let bytes_at = bytes_budget_for_reserve(exact.bytes_upper as usize);
    assert_eq!(values_at.local_reserve().values as u64, exact.values_upper);
    assert_eq!(bytes_at.local_reserve().bytes as u64, exact.bytes_upper);
    let mut twin = base.clone().with_budgets(values_at);
    twin.check_budget(BudgetLimit::LocalReserve)
        .expect("values at the reserve");
    let under = values_budget_for_reserve(exact.values_upper as usize - 1);
    let mut twin = base.clone().with_budgets(under);
    assert_eq!(
        twin.check_budget(BudgetLimit::LocalReserve).unwrap_err(),
        limit(
            LimitKind::SnapshotValues,
            exact.values_upper as usize,
            exact.values_upper as usize - 1
        )
    );
    let mut twin = base.clone().with_budgets(bytes_at);
    twin.check_budget(BudgetLimit::LocalReserve)
        .expect("bytes at the reserve");
    let under = bytes_budget_for_reserve(exact.bytes_upper as usize - 1);
    let mut twin = base.clone().with_budgets(under);
    assert_eq!(
        twin.check_budget(BudgetLimit::LocalReserve).unwrap_err(),
        limit(
            LimitKind::SnapshotBytes,
            exact.bytes_upper as usize,
            exact.bytes_upper as usize - 1
        )
    );

    // A command: the exact numbers after it are what a probe measures once it is installed.
    let root = base
        .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let text = match root.created.as_slice() {
        [CreatedIdentity::RootText(text)] => *text,
        other => panic!("a root text, got {other:?}"),
    };
    let exact = base.exact_budget_usage().unwrap();
    let keystroke = Command::InsertText {
        text_id: text,
        scalar_index: 0,
        text: "k".into(),
    };
    let mut probe = base.clone();
    probe
        .transact_deferred_hash(
            TransactionMetadata::default(),
            std::slice::from_ref(&keystroke),
        )
        .unwrap();
    let grown = probe.budget_usage();
    let after = probe.exact_budget_usage().unwrap();
    assert!(
        after.values_upper > exact.values_upper && after.bytes_upper > exact.bytes_upper,
        "a keystroke grows both measures"
    );
    assert!(
        after.values_upper < grown.values_upper && after.bytes_upper < grown.bytes_upper,
        "the bound is above the exact measure, so the staged check has to measure"
    );

    let attempt = |budgets: Budgets| {
        let mut runtime = base.clone().with_budgets(budgets);
        let before = observed(&runtime);
        let result = runtime.transact_deferred_hash(
            TransactionMetadata::default(),
            std::slice::from_ref(&keystroke),
        );
        match &result {
            Ok(_) => assert_eq!(
                runtime.exact_budget_usage().unwrap(),
                after,
                "the staged measure was the measure of the installed state"
            ),
            Err(_) => assert_eq!(observed(&runtime), before, "a refusal changes nothing"),
        }
        result
    };
    attempt(values_budget_for_reserve(after.values_upper as usize))
        .expect("the state after the command is at the values reserve");
    assert_eq!(
        attempt(values_budget_for_reserve(after.values_upper as usize - 1)).unwrap_err(),
        limit(
            LimitKind::SnapshotValues,
            after.values_upper as usize,
            after.values_upper as usize - 1
        ),
        "one value over the reserve is refused, with the exact count"
    );
    attempt(bytes_budget_for_reserve(after.bytes_upper as usize))
        .expect("the state after the command is at the bytes reserve");
    assert_eq!(
        attempt(bytes_budget_for_reserve(after.bytes_upper as usize - 1)).unwrap_err(),
        limit(
            LimitKind::SnapshotBytes,
            after.bytes_upper as usize,
            after.bytes_upper as usize - 1
        ),
        "one byte over the reserve is refused, with the exact count"
    );
}

#[test]
fn a_refused_command_of_a_stepped_transaction_leaves_the_transaction_as_it_was() {
    // Reserve live = 10: nine datasets exist, a transaction creates a tenth (admitted), its next
    // create is refused at its step, and the transaction, which stays open with the first create
    // only, commits one component.
    let _lowered = budget_override(Budgets {
        live_components: 10,
        ..Budgets::HARD
    });
    let mut runtime = author(0x75);
    for _ in 0..9 {
        commit_dataset(&mut runtime).unwrap();
    }
    let before = observed(&runtime);
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let create = runtime.dataset_command(&fields());
    let first = runtime.execute(handle, create.clone()).unwrap();
    assert_eq!(
        first.created.len(),
        1,
        "a dataset reports its component and no text"
    );
    assert_eq!(
        runtime.execute(handle, create.clone()).unwrap_err(),
        limit(LimitKind::LiveComponents, 11, 10)
    );
    assert_eq!(
        runtime.execute(handle, create).unwrap_err(),
        limit(LimitKind::LiveComponents, 11, 10),
        "the refusal is repeatable: the overlay holds the first create only"
    );
    assert_eq!(observed(&runtime), before, "the live state never moved");
    let commit = runtime.commit_deferred_hash(handle).unwrap();
    assert_eq!(
        runtime.budget_usage().live_components,
        10,
        "one component, from the first step"
    );
    assert_eq!(created_components(&commit.created).len(), 1);
}

#[test]
fn a_transaction_that_crosses_at_its_commit_is_refused_whole() {
    // Two commands that each stay within the reserve alone but not together are refused by the
    // first step that crosses; a transaction whose total crosses at the commit (a tombstone adds
    // to tombstoned while a create adds to live) is judged on its whole staged state.
    let _lowered = budget_override(Budgets {
        live_components: 10,
        ..Budgets::HARD
    });
    let mut runtime = author(0x76);
    for _ in 0..9 {
        commit_dataset(&mut runtime).unwrap();
    }
    let before = observed(&runtime);
    let create = runtime.dataset_command(&fields());
    let refused = runtime.transact_deferred_hash(
        TransactionMetadata::default(),
        &[create.clone(), create.clone()],
    );
    assert_eq!(
        refused.unwrap_err(),
        limit(LimitKind::LiveComponents, 11, 10)
    );
    assert_eq!(observed(&runtime), before);
    runtime
        .transact_deferred_hash(TransactionMetadata::default(), &[create])
        .expect("one create reaches the reserve");
}

// ---- the registry reserve, migrated to the whole-state check --------------------------------------

#[test]
fn local_reserve_refuses_a_template_heavy_set_on_values_far_below_1014_definitions() {
    // RM4.4 run 8 (R3), migrated: slot-heavy definitions reach the value reserve of 1,038,091 in
    // about 150 definitions, far below the 1,014-definition count reserve, and the refusal now
    // names the values of the whole snapshot (`LimitKind::SnapshotValues`).
    let mut runtime = author(0x79);
    let keys: Vec<(String, u64)> = (0..64).map(|i| (format!("example.k-{i:02}"), 1)).collect();
    let key_definitions: Vec<CanonicalValue> = keys
        .iter()
        .map(|(name, _)| custom_dataset_definition(name))
        .collect();
    runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[append_command(key_definitions)],
        )
        .unwrap();
    let mut refusal = None;
    for batch in 0..60u64 {
        let definitions: Vec<CanonicalValue> = (0..10)
            .map(|index| slot_heavy_dataset(&format!("example.heavy-{batch:02}-{index}"), &keys))
            .collect();
        match runtime.transact_deferred_hash(
            TransactionMetadata::default(),
            &[append_command(definitions)],
        ) {
            Ok(_) => {}
            Err(error) => {
                refusal = Some(error);
                break;
            }
        }
    }
    let refusal = refusal.expect("the value budget refuses a template-heavy set");
    let reserve = Budgets::HARD.local_reserve();
    assert!(
        matches!(
            refusal,
            CollabError::LimitExceeded {
                limit: LimitKind::SnapshotValues,
                maximum,
                ..
            } if maximum == reserve.values as u64
        ),
        "the refusal names the value budget, got {refusal:?}"
    );
    let admitted = runtime.component_registry().definitions().count();
    assert!(
        admitted < LOCAL_DEFINITION_RESERVE / 2,
        "far below the count reserve, admitted {admitted}"
    );
    let exact = runtime.exact_budget_usage().unwrap();
    assert!(
        exact.values_upper <= reserve.values as u64,
        "the admitted state stays within the value reserve: {}",
        exact.values_upper
    );
}

/// A dataset-profile definition with twenty slots that each allow every key of `keys`: the values
/// of a template-heavy definition (RM4.4 run 8, R3).
fn slot_heavy_dataset(type_id: &str, keys: &[(String, u64)]) -> CanonicalValue {
    let mut manifest = custom_dataset_definition(type_id);
    let CanonicalValue::Map(entries) = &mut manifest else {
        panic!()
    };
    let (_, slots) = entries
        .iter_mut()
        .find(|(key, _)| key == &CanonicalValue::Text("slots".into()))
        .unwrap();
    let slot = |allowed: &[(String, u64)]| {
        CanonicalValue::Map(vec![
            (
                CanonicalValue::Text("allowed_definitions".into()),
                CanonicalValue::Array(
                    allowed
                        .iter()
                        .map(|(name, version)| {
                            CanonicalValue::Map(vec![
                                (
                                    CanonicalValue::Text("schema_version".into()),
                                    CanonicalValue::Int((*version).into()),
                                ),
                                (
                                    CanonicalValue::Text("type_id".into()),
                                    CanonicalValue::Text(name.clone()),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
            (CanonicalValue::Text("max".into()), CanonicalValue::Null),
            (CanonicalValue::Text("min".into()), CanonicalValue::Int(0)),
        ])
    };
    *slots = CanonicalValue::Map(
        (0..20)
            .map(|index| (CanonicalValue::Text(format!("slot{index:02}")), slot(keys)))
            .collect(),
    );
    manifest
}

// ---- the accounting ---------------------------------------------------------------------------------

#[test]
fn a_snapshot_resets_the_upper_bound_to_the_exact_numbers() {
    // The upper bound grows by the growth bound of every installed change and is reset to the exact
    // numbers whenever the runtime encodes a snapshot: a state hash, a snapshot blob, a restore.
    let mut runtime = author(0x7a);
    commit_dataset(&mut runtime).unwrap();
    let grown = runtime.budget_usage();
    let exact = runtime.exact_budget_usage().unwrap();
    assert!(exact.bytes_upper <= grown.bytes_upper && exact.values_upper <= grown.values_upper);
    assert_eq!(
        runtime.budget_usage(),
        exact,
        "an exact usage is the upper bound"
    );
    let blob = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    assert_eq!(
        exact.bytes_upper,
        blob.len() as u64,
        "bytes is the blob length"
    );
    let state_values = {
        let state = collab_codec::decode_canonical(&blob).unwrap();
        let collab_codec::CborValue::Map(fields) = state else {
            panic!("a snapshot is a map")
        };
        let state = fields
            .into_iter()
            .find_map(|(key, value)| {
                (key == collab_codec::CborValue::Text("canonical_state".into())).then_some(value)
            })
            .unwrap();
        let collab_codec::CborValue::Bytes(state) = state else {
            panic!("the nested state is a byte string")
        };
        collab_codec::cbor_value_count(&state).unwrap()
    };
    assert!(
        exact.values_upper >= state_values as u64,
        "values count at least the canonical state: {} against {state_values}",
        exact.values_upper
    );
    // A runtime restored from that blob measures the same, without a first command.
    let restored = DocumentRuntime::from_snapshot(
        collab_snapshot::Snapshot::decode_canonical(&blob).unwrap(),
        ActorId::from_bytes([0x7b; 16]),
    )
    .unwrap();
    assert_eq!(restored.budget_usage(), exact);
    // The wrapper holds nine values and five per change besides its dependencies: the larger of the
    // two decodes is the measure.
    let wrapper_values = collab_codec::cbor_value_count(&blob).unwrap() as u64;
    assert!(exact.values_upper >= wrapper_values);
}

#[test]
fn a_rebuild_leaves_the_upper_bound_unknown_until_the_next_exact_measure() {
    // A rebuild (a compacted restore, a fork replacement, a quarantine) replaces the stores, so no
    // running bound can describe them: the next check measures exactly, once.
    let mut runtime = author(0x7c);
    commit_dataset(&mut runtime).unwrap();
    runtime.rebuild_materialized().unwrap();
    assert_eq!(runtime.budget_usage().bytes_upper, u64::MAX);
    runtime.check_budget(BudgetLimit::LocalReserve).unwrap();
    let usage = runtime.budget_usage();
    assert!(usage.bytes_upper < u64::MAX && usage.values_upper < u64::MAX);
}

#[test]
fn check_budget_encodes_no_snapshot_far_below_the_budget() {
    // The cost of the check is O(1): a document far below every budget is checked, and edited, with
    // no snapshot encode, at 10 blocks and at 1,000 blocks alike.
    let mut encodes = Vec::new();
    for blocks in [10usize, 1_000] {
        let mut runtime = author(0x7d);
        let mut placed = Vec::new();
        let mut next = 0;
        while next < blocks {
            let chunk = (blocks - next).min(50);
            let spec: Vec<(TextBlockKind, usize)> = (0..chunk)
                .map(|offset| (TextBlockKind::Paragraph, next + offset))
                .collect();
            let result =
                sugar::transact_text_blocks(&mut runtime, TransactionMetadata::default(), &spec)
                    .unwrap();
            for pair in result.created.chunks(2) {
                if let [CreatedIdentity::Component(_), CreatedIdentity::Text(text)] = pair {
                    placed.push(*text);
                }
            }
            next += chunk;
        }
        assert_eq!(placed.len(), blocks);
        runtime.exact_budget_usage().unwrap();
        counters::reset();
        runtime.check_budget(BudgetLimit::Hard).unwrap();
        runtime.check_budget(BudgetLimit::LocalReserve).unwrap();
        runtime
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: placed[blocks / 2],
                    scalar_index: 0,
                    text: "k".into(),
                }],
            )
            .unwrap();
        let usage = runtime.budget_usage();
        assert!(
            usage.values_upper < Budgets::HARD.local_reserve().values as u64
                && usage.bytes_upper < Budgets::HARD.local_reserve().bytes as u64,
            "{blocks} blocks stay far below the budget: {usage:?}"
        );
        encodes.push(counters::read().snapshot_encodes);
    }
    assert_eq!(encodes, vec![0, 0], "no check or commit encoded a snapshot");
}

#[test]
fn a_check_encodes_exactly_once_when_the_bound_crosses() {
    // When the cheap bound crosses a threshold the check measures the state exactly, once: the
    // second check of the same state encodes nothing.
    let mut runtime = author(0x7e);
    commit_dataset(&mut runtime).unwrap();
    let exact = runtime.exact_budget_usage().unwrap();
    let crossing = values_budget_for_reserve(exact.values_upper as usize + 10);
    let mut runtime = runtime.with_budgets(crossing);
    // The commit's own growth bound crosses the threshold although the exact state does not.
    counters::reset();
    runtime
        .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
        .ok();
    assert!(
        counters::read().snapshot_encodes <= 1,
        "one exact measure at most for one command"
    );
    counters::reset();
    let _ = runtime.check_budget(BudgetLimit::LocalReserve);
    let _ = runtime.check_budget(BudgetLimit::LocalReserve);
    assert_eq!(
        counters::read().snapshot_encodes,
        0,
        "the measure was exact, so the bound is exact and nothing is encoded again"
    );
}

// ---- the growth bound is sound --------------------------------------------------------------------

/// A seeded generator (xorshift): the sequence is the same on every run.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn percent(&mut self, p: u64) -> bool {
        self.next() % 100 < p
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            None
        } else {
            Some(&items[self.below(items.len())])
        }
    }
}

/// A generic definition with `owned` owned texts and a `children` slot that admits itself and the
/// official blocks: the official paragraph manifest retyped, so every shape is one the registry
/// already admits.
fn owned_texts_definition(type_id: &str, owned: usize) -> CanonicalValue {
    let mut manifest = official_manifest_with_type("core.paragraph", 1, type_id);
    let CanonicalValue::Map(entries) = &mut manifest else {
        panic!("official manifests are maps")
    };
    for (key, value) in entries.iter_mut() {
        if key == &CanonicalValue::Text("fields".into()) {
            let CanonicalValue::Map(fields) = value else {
                panic!("fields are a map")
            };
            let text = fields
                .iter()
                .find(|(name, _)| name == &CanonicalValue::Text("text".into()))
                .map(|(_, spec)| spec.clone())
                .expect("the paragraph owns a text");
            // The text commands of the manifest name the field `text`, so it stays, and the other
            // owned texts take the names t00, t01, and so on.
            let mut renamed: Vec<(CanonicalValue, CanonicalValue)> =
                vec![(CanonicalValue::Text("text".into()), text.clone())];
            renamed.extend(
                (0..owned - 1)
                    .map(|index| (CanonicalValue::Text(format!("t{index:02}")), text.clone())),
            );
            renamed.sort_by(|a, b| match (&a.0, &b.0) {
                (CanonicalValue::Text(x), CanonicalValue::Text(y)) => {
                    x.len().cmp(&y.len()).then_with(|| x.cmp(y))
                }
                _ => std::cmp::Ordering::Equal,
            });
            // An optional state field and an optional map field, which a write may clear (rule P6;
            // the dataset refuses a Clear of its cells, rule D4).
            let text_schema = |max: i128| {
                CanonicalValue::Map(vec![
                    (
                        CanonicalValue::Text("type".into()),
                        CanonicalValue::Text("text".into()),
                    ),
                    (
                        CanonicalValue::Text("max_bytes".into()),
                        CanonicalValue::Int(max),
                    ),
                ])
            };
            let int_schema = CanonicalValue::Map(vec![
                (CanonicalValue::Text("max".into()), CanonicalValue::Int(100)),
                (CanonicalValue::Text("min".into()), CanonicalValue::Int(0)),
                (
                    CanonicalValue::Text("type".into()),
                    CanonicalValue::Text("int".into()),
                ),
            ]);
            renamed.push((
                CanonicalValue::Text("note".into()),
                CanonicalValue::Map(vec![
                    (
                        CanonicalValue::Text("kind".into()),
                        CanonicalValue::Text("profile_state".into()),
                    ),
                    (
                        CanonicalValue::Text("required".into()),
                        CanonicalValue::Bool(false),
                    ),
                    (
                        CanonicalValue::Text("immutable".into()),
                        CanonicalValue::Bool(false),
                    ),
                    (
                        CanonicalValue::Text("state_class".into()),
                        CanonicalValue::Text("replicated".into()),
                    ),
                    (CanonicalValue::Text("value_schema".into()), text_schema(64)),
                ]),
            ));
            renamed.push((
                CanonicalValue::Text("tags".into()),
                CanonicalValue::Map(vec![
                    (
                        CanonicalValue::Text("kind".into()),
                        CanonicalValue::Text("profile_map".into()),
                    ),
                    (
                        CanonicalValue::Text("required".into()),
                        CanonicalValue::Bool(false),
                    ),
                    (CanonicalValue::Text("key_schema".into()), text_schema(32)),
                    (
                        CanonicalValue::Text("state_class".into()),
                        CanonicalValue::Text("replicated".into()),
                    ),
                    (CanonicalValue::Text("value_schema".into()), int_schema),
                ]),
            ));
            renamed.sort_by(|a, b| match (&a.0, &b.0) {
                (CanonicalValue::Text(x), CanonicalValue::Text(y)) => {
                    x.len().cmp(&y.len()).then_with(|| x.cmp(y))
                }
                _ => std::cmp::Ordering::Equal,
            });
            *fields = renamed;
        }
        if key == &CanonicalValue::Text("slots".into()) {
            *value = CanonicalValue::Map(vec![(
                CanonicalValue::Text("children".into()),
                container_slot(
                    &[("core.dataset", 1), ("core.paragraph", 1), (type_id, 1)],
                    None,
                ),
            )]);
        }
    }
    manifest
}

/// What the generator knows of the document it drives.
struct Fixture {
    rng: Rng,
    custom: u32,
    /// The definition of the appended container, once the document holds one.
    container: Option<PinnedDefinitionKey>,
    wide: Option<PinnedDefinitionKey>,
}

/// One kind of change and how often the sequence produced it.
const KINDS: [&str; 21] = [
    "36 create root text",
    "32 insert text",
    "35 insert inline",
    "33 delete text",
    "34 set mark",
    "34 clear mark",
    "80 create comment",
    "81 reply to comment",
    "82 set comment status",
    "128 attach",
    "128 move",
    "128 detach",
    "128 tombstone (cascade)",
    "128 restore (cascade)",
    "129 create official component",
    "129 create appended component with 64 owned texts",
    "130 set field",
    "130 clear field",
    "131 append definitions",
    "131 re-carry definitions",
    "129 and 128 of a text block in one change",
];

/// One generated step: the commands of a transaction, or a text block created and placed in one
/// change (operations 129 and 128 together, with the placement landing among the blocks).
enum Step {
    Commands(Vec<Command>),
    Block(TextBlockKind, usize),
}

fn kind_index(name: &str) -> usize {
    KINDS.iter().position(|kind| *kind == name).unwrap()
}

/// One generated command and the kind that it exercises.
fn generate_commands(
    fixture: &mut Fixture,
    runtime: &DocumentRuntime,
) -> Option<(usize, Vec<Command>)> {
    let rng = &mut fixture.rng;
    let texts: Vec<TextId> = runtime.texts.keys().copied().collect();
    let components: Vec<ComponentId> = runtime
        .component_kernel
        .generic_components()
        .map(|component| component.component_id())
        .collect();
    let datasets: Vec<ComponentId> = runtime
        .component_kernel
        .generic_components()
        .filter(|component| component.definition().type_id == "core.dataset")
        .map(|component| component.component_id())
        .collect();
    let headings: Vec<ComponentId> = runtime
        .component_kernel
        .generic_components()
        .filter(|component| component.definition().type_id == "core.heading")
        .map(|component| component.component_id())
        .collect();
    let paragraphs: Vec<ComponentId> = runtime
        .component_kernel
        .generic_components()
        .filter(|component| component.definition().type_id == "core.paragraph")
        .map(|component| component.component_id())
        .collect();
    let containers: Vec<ComponentId> = runtime
        .component_kernel
        .generic_components()
        .filter(|component| component.definition().type_id.starts_with("x.container"))
        .map(|component| component.component_id())
        .collect();
    let appended: Vec<ComponentId> = runtime
        .component_kernel
        .generic_components()
        .filter(|component| component.definition().type_id.starts_with("x."))
        .map(|component| component.component_id())
        .collect();
    let scalar_len = |text: TextId| runtime.visible_text(text).chars().count();
    let words = ["a", "bc", "é", "😀", "line", "a longer run of text"];
    let small = components.len() < 40;
    match rng.below(28) {
        0 if runtime.component_kernel.root_texts().count() < 6 => Some((
            kind_index("36 create root text"),
            vec![Command::CreateRootText],
        )),
        1..=4 => {
            let text = *rng.pick(&texts)?;
            if scalar_len(text) > 160 {
                return None;
            }
            let at = rng.below(scalar_len(text) + 1);
            Some((
                kind_index("32 insert text"),
                vec![Command::InsertText {
                    text_id: text,
                    scalar_index: at,
                    text: (*rng.pick(&words).unwrap()).into(),
                }],
            ))
        }
        5 => {
            let text = *rng.pick(&texts)?;
            let len = scalar_len(text);
            if len == 0 {
                return None;
            }
            let start = rng.below(len);
            let end = start + 1 + rng.below(len - start);
            Some((
                kind_index("33 delete text"),
                vec![Command::DeleteText {
                    text_id: text,
                    start_scalar: start,
                    end_scalar: end,
                }],
            ))
        }
        6 | 7 => {
            let text = *rng.pick(&texts)?;
            let len = scalar_len(text);
            let start = rng.below(len + 1);
            let end = start + rng.below(len - start + 1);
            if rng.percent(70) {
                Some((
                    kind_index("34 set mark"),
                    vec![Command::SetMark {
                        text_id: text,
                        start_scalar: start,
                        end_scalar: end,
                        key: ["core.bold", "core.italic", "core.underline"][rng.below(3)].into(),
                        value: CanonicalValue::Bool(true),
                        boundary_mode: MarkBoundaryMode::Fixed,
                    }],
                ))
            } else {
                Some((
                    kind_index("34 clear mark"),
                    vec![Command::ClearMark {
                        text_id: text,
                        start_scalar: start,
                        end_scalar: end,
                        key: "core.bold".into(),
                        boundary_mode: MarkBoundaryMode::Fixed,
                    }],
                ))
            }
        }
        8 => {
            let text = *rng.pick(&texts)?;
            let len = scalar_len(text);
            let start = rng.below(len + 1);
            let end = start + rng.below(len - start + 1);
            Some((
                kind_index("80 create comment"),
                vec![Command::CreateTextComment {
                    text_id: text,
                    start_scalar: start,
                    end_scalar: end,
                    body: "a note that is a little longer than the others".into(),
                    created_by: MetadataValue::Text("alice".into()),
                    quoted_context: None,
                }],
            ))
        }
        9 | 10 if small => {
            // 129 of an official component, then (in the same change) its placement.
            let command = match rng.below(5) {
                0 => sugar::create_text_block_command(runtime, TextBlockKind::Paragraph).unwrap(),
                1 => sugar::create_text_block_command(
                    runtime,
                    TextBlockKind::Heading {
                        level: 1 + rng.below(3) as u8,
                    },
                )
                .unwrap(),
                2 => runtime.dataset_command(&fields()),
                3 => {
                    let dataset = *rng.pick(&datasets)?;
                    runtime.table_view_command(dataset)
                }
                _ => {
                    let dataset = *rng.pick(&datasets)?;
                    runtime.chart_view_command(dataset, "name", "score")
                }
            };
            Some((kind_index("129 create official component"), vec![command]))
        }
        11 if small && appended.len() < 14 => {
            let wide = fixture.wide.clone()?;
            Some((
                kind_index("129 create appended component with 64 owned texts"),
                vec![Command::CreateComponent {
                    definition: wide,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            ))
        }
        12 if small => {
            let container = fixture.container.clone()?;
            Some((
                kind_index("129 create appended component with 64 owned texts"),
                vec![Command::CreateComponent {
                    definition: container,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            ))
        }
        13 | 14 => {
            // An attach under a container's slot, or at the root: a cascade grows with the depth.
            let (component, target) = if !containers.is_empty() && rng.percent(70) {
                let parent = *rng.pick(&containers)?;
                let children: Vec<ComponentId> = datasets
                    .iter()
                    .chain(containers.iter())
                    .chain(paragraphs.iter())
                    .copied()
                    .filter(|id| *id != parent)
                    .collect();
                (
                    *rng.pick(&children)?,
                    PlacementTarget::ComponentSlot {
                        parent,
                        slot: "children".into(),
                    },
                )
            } else {
                (*rng.pick(&components)?, PlacementTarget::ScopeRoot)
            };
            let others: Vec<ComponentId> = components
                .iter()
                .copied()
                .filter(|id| *id != component)
                .collect();
            let anchor = |rng: &mut Rng| {
                if others.is_empty() || rng.percent(50) {
                    None
                } else {
                    Some(BlockRef::Component(*rng.pick(&others).unwrap()))
                }
            };
            let before = anchor(rng).unwrap_or(BlockRef::Start);
            let after = anchor(rng).unwrap_or(BlockRef::End);
            if rng.percent(50) {
                Some((
                    kind_index("128 attach"),
                    vec![Command::AttachComponent {
                        component_id: component,
                        target,
                        before,
                        after,
                    }],
                ))
            } else {
                Some((
                    kind_index("128 move"),
                    vec![Command::MoveComponent {
                        component_id: component,
                        target,
                        before,
                        after,
                    }],
                ))
            }
        }
        15 => {
            let component = *rng.pick(&components)?;
            Some((
                kind_index("128 detach"),
                vec![Command::DetachComponent {
                    component_id: component,
                }],
            ))
        }
        16 | 17 => {
            let component = if !containers.is_empty() && rng.percent(70) {
                *rng.pick(&containers)?
            } else {
                *rng.pick(&components)?
            };
            Some((
                kind_index("128 tombstone (cascade)"),
                vec![Command::TombstoneComponent {
                    component_id: component,
                }],
            ))
        }
        18 | 19 => {
            let component = if !containers.is_empty() && rng.percent(70) {
                *rng.pick(&containers)?
            } else {
                *rng.pick(&components)?
            };
            Some((
                kind_index("128 restore (cascade)"),
                vec![Command::RestoreComponent {
                    component_id: component,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            ))
        }
        20 | 21 => {
            if !datasets.is_empty() && rng.percent(70) {
                let dataset = *rng.pick(&datasets)?;
                let row = ["row", "other", "third"][rng.below(3)];
                if rng.percent(75) {
                    Some((
                        kind_index("130 set field"),
                        vec![sugar::set_dataset_cell_command(
                            dataset,
                            row,
                            "score",
                            &DatasetCellValue::Int(rng.below(1000) as i64),
                        )
                        .unwrap()],
                    ))
                } else {
                    Some((
                        kind_index("130 clear field"),
                        vec![Command::SetField {
                            component_id: dataset,
                            field: "cells".into(),
                            key: Some(
                                collab_snapshot::kernel::dataset_cell_key(row, "score").unwrap(),
                            ),
                            value: MarkValue::Clear,
                        }],
                    ))
                }
            } else if !appended.is_empty() && rng.percent(70) {
                let component = *rng.pick(&appended)?;
                match rng.below(4) {
                    0 => Some((
                        kind_index("130 set field"),
                        vec![Command::SetField {
                            component_id: component,
                            field: "note".into(),
                            key: None,
                            value: MarkValue::Set(CanonicalValue::Text("a note".into())),
                        }],
                    )),
                    1 => Some((
                        kind_index("130 clear field"),
                        vec![Command::SetField {
                            component_id: component,
                            field: "note".into(),
                            key: None,
                            value: MarkValue::Clear,
                        }],
                    )),
                    2 => Some((
                        kind_index("130 set field"),
                        vec![Command::SetField {
                            component_id: component,
                            field: "tags".into(),
                            key: Some(["a", "b", "c"][rng.below(3)].into()),
                            value: MarkValue::Set(CanonicalValue::Int(rng.below(100) as i128)),
                        }],
                    )),
                    _ => Some((
                        kind_index("130 clear field"),
                        vec![Command::SetField {
                            component_id: component,
                            field: "tags".into(),
                            key: Some(["a", "b", "c"][rng.below(3)].into()),
                            value: MarkValue::Clear,
                        }],
                    )),
                }
            } else {
                let heading = *rng.pick(&headings)?;
                Some((
                    kind_index("130 set field"),
                    vec![Command::SetField {
                        component_id: heading,
                        field: "level".into(),
                        key: None,
                        value: MarkValue::Set(CanonicalValue::Int(1 + rng.below(4) as i128)),
                    }],
                ))
            }
        }
        22 if fixture.custom < 12 => {
            fixture.custom += 1;
            let id = fixture.custom;
            let definition = match rng.below(4) {
                0 => custom_dataset_definition(&format!("x.dataset.n{id}")),
                1 => owned_texts_definition(&format!("x.wide.n{id}"), 64),
                2 => owned_texts_definition(&format!("x.container.n{id}"), 1),
                _ => owned_texts_definition(&format!("x.small.n{id}"), 2 + rng.below(6)),
            };
            Some((
                kind_index("131 append definitions"),
                vec![append_command(vec![definition])],
            ))
        }
        24 | 25 => {
            // Operation 35 (ADR-0024 decision 1): one inline atom of any kind. The values range
            // from the smallest to the largest of each schema, the equation up to its 16 KiB.
            let text = *rng.pick(&texts)?;
            if scalar_len(text) > 160 {
                return None;
            }
            let at = rng.below(scalar_len(text) + 1);
            let entry = |key: &str, value: String| {
                CanonicalValue::Map(vec![(
                    CanonicalValue::Text(key.into()),
                    CanonicalValue::Text(value),
                )])
            };
            let (kind, value) = match rng.below(4) {
                0 => {
                    let reference_len = if rng.percent(10) { 512 } else { 24 };
                    let reference = "r".repeat(1 + rng.below(reference_len));
                    let mut entries = vec![(
                        CanonicalValue::Text("ref".into()),
                        CanonicalValue::Text(reference),
                    )];
                    if rng.percent(60) {
                        entries.push((
                            CanonicalValue::Text("label".into()),
                            CanonicalValue::Text("l".repeat(rng.below(40))),
                        ));
                    }
                    (InlineKind::Mention, CanonicalValue::Map(entries))
                }
                1 => (
                    InlineKind::Date,
                    entry("value", "d".repeat(1 + rng.below(64))),
                ),
                2 => (
                    InlineKind::InlineEquation,
                    entry(
                        "tex",
                        "t".repeat(if rng.percent(8) {
                            16_384
                        } else {
                            rng.below(300)
                        }),
                    ),
                ),
                _ => (
                    InlineKind::FootnoteReference,
                    entry("identifier", "i".repeat(1 + rng.below(64))),
                ),
            };
            Some((
                kind_index("35 insert inline"),
                vec![Command::InsertInline {
                    text_id: text,
                    scalar_index: at,
                    kind,
                    value,
                }],
            ))
        }
        23 => {
            // 131 that carries a definition the registry already holds: provenance only.
            let known: Vec<CanonicalValue> = runtime
                .component_registry()
                .definitions()
                .filter(|definition| !definition.key().type_id.starts_with("core."))
                .filter_map(|definition| definition.manifest().ok())
                .collect();
            let definition = rng.pick(&known)?.clone();
            Some((
                kind_index("131 re-carry definitions"),
                vec![append_command(vec![definition])],
            ))
        }
        26 => {
            // Operation 81 (ADR-0024 decision 5): a reply to an existing thread, from one scalar
            // to a long body.
            let threads: Vec<CommentId> = runtime.comments.as_map().keys().copied().collect();
            let comment_id = *rng.pick(&threads)?;
            Some((
                kind_index("81 reply to comment"),
                vec![Command::AppendComment {
                    comment_id,
                    body: "r".repeat(1 + rng.below(200)),
                    author: MetadataValue::Text("bob".into()),
                }],
            ))
        }
        27 => {
            // Operation 82 (ADR-0024 decision 5): a status write on an existing thread.
            let threads: Vec<CommentId> = runtime.comments.as_map().keys().copied().collect();
            let comment_id = *rng.pick(&threads)?;
            Some((
                kind_index("82 set comment status"),
                vec![Command::SetCommentStatus {
                    comment_id,
                    status: if rng.below(2) == 0 {
                        CommentStatus::Resolved
                    } else {
                        CommentStatus::Open
                    },
                }],
            ))
        }
        _ => None,
    }
}

/// One generated step over the current state of `runtime`.
fn generate(fixture: &mut Fixture, runtime: &DocumentRuntime) -> Option<(usize, Step)> {
    if fixture.rng.percent(6) && runtime.component_kernel.generic_components().count() < 40 {
        let blocks = runtime.text_block_order().unwrap_or_default();
        let kind = if fixture.rng.percent(30) {
            TextBlockKind::Heading {
                level: 1 + fixture.rng.below(3) as u8,
            }
        } else {
            TextBlockKind::Paragraph
        };
        let at = fixture.rng.below(blocks.len() + 1);
        return Some((
            kind_index("129 and 128 of a text block in one change"),
            Step::Block(kind, at),
        ));
    }
    generate_commands(fixture, runtime).map(|(kind, commands)| (kind, Step::Commands(commands)))
}

#[test]
fn growth_bound_is_sound_over_seeded_changes() {
    // The running upper bound is never below the exact measure: after each installed change, on the
    // author and on three replicas that apply it through the patch path, the silent path, and a
    // silent batch, the exact measure (a full encode) does not exceed the bound that the change
    // produced. At least 2,000 seeded changes cover every operation kind, among them tombstone and
    // restore cascades, inserts that land in the middle of the placement log, an appended
    // definition with 64 owned texts, and registry appends. A violated bound is fixed by raising the
    // constants of `growth_bound`, never by weakening this test.
    let mut author_runtime = author(0x81);
    let (document_id, scope_id) = (author_runtime.document_id(), author_runtime.scope_id());
    let mut replicas = [
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([0x82; 16])),
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([0x83; 16])),
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([0x84; 16])),
    ];
    let mut fixture = Fixture {
        rng: Rng::new(0x5eed),
        custom: 0,
        container: None,
        wide: None,
    };
    // The document the sequence starts from: a root text, a dataset, a paragraph, a heading, and
    // the two appended definitions that the generator instantiates.
    let mut changes: Vec<Vec<u8>> = Vec::new();
    let mut commit = |runtime: &mut DocumentRuntime, commands: &[Command]| {
        changes.push(
            runtime
                .transact_deferred_hash(TransactionMetadata::default(), commands)
                .unwrap()
                .outbound_change,
        );
    };
    commit(&mut author_runtime, &[Command::CreateRootText]);
    let create = author_runtime.dataset_command(&fields());
    commit(&mut author_runtime, &[create]);
    let create =
        sugar::create_text_block_command(&author_runtime, TextBlockKind::Paragraph).unwrap();
    commit(&mut author_runtime, &[create]);
    let create =
        sugar::create_text_block_command(&author_runtime, TextBlockKind::Heading { level: 2 })
            .unwrap();
    commit(&mut author_runtime, &[create]);
    commit(
        &mut author_runtime,
        &[append_command(vec![
            owned_texts_definition("x.wide.base", 64),
            owned_texts_definition("x.container.base", 1),
        ])],
    );
    let pinned = |runtime: &DocumentRuntime, type_id: &str| {
        let definition = runtime
            .component_registry()
            .definitions()
            .find(|definition| definition.key().type_id == type_id)
            .unwrap();
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: definition.hash(),
        }
    };
    fixture.wide = Some(pinned(&author_runtime, "x.wide.base"));
    fixture.container = Some(pinned(&author_runtime, "x.container.base"));
    let mut applied = 0usize;
    let mut replica_changes = std::mem::take(&mut changes);

    let mut per_kind = [0usize; KINDS.len()];
    let mut refused = 0usize;
    let mut worst_bytes = 0f64;
    let mut worst_values = 0f64;
    let mut checks = 0usize;
    let mut cascades = 0usize;
    let mut sequence = 0u64;
    let total = 2_200usize;
    let mut steps = 0usize;
    while sequence < total as u64 {
        steps += 1;
        assert!(steps < 20 * total, "the generator makes progress");
        let Some((kind, step)) = generate(&mut fixture, &author_runtime) else {
            continue;
        };
        // A Tombstone of a container that holds children cascades over them, and so does the Restore
        // that follows it.
        let cascading = match &step {
            Step::Commands(commands) => commands.iter().any(|command| match command {
                Command::TombstoneComponent { component_id }
                | Command::RestoreComponent { component_id, .. } => {
                    author_runtime
                        .component_kernel
                        .placement_children(&PlacementTarget::ComponentSlot {
                            parent: *component_id,
                            slot: "children".into(),
                        })
                        .is_some_and(|children| !children.is_empty())
                        || author_runtime
                            .component_kernel
                            .placement_lifecycle(*component_id)
                            .is_some_and(|state| {
                                matches!(state, collab_types::ComponentLifecycleState::Tombstoned)
                            })
                }
                _ => false,
            }),
            Step::Block(..) => false,
        };
        // The author starts every change from the exact numbers, so the bound of one change is
        // measured alone. Rotate across multiple actors including a late-arriving `[0x00; 16]`
        // so sorted-dictionary actor re-indexing in `snapshot-text` and `component_placement` is
        // exercised across the seeded sequence.
        author_runtime.exact_budget_usage().unwrap();
        let before = author_runtime.budget_usage();
        let step_actor = if sequence == 700 || sequence == 1_400 {
            ActorId::from_bytes([0x00; 16])
        } else {
            let actor_byte = 1u8 + ((steps % 129) as u8);
            ActorId::from_bytes([actor_byte; 16])
        };
        let mut step_undo = crate::UndoStack::default();
        let result =
            author_runtime.with_actor_session(step_actor, &mut step_undo, |rt| match &step {
                Step::Commands(commands) => {
                    rt.transact_deferred_hash(TransactionMetadata::default(), commands)
                }
                Step::Block(kind, at) => rt.transact_block_deferred(*kind, *at),
            });
        let Ok(result) = result else {
            refused += 1;
            continue;
        };
        cascades += usize::from(cascading);
        sequence += 1;
        per_kind[kind] += 1;
        replica_changes.push(result.outbound_change);
        let upper = author_runtime.budget_usage();
        let exact = author_runtime.exact_budget_usage().unwrap();
        checks += 1;
        let grew_bytes = upper.bytes_upper.saturating_sub(before.bytes_upper);
        let grew_values = upper.values_upper.saturating_sub(before.values_upper);
        assert!(
            exact.bytes_upper <= upper.bytes_upper,
            "{}: exact bytes {} above the bound {} (grew {grew_bytes})",
            KINDS[kind],
            exact.bytes_upper,
            upper.bytes_upper
        );
        assert!(
            exact.values_upper <= upper.values_upper,
            "{}: exact values {} above the bound {} (grew {grew_values})",
            KINDS[kind],
            exact.values_upper,
            upper.values_upper
        );
        let real_bytes = exact.bytes_upper.saturating_sub(before.bytes_upper) as f64;
        let real_values = exact.values_upper.saturating_sub(before.values_upper) as f64;
        worst_bytes = worst_bytes.max(real_bytes / grew_bytes.max(1) as f64);
        worst_values = worst_values.max(real_values / grew_values.max(1) as f64);
        // The replicas apply the changes in order, each through its own path, and are measured
        // every eighth change (the bound accumulates between measures).
        while applied < replica_changes.len() {
            let change = &replica_changes[applied];
            replicas[0].apply_change_deferred_hash(change).unwrap();
            replicas[1]
                .apply_change_silent_deferred_hash(change)
                .unwrap();
            {
                let mut batch = replicas[2].begin_silent_record_batch();
                batch
                    .apply(std::sync::Arc::new(ChangeRecord::decode(change).unwrap()))
                    .unwrap();
                batch.commit();
            }
            applied += 1;
        }
        if sequence.is_multiple_of(16) {
            for (index, replica) in replicas.iter_mut().enumerate() {
                let upper = replica.budget_usage();
                let exact = replica.exact_budget_usage().unwrap();
                assert!(
                    exact.bytes_upper <= upper.bytes_upper
                        && exact.values_upper <= upper.values_upper,
                    "replica {index} after change {sequence}: exact {exact:?} above bound {upper:?}"
                );
                checks += 1;
            }
            assert_eq!(
                replicas[0].state_hash().unwrap(),
                author_runtime.state_hash().unwrap(),
                "the replicas converge with the author"
            );
        }
    }
    for (kind, count) in per_kind.iter().enumerate() {
        assert!(
            *count > 0,
            "the sequence produced no change of kind {}",
            KINDS[kind]
        );
    }
    assert!(checks >= 2_000);
    assert!(
        cascades >= 20,
        "the sequence cascaded {cascades} times, too few to bound a cascade"
    );
    let final_usage = author_runtime.exact_budget_usage().unwrap();
    eprintln!(
        "final state: {} bytes, {} values, {} components, {} definitions, {} texts",
        final_usage.bytes_upper,
        final_usage.values_upper,
        final_usage.live_components + final_usage.tombstoned_components,
        final_usage.definitions,
        author_runtime.texts.len()
    );
    eprintln!(
        "growth bound: {sequence} changes, {refused} refused, {checks} exact measures, worst \
         real/bound ratio bytes {worst_bytes:.3} values {worst_values:.3}; per kind {:?}",
        KINDS.iter().zip(per_kind).collect::<Vec<_>>()
    );
}

/// Runs `run` on `runtime` starting from the exact numbers, and asserts that the exact measure after
/// it does not exceed the bound that it produced. Returns the change that it authored.
fn assert_bound_of(
    runtime: &mut DocumentRuntime,
    label: &str,
    run: impl FnOnce(&mut DocumentRuntime) -> DeferredCommitResult,
) -> Vec<u8> {
    runtime.exact_budget_usage().unwrap();
    let result = run(runtime);
    let upper = runtime.budget_usage();
    let exact = runtime.exact_budget_usage().unwrap();
    assert!(
        exact.bytes_upper <= upper.bytes_upper && exact.values_upper <= upper.values_upper,
        "{label}: exact {exact:?} above the bound {upper:?}"
    );
    result.outbound_change
}

#[test]
fn growth_bound_covers_a_wide_cascade_and_the_shift_of_a_wide_slot() {
    // The seeded sequence builds small cascades. A container with forty attached children, tombstoned
    // and restored, changes the lifecycle state of forty components in a change of a few dozen bytes,
    // so the bytes of the change cannot cover it: the bound has to come from the components that the
    // reducer reported touched. A move to the front of the slot shifts every sibling.
    let mut runtime = author(0x85);
    let mut replica = DocumentRuntime::new(
        runtime.document_id(),
        runtime.scope_id(),
        ActorId::from_bytes([0x86; 16]),
    );
    let mut changes = Vec::new();
    changes.push(assert_bound_of(
        &mut runtime,
        "append the container",
        |runtime| {
            runtime
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[append_command(vec![owned_texts_definition(
                        "x.container.base",
                        1,
                    )])],
                )
                .unwrap()
        },
    ));
    let container_definition = runtime
        .component_registry()
        .definitions()
        .find(|definition| definition.key().type_id == "x.container.base")
        .map(|definition| PinnedDefinitionKey {
            type_id: "x.container.base".into(),
            schema_version: 1,
            definition_hash: definition.hash(),
        })
        .unwrap();
    let mut container = None;
    changes.push(assert_bound_of(
        &mut runtime,
        "create the container",
        |runtime| {
            let created = runtime
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::CreateComponent {
                        definition: container_definition.clone(),
                        initial_fields: BTreeMap::new(),
                        references: BTreeMap::new(),
                    }],
                )
                .unwrap();
            container = Some(created_components(&created.created)[0]);
            created
        },
    ));
    let container = container.unwrap();
    changes.push(assert_bound_of(
        &mut runtime,
        "attach the container",
        |runtime| {
            runtime
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::AttachComponent {
                        component_id: container,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    }],
                )
                .unwrap()
        },
    ));
    let slot = PlacementTarget::ComponentSlot {
        parent: container,
        slot: "children".into(),
    };
    let mut children = Vec::new();
    for index in 0..40 {
        changes.push(assert_bound_of(
            &mut runtime,
            "create and attach a child",
            |runtime| {
                let handle = runtime
                    .begin_transaction(TransactionMetadata::default())
                    .unwrap();
                let create =
                    sugar::create_text_block_command(runtime, TextBlockKind::Paragraph).unwrap();
                let created = runtime.execute(handle, create).unwrap();
                let child = created_components(&created.created)[0];
                runtime
                    .execute(
                        handle,
                        Command::AttachComponent {
                            component_id: child,
                            target: slot.clone(),
                            before: if index == 0 {
                                BlockRef::Start
                            } else {
                                BlockRef::Component(children[index - 1])
                            },
                            after: BlockRef::End,
                        },
                    )
                    .unwrap();
                children.push(child);
                runtime.commit_deferred_hash(handle).unwrap()
            },
        ));
    }
    changes.push(assert_bound_of(
        &mut runtime,
        "tombstone the container (cascade of 40)",
        |runtime| {
            runtime
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::TombstoneComponent {
                        component_id: container,
                    }],
                )
                .unwrap()
        },
    ));
    changes.push(assert_bound_of(
        &mut runtime,
        "restore the container (cascade of 40)",
        |runtime| {
            runtime
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::RestoreComponent {
                        component_id: container,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    }],
                )
                .unwrap()
        },
    ));
    changes.push(assert_bound_of(
        &mut runtime,
        "move the last child to the front",
        |runtime| {
            runtime
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::MoveComponent {
                        component_id: children[39],
                        target: slot.clone(),
                        before: BlockRef::Start,
                        after: BlockRef::Component(children[0]),
                    }],
                )
                .unwrap()
        },
    ));
    // A replica takes the same history through the patch path and holds the same bound.
    for change in &changes {
        replica.apply_change_deferred_hash(change).unwrap();
    }
    let upper = replica.budget_usage();
    let exact = replica.exact_budget_usage().unwrap();
    assert!(
        exact.bytes_upper <= upper.bytes_upper && exact.values_upper <= upper.values_upper,
        "replica: exact {exact:?} above the bound {upper:?}"
    );
    assert_eq!(
        replica.state_hash().unwrap(),
        runtime.state_hash().unwrap(),
        "the replica converges"
    );
}

// ---- the budget of a batch (the relay's check) ----------------------------------------------------

#[test]
fn a_batch_checks_its_staged_state_and_drops_to_the_state_before() {
    // The relay refuses a submit whose staged state is past a budget (rule B-3): the batch answers
    // for the state that it staged, the runtime is untouched until the batch commits, and a dropped
    // batch leaves everything as it was.
    let mut remote = author(0x91);
    let changes: Vec<Vec<u8>> = (0..4)
        .map(|_| commit_dataset(&mut remote).unwrap().outbound_change)
        .collect();
    let _lowered = budget_override(Budgets {
        live_components: 3,
        ..Budgets::HARD
    });
    let mut room = author(0x92);
    let before = observed(&room);
    {
        let mut batch = room.begin_silent_record_batch();
        for change in &changes[..3] {
            batch
                .apply(std::sync::Arc::new(ChangeRecord::decode(change).unwrap()))
                .unwrap();
        }
        batch
            .check_budget(BudgetLimit::Hard)
            .expect("three live components are at the budget");
        batch
            .apply(std::sync::Arc::new(
                ChangeRecord::decode(&changes[3]).unwrap(),
            ))
            .unwrap();
        assert_eq!(
            batch.check_budget(BudgetLimit::Hard).unwrap_err(),
            limit(LimitKind::LiveComponents, 4, 3)
        );
    }
    assert_eq!(
        observed(&room),
        before,
        "a dropped batch leaves the room as it was"
    );
    let mut batch = room.begin_silent_record_batch();
    for change in &changes[..3] {
        batch
            .apply(std::sync::Arc::new(ChangeRecord::decode(change).unwrap()))
            .unwrap();
    }
    batch.check_budget(BudgetLimit::Hard).unwrap();
    batch.commit();
    assert_eq!(room.budget_usage().live_components, 3);
    assert_eq!(
        room.check_budget(BudgetLimit::Hard),
        Ok(()),
        "an installed state at the budget is within it"
    );
}

// ---- the local reserve on the path that waits for pending dependencies (RM4.6 review fix X2) ------
//
// A local command takes the replicated path while remote changes wait for their dependencies (it
// may satisfy one), and rule B-1 keeps that path free of budgets. The local reserve of rule B-2 is
// therefore judged first, on the staged state of the command exactly as the plain path judges it:
// the counts after the command, and the values and bytes by the exact measure when the bound
// crosses. The review found a separate pre-check there that left out the placement term and read the
// installed counts, so a Restore cascade and a create at the reserve were admitted past it.

/// A remote change that waits for a dependency that no replica holds: it stays pending.
fn pending_remote_change(seed: u8) -> Vec<u8> {
    remote_change(
        ActorId::from_bytes([seed; 16]),
        1,
        vec![ChangeId::from_bytes([0x55; 32])],
        vec![Operation::MergeBarrier],
    )
    .canonical_bytes()
    .unwrap()
}

/// Makes `runtime` hold one pending remote change, so a local command takes the pending path.
fn hold_a_pending_change(runtime: &mut DocumentRuntime) {
    runtime
        .apply_change_deferred_hash(&pending_remote_change(0xE1))
        .unwrap();
    assert_eq!(runtime.graph().pending().len(), 1, "the change waits");
}

/// Everything that a refused local command must leave as it was.
struct Everything {
    state_hash: collab_types::KernelStateHash,
    snapshot: Vec<u8>,
    graph: collab_history::ChangeGraph,
    pending: Vec<ChangeId>,
    placement_log: String,
    usage: BudgetUsage,
    next_sequence: u64,
    revision: u64,
    open_transactions: usize,
}

fn everything(runtime: &DocumentRuntime) -> Everything {
    Everything {
        state_hash: runtime.state_hash().unwrap(),
        snapshot: runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
        graph: runtime.graph.clone(),
        pending: runtime.graph().pending().keys().copied().collect(),
        placement_log: format!("{:?}", runtime.component_kernel.explicit_placement_log()),
        usage: runtime.budget_usage(),
        next_sequence: runtime.next_sequence,
        revision: runtime.revision,
        open_transactions: runtime.open_transactions.len(),
    }
}

fn assert_nothing_moved(label: &str, before: &Everything, after: &Everything) {
    assert_eq!(before.state_hash, after.state_hash, "{label}: state hash");
    assert!(before.snapshot == after.snapshot, "{label}: snapshot");
    assert!(
        before.graph.debug_state_equal(&after.graph),
        "{label}: graph {:?}",
        before.graph.state_difference(&after.graph)
    );
    assert_eq!(before.pending, after.pending, "{label}: pending set");
    assert_eq!(
        before.placement_log, after.placement_log,
        "{label}: placement log"
    );
    assert_eq!(before.usage, after.usage, "{label}: budget usage");
    assert_eq!(
        before.next_sequence, after.next_sequence,
        "{label}: next sequence (nothing was authored)"
    );
    assert_eq!(before.revision, after.revision, "{label}: revision");
    assert_eq!(
        before.open_transactions, after.open_transactions,
        "{label}: open transactions"
    );
}

/// A runtime that holds a container with `children` attached paragraphs, tombstoned: a Restore of
/// the container re-attaches every child through the cascade.
fn tombstoned_container_world(actor: u8, children: usize) -> (DocumentRuntime, ComponentId) {
    let mut runtime = author(actor);
    runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[append_command(vec![owned_texts_definition(
                "x.container.base",
                1,
            )])],
        )
        .unwrap();
    let definition = runtime
        .component_registry()
        .definitions()
        .find(|definition| definition.key().type_id == "x.container.base")
        .map(|definition| PinnedDefinitionKey {
            type_id: "x.container.base".into(),
            schema_version: 1,
            definition_hash: definition.hash(),
        })
        .unwrap();
    let created = runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let container = created_components(&created.created)[0];
    runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::AttachComponent {
                component_id: container,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .unwrap();
    let slot = PlacementTarget::ComponentSlot {
        parent: container,
        slot: "children".into(),
    };
    let mut attached: Vec<ComponentId> = Vec::new();
    for index in 0..children {
        let handle = runtime
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let create = sugar::create_text_block_command(&runtime, TextBlockKind::Paragraph).unwrap();
        let created = runtime.execute(handle, create).unwrap();
        let child = created_components(&created.created)[0];
        runtime
            .execute(
                handle,
                Command::AttachComponent {
                    component_id: child,
                    target: slot.clone(),
                    before: attached
                        .last()
                        .map_or(BlockRef::Start, |last| BlockRef::Component(*last)),
                    after: BlockRef::End,
                },
            )
            .unwrap();
        attached.push(child);
        runtime.commit_deferred_hash(handle).unwrap();
        assert_eq!(attached.len(), index + 1);
    }
    runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::TombstoneComponent {
                component_id: container,
            }],
        )
        .unwrap();
    (runtime, container)
}

fn restore_command(container: ComponentId) -> Command {
    Command::RestoreComponent {
        component_id: container,
        target: PlacementTarget::ScopeRoot,
        before: BlockRef::Start,
        after: BlockRef::End,
    }
}

#[test]
fn a_restore_cascade_past_the_values_reserve_is_refused_whether_or_not_a_change_is_pending() {
    // 60 tombstoned children: the Restore re-attaches all of them, so the exact state grows by far
    // more than the change that carries it. The reserve is set one value below the exact state
    // after the command: the command is refused with the exact count, on the plain path and on the
    // path that waits for a pending change, and a refusal changes nothing.
    let (world, container) = tombstoned_container_world(0x96, 60);
    let restore = restore_command(container);
    // The plain path, which holds no stage after its commit: what a correct pending path leaves.
    let mut reference = world.clone();
    reference
        .transact_deferred_hash(
            TransactionMetadata::default(),
            std::slice::from_ref(&restore),
        )
        .unwrap();
    let reference_hash = reference.state_hash().unwrap();
    let reference_log = format!("{:?}", reference.component_kernel.explicit_placement_log());
    for pending in [false, true] {
        let label = if pending { "pending" } else { "plain" };
        let mut base = world.clone();
        if pending {
            hold_a_pending_change(&mut base);
        }
        let before_exact = base.exact_budget_usage().unwrap();
        // The unbudgeted outcome: what the command leaves, and the exact measure of it.
        let mut unrestricted = base.clone();
        unrestricted
            .transact_deferred_hash(
                TransactionMetadata::default(),
                std::slice::from_ref(&restore),
            )
            .unwrap();
        let after_exact = unrestricted.exact_budget_usage().unwrap();
        let reserve = after_exact.values_upper as usize - 1;
        assert!(
            before_exact.values_upper as usize <= reserve,
            "{label}: the state before the command is within the reserve"
        );

        let mut tight = base
            .clone()
            .with_budgets(values_budget_for_reserve(reserve));
        let untouched = everything(&tight);
        assert_eq!(
            tight
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    std::slice::from_ref(&restore)
                )
                .expect_err(&format!("{label}: the restore past the reserve is refused")),
            limit(
                LimitKind::SnapshotValues,
                after_exact.values_upper as usize,
                reserve
            ),
            "{label}: one value over the reserve is refused with the exact count"
        );
        assert_nothing_moved(label, &untouched, &everything(&tight));

        // The same command through a stepped transaction is judged at its commit.
        let handle = tight
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        tight.execute(handle, restore.clone()).unwrap();
        let stepped = everything(&tight);
        assert_eq!(
            tight.commit_deferred_hash(handle).expect_err(&format!(
                "{label}: the stepped commit past the reserve is refused"
            )),
            limit(
                LimitKind::SnapshotValues,
                after_exact.values_upper as usize,
                reserve
            ),
            "{label}: the stepped transaction is refused at its commit"
        );
        assert_nothing_moved(&format!("{label} commit"), &stepped, &everything(&tight));
        tight.abort(handle).unwrap();
        assert_nothing_moved(&format!("{label} abort"), &untouched, &everything(&tight));

        // At exactly the reserve the command is admitted, and it leaves what the unbudgeted one
        // left: the check discards its stage whole.
        let mut at = base
            .clone()
            .with_budgets(values_budget_for_reserve(after_exact.values_upper as usize));
        at.transact_deferred_hash(
            TransactionMetadata::default(),
            std::slice::from_ref(&restore),
        )
        .expect("the state after the command is at the reserve");
        assert_eq!(
            at.state_hash().unwrap(),
            reference_hash,
            "{label}: the admitted command leaves the state of the plain path"
        );
        assert_eq!(
            unrestricted.state_hash().unwrap(),
            reference_hash,
            "{label}: and so does the unbudgeted one"
        );
        assert_eq!(
            format!("{:?}", at.component_kernel.explicit_placement_log()),
            reference_log,
            "{label}: the placement log is the plain path's, with no entry from the discarded stage"
        );
        if pending {
            assert_eq!(
                at.graph().pending().len(),
                1,
                "the pending change still waits"
            );
        }
    }
}

#[test]
fn a_create_at_the_live_reserve_is_refused_with_a_change_pending() {
    // Live budget 10, reserve 10: nine datasets exist, the tenth is admitted, and the eleventh is
    // refused with LiveComponents although the installed count is still at the reserve, not past it.
    let _lowered = budget_override(Budgets {
        live_components: 10,
        ..Budgets::HARD
    });
    let mut runtime = author(0x97);
    for _ in 0..9 {
        commit_dataset(&mut runtime).unwrap();
    }
    hold_a_pending_change(&mut runtime);
    // A twin without the pending change decides the same way (the plain path).
    let mut twin = author(0x97);
    for _ in 0..9 {
        commit_dataset(&mut twin).unwrap();
    }
    commit_dataset(&mut runtime).expect("the tenth component is at the reserve");
    commit_dataset(&mut twin).expect("the tenth component is at the reserve");
    assert_eq!(runtime.budget_usage().live_components, 10);
    assert_eq!(
        runtime.state_hash().unwrap(),
        twin.state_hash().unwrap(),
        "the admitted create left the same state as on the plain path"
    );
    assert_eq!(
        format!("{:?}", runtime.component_kernel.explicit_placement_log()),
        format!("{:?}", twin.component_kernel.explicit_placement_log())
    );
    assert_eq!(runtime.graph().pending().len(), 1);

    let before = everything(&runtime);
    assert_eq!(
        commit_dataset(&mut runtime).unwrap_err(),
        limit(LimitKind::LiveComponents, 11, 10),
        "the eleventh is refused"
    );
    assert_nothing_moved("create past the reserve", &before, &everything(&runtime));
    assert_eq!(
        commit_dataset(&mut twin).unwrap_err(),
        limit(LimitKind::LiveComponents, 11, 10),
        "the plain path refuses it identically"
    );

    // A stepped transaction: the step is judged on the counts, the commit on the whole staged state.
    let create = runtime.dataset_command(&fields());
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    assert_eq!(
        runtime.execute(handle, create).unwrap_err(),
        limit(LimitKind::LiveComponents, 11, 10)
    );
    runtime.abort(handle).unwrap();
    assert_nothing_moved("create step", &before, &everything(&runtime));
}

#[test]
fn an_undo_past_the_values_reserve_is_refused_with_a_change_pending() {
    // A root text with typed text, and its insertion selectively undone by a second actor: under
    // ADR-0025 columnar deletions add zero CBOR values, while the new actor adds `[actor, 1]` to
    // `actor_max` (+3 CBOR values). The reserve is set one value below the exact state after it.
    let mut world = author(0x98);
    world
        .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let root = world
        .component_state()
        .unwrap()
        .root_owned_resources()
        .iter()
        .map(|resource| match resource {
            ResourceIdentity::Text(text) => *text,
        })
        .next()
        .unwrap();
    let typed = world
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: root,
                scalar_index: 0,
                text: "hello".into(),
            }],
        )
        .unwrap();
    world.set_actor(ActorId::from_bytes([0x9a; 16]));
    for pending in [false, true] {
        let label = if pending { "pending" } else { "plain" };
        let mut base = world.clone();
        if pending {
            hold_a_pending_change(&mut base);
        }
        let before_exact = base.exact_budget_usage().unwrap();
        let mut unrestricted = base.clone();
        unrestricted
            .undo_change_deferred_hash(typed.change_id, TransactionMetadata::default())
            .unwrap();
        let after_exact = unrestricted.exact_budget_usage().unwrap();
        let reserve = after_exact.values_upper as usize - 1;
        assert!(before_exact.values_upper as usize <= reserve, "{label}");
        let mut tight = base
            .clone()
            .with_budgets(values_budget_for_reserve(reserve));
        let untouched = everything(&tight);
        assert_eq!(
            tight
                .undo_change_deferred_hash(typed.change_id, TransactionMetadata::default())
                .unwrap_err(),
            limit(
                LimitKind::SnapshotValues,
                after_exact.values_upper as usize,
                reserve
            ),
            "{label}: the undo is refused with the exact count"
        );
        assert_nothing_moved(label, &untouched, &everything(&tight));

        let mut at = base
            .clone()
            .with_budgets(values_budget_for_reserve(after_exact.values_upper as usize));
        at.undo_change_deferred_hash(typed.change_id, TransactionMetadata::default())
            .expect("the state after the undo is at the reserve");
        assert_eq!(
            at.state_hash().unwrap(),
            unrestricted.state_hash().unwrap(),
            "{label}: the admitted undo leaves the same state"
        );
    }
}

#[test]
fn a_keystroke_is_judged_on_the_exact_staged_state_with_a_change_pending() {
    // The single-command path (a text command) takes the same judgement as on the plain path:
    // refused one value over the reserve with the exact count of the state after it, admitted at
    // the reserve, and a refusal changes nothing.
    let mut world = author(0x99);
    let root = world
        .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let text = match root.created.as_slice() {
        [CreatedIdentity::RootText(text)] => *text,
        other => panic!("a root text, got {other:?}"),
    };
    let keystroke = Command::InsertText {
        text_id: text,
        scalar_index: 0,
        text: "k".into(),
    };
    for pending in [false, true] {
        let label = if pending { "pending" } else { "plain" };
        let mut base = world.clone();
        if pending {
            hold_a_pending_change(&mut base);
        }
        let before_exact = base.exact_budget_usage().unwrap();
        let mut unrestricted = base.clone();
        unrestricted
            .transact_deferred_hash(
                TransactionMetadata::default(),
                std::slice::from_ref(&keystroke),
            )
            .unwrap();
        let after_exact = unrestricted.exact_budget_usage().unwrap();
        let reserve = after_exact.values_upper as usize - 1;
        assert!(before_exact.values_upper as usize <= reserve, "{label}");
        let mut tight = base
            .clone()
            .with_budgets(values_budget_for_reserve(reserve));
        let untouched = everything(&tight);
        assert_eq!(
            tight
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    std::slice::from_ref(&keystroke)
                )
                .expect_err(&format!("{label}: one value over the reserve is refused")),
            limit(
                LimitKind::SnapshotValues,
                after_exact.values_upper as usize,
                reserve
            ),
            "{label}: refused with the exact count of the state after the keystroke"
        );
        assert_nothing_moved(label, &untouched, &everything(&tight));

        let mut at = base
            .clone()
            .with_budgets(values_budget_for_reserve(after_exact.values_upper as usize));
        at.transact_deferred_hash(
            TransactionMetadata::default(),
            std::slice::from_ref(&keystroke),
        )
        .unwrap_or_else(|error| {
            panic!("{label}: at the reserve the keystroke is admitted: {error:?}")
        });
        assert_eq!(
            at.state_hash().unwrap(),
            unrestricted.state_hash().unwrap(),
            "{label}: the admitted keystroke leaves the same state"
        );
    }
}

// ---- the provenance growth of a re-carried definition (RM4.6 review fix X6 c) ---------------------
//
// An operation 131 that carries a definition the registry already holds adds one introducer to its
// provenance (rule R-p) and nothing else to the registry: the exact state grows by the new member
// and by the change, and the budget must see that growth both ways it is judged: the running bound
// of an applied remote change must cover it, and the exact staged measure of a local re-carry must
// be the measure of the installed state. This restores the property of the pre-P4 test
// `local_reserve_measures_the_provenance_placeholder_on_existing_entries`, which measured a
// placeholder identity on the removed registry-only reserve.

#[test]
fn a_re_carried_definition_grows_the_exact_state_and_the_budget_sees_it() {
    let definition = custom_dataset_definition("example.recarried");
    let hash = definition_hash(&definition);
    let (first_actor, second_actor) = (
        ActorId::from_bytes([0xA1; 16]),
        ActorId::from_bytes([0xA2; 16]),
    );
    let carried = |actor: ActorId| {
        remote_change(
            actor,
            1,
            Vec::new(),
            vec![registry_append_operation(vec![definition.clone()])],
        )
        .canonical_bytes()
        .unwrap()
    };

    // Remote path: the second carrier adds a member to the provenance and grows the exact state,
    // and the running bound after the apply is not below the exact measure.
    let mut replica = author(0xA3);
    replica
        .apply_change_deferred_hash(&carried(first_actor))
        .unwrap();
    let before = replica.exact_budget_usage().unwrap();
    assert_eq!(
        replica.component_registry().introduced_by(&hash).unwrap(),
        &BTreeSet::from([OperationId::new(first_actor, 1, 0).unwrap()])
    );
    replica
        .apply_change_deferred_hash(&carried(second_actor))
        .unwrap();
    assert_eq!(
        replica.component_registry().introduced_by(&hash).unwrap(),
        &BTreeSet::from([
            OperationId::new(first_actor, 1, 0).unwrap(),
            OperationId::new(second_actor, 1, 0).unwrap(),
        ]),
        "the re-carried definition gained the second introducer"
    );
    let bound = replica.budget_usage();
    let after = replica.exact_budget_usage().unwrap();
    assert!(
        after.values_upper > before.values_upper && after.bytes_upper > before.bytes_upper,
        "the re-carried definition grows the exact state: {before:?} then {after:?}"
    );
    assert!(
        after.values_upper <= bound.values_upper && after.bytes_upper <= bound.bytes_upper,
        "the running bound {bound:?} covers the exact measure {after:?}"
    );
    assert_eq!(
        definition_count_of(&replica),
        definition_count_of(&author(0xA4)) + 1,
        "the registry holds the definition once"
    );

    // Local path: another actor that holds the first carrier re-carries the definition. The exact
    // measure of the state after the command is what the staged judgement uses, so the reserve one
    // value below it refuses and the reserve at it admits.
    let mut base = author(0xA5);
    base.apply_change_deferred_hash(&carried(first_actor))
        .unwrap();
    let before = base.exact_budget_usage().unwrap();
    let recarry = append_command(vec![definition]);
    let mut unrestricted = base.clone();
    unrestricted
        .transact_deferred_hash(
            TransactionMetadata::default(),
            std::slice::from_ref(&recarry),
        )
        .unwrap();
    let after = unrestricted.exact_budget_usage().unwrap();
    assert!(
        after.values_upper > before.values_upper && after.bytes_upper > before.bytes_upper,
        "a local re-carry grows the exact state"
    );
    let reserve = after.values_upper as usize - 1;
    let mut tight = base
        .clone()
        .with_budgets(values_budget_for_reserve(reserve));
    let untouched = observed(&tight);
    assert_eq!(
        tight
            .transact_deferred_hash(
                TransactionMetadata::default(),
                std::slice::from_ref(&recarry)
            )
            .unwrap_err(),
        limit(
            LimitKind::SnapshotValues,
            after.values_upper as usize,
            reserve
        ),
        "one value over the reserve is refused with the exact count, provenance included"
    );
    assert_eq!(observed(&tight), untouched, "a refusal changes nothing");
    let mut at = base
        .clone()
        .with_budgets(values_budget_for_reserve(after.values_upper as usize));
    at.transact_deferred_hash(
        TransactionMetadata::default(),
        std::slice::from_ref(&recarry),
    )
    .expect("the state after the re-carry is at the reserve");
    assert_eq!(at.exact_budget_usage().unwrap(), after);
}

fn definition_count_of(runtime: &DocumentRuntime) -> usize {
    runtime.component_registry().definitions().count()
}

#[test]
fn budget_report_and_checked_budget_report_classify_80_and_90_percent_without_false_positives() {
    use crate::{BudgetMetric, BudgetReport, BudgetWarningLevel};
    use collab_snapshot::kernel::Budgets;

    // 1. Fresh runtime: `budget_report()` is O(1) (`exact == false` on size metrics),
    // while `checked_budget_report()` measures once and reports `exact == true` and no warnings.
    let mut rt = author(0xa1);
    let raw: BudgetReport = rt.budget_report();
    assert_eq!(raw.metrics.len(), 5);
    assert!(raw.metrics[0].exact && raw.metrics[1].exact && raw.metrics[2].exact);
    assert!(!raw.metrics[3].exact && !raw.metrics[4].exact);

    let checked = rt.checked_budget_report().unwrap();
    assert!(checked.metrics.iter().all(|m| m.exact));
    assert!(checked.warnings.is_empty());

    // 2. Small edit far below 80%: `checked_budget_report()` stays O(1) without re-encoding (`exact == false`).
    let root = rt
        .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let root_text = match root.created.as_slice() {
        [CreatedIdentity::RootText(id)] => *id,
        other => panic!("expected root text, got {other:?}"),
    };
    let below_80 = rt.checked_budget_report().unwrap();
    assert!(!below_80.metrics[3].exact && !below_80.metrics[4].exact);
    assert!(below_80.warnings.is_empty());

    // 3. Exact integer 80% / 90% / >100% boundaries on count budgets (`limit = 10`).
    let mut comp_rt = author(0xa2);
    for _ in 0..7 {
        commit_dataset(&mut comp_rt).unwrap();
    }
    let check_live = |r: &DocumentRuntime, live_limit: usize| -> BudgetMetric {
        let tuned = r.clone().with_budgets(Budgets {
            live_components: live_limit,
            ..Budgets::current()
        });
        tuned.budget_report().metrics[0]
    };
    let m7 = check_live(&comp_rt, 10);
    assert_eq!(m7.kind, LimitKind::LiveComponents);
    assert_eq!(
        (m7.used, m7.limit, m7.basis_points, m7.warning),
        (7, 10, 7000, None)
    );

    commit_dataset(&mut comp_rt).unwrap();
    let m8 = check_live(&comp_rt, 10);
    assert_eq!(
        (m8.used, m8.basis_points, m8.warning),
        (8, 8000, Some(BudgetWarningLevel::Approaching80))
    );

    commit_dataset(&mut comp_rt).unwrap();
    let m9 = check_live(&comp_rt, 10);
    assert_eq!(
        (m9.used, m9.basis_points, m9.warning),
        (9, 9000, Some(BudgetWarningLevel::Critical90))
    );

    let m_over = check_live(&comp_rt, 8);
    assert_eq!(
        (
            m_over.used,
            m_over.limit,
            m_over.basis_points,
            m_over.warning
        ),
        (9, 8, 10_000, Some(BudgetWarningLevel::Critical90))
    );

    // 4. False-positive elimination on loose `SnapshotBytes` upper bound:
    // Measure exact bytes first, then make a small edit so `bytes_upper > exact_bytes`.
    let exact_base = rt.exact_budget_usage().unwrap();
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[Command::InsertText {
            text_id: root_text,
            scalar_index: 0,
            text: "a".into(),
        }],
    )
    .unwrap();
    let loose_upper = rt.budget_usage().bytes_upper;
    let true_after = rt.clone().exact_budget_usage().unwrap().bytes_upper;
    assert!(loose_upper > true_after && true_after >= exact_base.bytes_upper);

    // Pick `bytes_limit` so `true_after < 80%` of `bytes_limit`, while `loose_upper >= 80%`!
    // Specifically `bytes_limit = true_after * 100 / 70` (~70% true usage), provided `loose_upper * 100 >= bytes_limit * 80`.
    let bytes_limit = (true_after as usize * 100) / 70;
    assert!((true_after as u128) * 100 < (bytes_limit as u128) * 80);
    assert!((loose_upper as u128) * 100 >= (bytes_limit as u128) * 80);

    let mut false_pos_rt = rt.clone().with_budgets(Budgets {
        bytes: bytes_limit,
        ..Budgets::current()
    });
    assert!(
        false_pos_rt.budget_report().metrics[4].warning.is_some(),
        "un-tightened upper bound triggers raw warning"
    );
    let tightened = false_pos_rt.checked_budget_report().unwrap();
    assert!(tightened.metrics[4].exact);
    assert_eq!(tightened.metrics[4].used, true_after);
    assert_eq!(
        tightened.metrics[4].warning, None,
        "checked_budget_report eliminates false-positive warning"
    );

    // And when `bytes_limit` places `true_after` at ~85% (`Approaching80`) and ~95% (`Critical90`),
    // `checked_budget_report` surfaces the exact warning!
    let limit_85 = (true_after as usize * 100) / 85;
    let mut warn_85_rt = rt.clone().with_budgets(Budgets {
        bytes: limit_85,
        ..Budgets::current()
    });
    let rep_85 = warn_85_rt.checked_budget_report().unwrap();
    assert_eq!(
        rep_85.metrics[4].warning,
        Some(BudgetWarningLevel::Approaching80)
    );
    assert_eq!(rep_85.warnings, vec![rep_85.metrics[4]]);

    let limit_95 = (true_after as usize * 100) / 95;
    let mut warn_95_rt = rt.clone().with_budgets(Budgets {
        bytes: limit_95,
        ..Budgets::current()
    });
    let rep_95 = warn_95_rt.checked_budget_report().unwrap();
    assert_eq!(
        rep_95.metrics[4].warning,
        Some(BudgetWarningLevel::Critical90)
    );
    assert_eq!(rep_95.warnings, vec![rep_95.metrics[4]]);
}

#[test]
fn two_thousand_single_keystroke_changes_encode_compact_snapshot_in_constant_cbor_values() {
    use std::time::Instant;

    let doc = DocumentId::from_bytes([0x10; 16]);
    let scope = ScopeId::from_bytes([0x20; 16]);
    let actor = ActorId::from_bytes([0x0a; 16]);
    let mut rt = DocumentRuntime::new(doc, scope, actor);

    let create = rt
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let CreatedIdentity::RootText(text_id) = create.created[0] else {
        panic!("expected CreatedIdentity::RootText");
    };

    let mut measure_after_one = None;
    for idx in 0..2_000usize {
        let ch = char::from(b'a' + (idx % 26) as u8);
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: idx,
                text: ch.to_string(),
            }],
        )
        .unwrap();
        if idx == 0 {
            measure_after_one = Some(rt.current_snapshot().budget_measure().unwrap());
        }
    }

    let t_enc = Instant::now();
    let snap = rt.current_snapshot();
    let blob = snap.snapshot_blob_bytes().unwrap();
    let enc_ms = t_enc.elapsed().as_secs_f64() * 1000.0;

    let measure = snap.budget_measure().unwrap();
    let wrapper_values = collab_codec::cbor_value_count(&blob).unwrap();
    let state_values =
        collab_codec::cbor_value_count(&snap.canonical_state_bytes().unwrap()).unwrap();

    let t_dec = Instant::now();
    let validated = Snapshot::decode_canonical(&blob).unwrap();
    let restored =
        DocumentRuntime::from_snapshot(validated, ActorId::from_bytes([0x99; 16])).unwrap();
    let dec_ms = t_dec.elapsed().as_secs_f64() * 1000.0;

    println!(
        "2,000-keystroke snapshot: measure.bytes={} measure.values={} (wrapper_values={}, state_values={}) encode_ms={:.3} decode_ms={:.3}",
        measure.bytes, measure.values, wrapper_values, state_values, enc_ms, dec_ms
    );

    assert_eq!(restored.text(text_id).unwrap().scalar_len(), 2_000);
    assert_eq!(measure.bytes, blob.len());
    assert_eq!(measure.values, wrapper_values.max(state_values));
    assert!(
        wrapper_values <= 35,
        "expected compact wrapper values <= 35, got {wrapper_values}"
    );
    assert_eq!(
        measure.values,
        measure_after_one.unwrap().values,
        "snapshot CBOR value count must remain O(1) constant across 1..=2,000 keystrokes"
    );
    assert!(
        measure.values <= 70,
        "expected constant canonical-state CBOR values <= 70 (68), got {}",
        measure.values
    );
    assert!(
        measure.bytes <= 2_001 * 52,
        "expected <= 104,052 bytes for 2,001 changes, got {}",
        measure.bytes
    );
}

#[test]
#[ignore = "preflight-gated 1,000,000-keystroke admission canary (RM4.11)"]
fn one_million_single_keystroke_changes_admit_within_snapshot_budget() {
    use collab_types::{AtomId, AtomRef, OperationId, TextInsertRun, TransactionId};
    use std::time::Instant;

    const KEYSTROKES: usize = 1_000_000;
    let doc = DocumentId::from_bytes([0x10; 16]);
    let scope = ScopeId::from_bytes([0x20; 16]);
    let author_actor = ActorId::from_bytes([0x0a; 16]);
    let room_actor = ActorId::from_bytes([0x0b; 16]);
    let mut room = DocumentRuntime::new(doc, scope, room_actor);

    let t_ingest = Instant::now();
    let create_op_id = OperationId::new(author_actor, 1, 0).unwrap();
    let text_id = collab_history::root_text_id_for_create(create_op_id).unwrap();
    let mut root_tx = [0u8; 16];
    root_tx[8..].copy_from_slice(&1u64.to_be_bytes());
    let root_record = ChangeRecord::from_body(
        ChangeBody::new(collab_history::ChangeBodyInit {
            document_id: doc,
            scope_id: scope,
            actor_id: author_actor,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes(root_tx),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::RootTextCreate],
        })
        .unwrap(),
    )
    .unwrap();
    let mut prev_change_id = root_record.id();

    {
        let mut batch = room.begin_silent_record_batch();
        batch.apply(std::sync::Arc::new(root_record)).unwrap();
        let mut prev_atom = AtomRef::Start;
        for idx in 0..KEYSTROKES {
            let seq = (idx as u64) + 2;
            let mut tx = [0u8; 16];
            tx[8..].copy_from_slice(&seq.to_be_bytes());
            let ch = char::from(b'a' + (idx % 26) as u8);
            let mut utf8_buf = [0u8; 4];
            let ch_str = ch.encode_utf8(&mut utf8_buf);
            let insert = TextInsertRun::new(text_id, prev_atom, AtomRef::End, ch_str).unwrap();
            let record = ChangeRecord::from_body(
                ChangeBody::new(collab_history::ChangeBodyInit {
                    document_id: doc,
                    scope_id: scope,
                    actor_id: author_actor,
                    actor_sequence: seq,
                    dependencies: vec![prev_change_id],
                    transaction_id: TransactionId::from_bytes(tx),
                    metadata: ChangeMetadata::default(),
                    operations: vec![Operation::TextInsertRun(insert)],
                })
                .unwrap(),
            )
            .unwrap();
            prev_change_id = record.id();
            let run_op_id = OperationId::new(author_actor, seq, 0).unwrap();
            prev_atom = AtomRef::Atom(AtomId::new(run_op_id, 0));
            batch.apply(std::sync::Arc::new(record)).unwrap();
        }
        batch
            .check_budget(BudgetLimit::Hard)
            .expect("1,000,000 single-keystroke changes must satisfy relay B-3 Hard budget");
        batch.commit();
    }
    let ingest_ms = t_ingest.elapsed().as_secs_f64() * 1000.0;

    room.check_budget(BudgetLimit::LocalReserve)
        .expect("1,000,000 single-keystroke changes must satisfy local B-2 LocalReserve budget");

    let t_enc = Instant::now();
    let snap = room.current_snapshot();
    let blob = snap.snapshot_blob_bytes().unwrap();
    let enc_ms = t_enc.elapsed().as_secs_f64() * 1000.0;

    let measure = snap.budget_measure().unwrap();
    let wrapper_values = collab_codec::cbor_value_count(&blob).unwrap();
    let state_values =
        collab_codec::cbor_value_count(&snap.canonical_state_bytes().unwrap()).unwrap();

    let t_dec = Instant::now();
    let validated = Snapshot::decode_canonical(&blob)
        .expect("1,000,000-keystroke snapshot must pass B-4 Snapshot::decode_canonical");
    let mut restored = DocumentRuntime::from_snapshot(validated, room_actor).unwrap();
    let dec_ms = t_dec.elapsed().as_secs_f64() * 1000.0;

    println!(
        "1,000,000-keystroke canary: changes={} measure.bytes={} ({:.2} MiB) measure.values={} (wrapper_values={}, state_values={}) ingest_ms={:.1} encode_ms={:.1} decode_ms={:.1}",
        KEYSTROKES + 1,
        measure.bytes,
        measure.bytes as f64 / (1024.0 * 1024.0),
        measure.values,
        wrapper_values,
        state_values,
        ingest_ms,
        enc_ms,
        dec_ms
    );

    assert_eq!(measure.bytes, blob.len());
    assert!(
        measure.bytes < 63 * 1024 * 1024,
        "expected < 63 MiB (below both 64 MiB Hard and 63 MiB LocalReserve), got {} bytes",
        measure.bytes
    );
    assert!(
        measure.values <= 70,
        "expected constant O(1) CBOR values <= 70, got {}",
        measure.values
    );
    assert_eq!(restored.text(text_id).unwrap().scalar_len(), KEYSTROKES);
    assert_eq!(restored.state_hash().unwrap(), room.state_hash().unwrap());

    restored
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: KEYSTROKES,
                text: "!".into(),
            }],
        )
        .expect("restored 1,000,000-keystroke runtime must author keystroke #1,000,001");
    assert_eq!(restored.text(text_id).unwrap().scalar_len(), KEYSTROKES + 1);
}

#[test]
fn dictionary_actor_and_slot_shifts_never_exceed_growth_bound() {
    let mut violations = Vec::new();

    // (a) Text `actors` dictionary shift: 128 actors `[0x01; 16] ..= [0x80; 16]` own runs in one
    // root text with `[0x80; 16]` at `actor_idx == 127` owning 450 single-character runs. Inserting
    // one character by brand-new actor `[0x00; 16]` shifts `[0x80; 16]` from `127` (1-byte uvarint)
    // to `128` (2-byte uvarint) across runs and origins.
    {
        let mut runtime = author(0x80);
        let create = runtime
            .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
            .unwrap();
        let CreatedIdentity::RootText(text_id) = create.created[0] else {
            panic!("expected root text");
        };
        for actor_byte in 1u8..=0x7fu8 {
            let mut undo = crate::UndoStack::default();
            runtime.with_actor_session(ActorId::from_bytes([actor_byte; 16]), &mut undo, |rt| {
                rt.transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "a".into(),
                    }],
                )
                .unwrap();
            });
        }
        for _ in 0..450 {
            runtime
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "z".into(),
                    }],
                )
                .unwrap();
        }

        let mut remote_replica = runtime.clone();
        let mut batch_replica = runtime.clone();
        runtime.exact_budget_usage().unwrap();
        remote_replica.exact_budget_usage().unwrap();
        batch_replica.exact_budget_usage().unwrap();

        let mut zero_undo = crate::UndoStack::default();
        let shift_change =
            runtime.with_actor_session(ActorId::from_bytes([0x00; 16]), &mut zero_undo, |rt| {
                rt.transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "q".into(),
                    }],
                )
                .unwrap()
                .outbound_change
            });

        let local_upper = runtime.budget_usage();
        let local_exact = runtime.exact_budget_usage().unwrap();
        if local_upper.bytes_upper < local_exact.bytes_upper
            || local_upper.values_upper < local_exact.values_upper
        {
            violations.push(format!(
                "text-actor-shift local: upper=({}, {}) < exact=({}, {})",
                local_upper.bytes_upper,
                local_upper.values_upper,
                local_exact.bytes_upper,
                local_exact.values_upper
            ));
        }

        remote_replica
            .apply_change_deferred_hash(&shift_change)
            .unwrap();
        let remote_upper = remote_replica.budget_usage();
        let remote_exact = remote_replica.exact_budget_usage().unwrap();
        if remote_upper.bytes_upper < remote_exact.bytes_upper
            || remote_upper.values_upper < remote_exact.values_upper
        {
            violations.push(format!(
                "text-actor-shift remote: upper=({}, {}) < exact=({}, {})",
                remote_upper.bytes_upper,
                remote_upper.values_upper,
                remote_exact.bytes_upper,
                remote_exact.values_upper
            ));
        }

        {
            let mut batch = batch_replica.begin_silent_record_batch();
            batch
                .apply(std::sync::Arc::new(
                    ChangeRecord::decode(&shift_change).unwrap(),
                ))
                .unwrap();
            batch.commit();
        }
        let batch_upper = batch_replica.budget_usage();
        let batch_exact = batch_replica.exact_budget_usage().unwrap();
        if batch_upper.bytes_upper < batch_exact.bytes_upper
            || batch_upper.values_upper < batch_exact.values_upper
        {
            violations.push(format!(
                "text-actor-shift batch: upper=({}, {}) < exact=({}, {})",
                batch_upper.bytes_upper,
                batch_upper.values_upper,
                batch_exact.bytes_upper,
                batch_exact.values_upper
            ));
        }
    }

    // (b) Placement `slots` dictionary shift: `core.table` with 129 columns (`"cell:<col_hex>"`),
    // where the highest 128 `"cell:<col_hex>"` slots are populated (`slot_idx == 0..=127`) and
    // `"cell:<max_col_hex>"` (`slot_idx == 127`) accumulates 1,200 `MoveComponent` operations
    // (`L >= 1,332`). Attaching a pre-created paragraph into the reserved lowest `"cell:<min_hex>"`
    // slot inserts at `slot_idx == 0` and shifts `"cell:<max_col_hex>"` from `127` to `128`.
    {
        let mut table_rt = author(0x41);
        let table_def = sugar::pinned_definition(&table_rt, "core.table").unwrap();
        let row_def = sugar::pinned_definition(&table_rt, "core.table-row").unwrap();
        let col_def = sugar::pinned_definition(&table_rt, "core.table-column").unwrap();

        let created_table = table_rt
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: table_def,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let table_id = created_components(&created_table.created)[0];
        table_rt
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: table_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap();

        let created_row = table_rt
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: row_def,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let row_id = created_components(&created_row.created)[0];
        table_rt
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: row_id,
                    target: PlacementTarget::ComponentSlot {
                        parent: table_id,
                        slot: "rows".into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap();

        let mut col_ids = Vec::with_capacity(129);
        for _ in 0..129 {
            let handle = table_rt
                .begin_transaction(TransactionMetadata::default())
                .unwrap();
            let created_col = table_rt
                .execute(
                    handle,
                    Command::CreateComponent {
                        definition: col_def.clone(),
                        initial_fields: BTreeMap::new(),
                        references: BTreeMap::new(),
                    },
                )
                .unwrap();
            let col_id = created_components(&created_col.created)[0];
            table_rt
                .execute(
                    handle,
                    Command::AttachComponent {
                        component_id: col_id,
                        target: PlacementTarget::ComponentSlot {
                            parent: table_id,
                            slot: "columns".into(),
                        },
                        before: col_ids
                            .last()
                            .copied()
                            .map_or(BlockRef::Start, BlockRef::Component),
                        after: BlockRef::End,
                    },
                )
                .unwrap();
            table_rt.commit_deferred_hash(handle).unwrap();
            col_ids.push(col_id);
        }

        let mut cell_slots: Vec<String> = col_ids.iter().map(|col| format!("cell:{col}")).collect();
        cell_slots.sort();
        let min_cell_slot = cell_slots[0].clone();
        let max_cell_slot = cell_slots[128].clone();
        assert!(min_cell_slot < max_cell_slot);

        let mut max_slot_first = None;
        for slot_name in &cell_slots[1..=128] {
            let handle = table_rt
                .begin_transaction(TransactionMetadata::default())
                .unwrap();
            let create =
                sugar::create_text_block_command(&table_rt, TextBlockKind::Paragraph).unwrap();
            let created = table_rt.execute(handle, create).unwrap();
            let para_id = created_components(&created.created)[0];
            table_rt
                .execute(
                    handle,
                    Command::AttachComponent {
                        component_id: para_id,
                        target: PlacementTarget::ComponentSlot {
                            parent: row_id,
                            slot: slot_name.clone(),
                        },
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                )
                .unwrap();
            table_rt.commit_deferred_hash(handle).unwrap();
            if *slot_name == max_cell_slot {
                max_slot_first = Some(para_id);
            }
        }
        let mover_a = max_slot_first.unwrap();

        let handle = table_rt
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let create_b =
            sugar::create_text_block_command(&table_rt, TextBlockKind::Paragraph).unwrap();
        let created_b = table_rt.execute(handle, create_b).unwrap();
        let mover_b = created_components(&created_b.created)[0];
        table_rt
            .execute(
                handle,
                Command::AttachComponent {
                    component_id: mover_b,
                    target: PlacementTarget::ComponentSlot {
                        parent: row_id,
                        slot: max_cell_slot.clone(),
                    },
                    before: BlockRef::Component(mover_a),
                    after: BlockRef::End,
                },
            )
            .unwrap();
        table_rt.commit_deferred_hash(handle).unwrap();

        let max_target = PlacementTarget::ComponentSlot {
            parent: row_id,
            slot: max_cell_slot.clone(),
        };
        let mut front = mover_a;
        let mut back = mover_b;
        for _ in 0..1_200 {
            table_rt
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::MoveComponent {
                        component_id: back,
                        target: max_target.clone(),
                        before: BlockRef::Start,
                        after: BlockRef::Component(front),
                    }],
                )
                .unwrap();
            std::mem::swap(&mut front, &mut back);
        }
        assert!(table_rt.component_kernel.explicit_placement_log().len() >= 1_329);

        let create_late =
            sugar::create_text_block_command(&table_rt, TextBlockKind::Paragraph).unwrap();
        let created_late = table_rt
            .transact_deferred_hash(TransactionMetadata::default(), &[create_late])
            .unwrap();
        let late_child = created_components(&created_late.created)[0];

        let mut remote_table_rt = table_rt.clone();
        let mut batch_table_rt = table_rt.clone();
        table_rt.exact_budget_usage().unwrap();
        remote_table_rt.exact_budget_usage().unwrap();
        batch_table_rt.exact_budget_usage().unwrap();

        let slot_shift_change = table_rt
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: late_child,
                    target: PlacementTarget::ComponentSlot {
                        parent: row_id,
                        slot: min_cell_slot,
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap()
            .outbound_change;

        let local_upper = table_rt.budget_usage();
        let local_exact = table_rt.exact_budget_usage().unwrap();
        if local_upper.bytes_upper < local_exact.bytes_upper
            || local_upper.values_upper < local_exact.values_upper
        {
            violations.push(format!(
                "placement-slot-shift local: upper=({}, {}) < exact=({}, {})",
                local_upper.bytes_upper,
                local_upper.values_upper,
                local_exact.bytes_upper,
                local_exact.values_upper
            ));
        }

        remote_table_rt
            .apply_change_deferred_hash(&slot_shift_change)
            .unwrap();
        let remote_upper = remote_table_rt.budget_usage();
        let remote_exact = remote_table_rt.exact_budget_usage().unwrap();
        if remote_upper.bytes_upper < remote_exact.bytes_upper
            || remote_upper.values_upper < remote_exact.values_upper
        {
            violations.push(format!(
                "placement-slot-shift remote: upper=({}, {}) < exact=({}, {})",
                remote_upper.bytes_upper,
                remote_upper.values_upper,
                remote_exact.bytes_upper,
                remote_exact.values_upper
            ));
        }

        {
            let mut batch = batch_table_rt.begin_silent_record_batch();
            batch
                .apply(std::sync::Arc::new(
                    ChangeRecord::decode(&slot_shift_change).unwrap(),
                ))
                .unwrap();
            batch.commit();
        }
        let batch_upper = batch_table_rt.budget_usage();
        let batch_exact = batch_table_rt.exact_budget_usage().unwrap();
        if batch_upper.bytes_upper < batch_exact.bytes_upper
            || batch_upper.values_upper < batch_exact.values_upper
        {
            violations.push(format!(
                "placement-slot-shift batch: upper=({}, {}) < exact=({}, {})",
                batch_upper.bytes_upper,
                batch_upper.values_upper,
                batch_exact.bytes_upper,
                batch_exact.values_upper
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "dictionary shift Growth violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn tombstone_subtree_1000_children_stays_sound_without_quadratic_budget_blowup() {
    use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
    use collab_types::{BlockRef, PinnedDefinitionKey, PlacementTarget};
    use std::collections::BTreeMap;

    let official = ComponentRegistry::official();
    let pin = |type_id: &str| {
        let def = official
            .definition(&ComponentDefinitionKey {
                type_id: type_id.into(),
                schema_version: 1,
            })
            .unwrap();
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: def.hash(),
        }
    };
    let quote_pin = pin("core.blockquote");
    let para_pin = pin("core.paragraph");

    let mut rt = author(0xb0);
    let q_res = rt
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: quote_pin,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let CreatedIdentity::Component(quote_id) = q_res.created[0] else {
        panic!("expected component");
    };
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[Command::AttachComponent {
            component_id: quote_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        }],
    )
    .unwrap();

    // Attach 1,000 child paragraphs inside `quote.children`.
    let mut prev: Option<ComponentId> = None;
    let create_cmds: Vec<Command> = (0..1_000)
        .map(|_| Command::CreateComponent {
            definition: para_pin.clone(),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .collect();
    let created = rt
        .transact_chunked_deferred_hash(TransactionMetadata::default(), &create_cmds)
        .unwrap();
    let child_ids: Vec<ComponentId> = created
        .created
        .iter()
        .filter_map(|id| match id {
            CreatedIdentity::Component(cid) => Some(*cid),
            _ => None,
        })
        .collect();
    assert_eq!(child_ids.len(), 1_000);
    let attach_cmds: Vec<Command> = child_ids
        .iter()
        .map(|&cid| {
            let cmd = Command::AttachComponent {
                component_id: cid,
                target: PlacementTarget::ComponentSlot {
                    parent: quote_id,
                    slot: "content".into(),
                },
                before: prev.map_or(BlockRef::Start, BlockRef::Component),
                after: BlockRef::End,
            };
            prev = Some(cid);
            cmd
        })
        .collect();
    rt.transact_chunked_deferred_hash(TransactionMetadata::default(), &attach_cmds)
        .unwrap();

    // Tighten exact baseline before tombstoning all 1,001 components in one transaction.
    let _ = rt.exact_budget_usage().unwrap();
    rt.tombstone_subtree_deferred_hash(quote_id, false).unwrap();

    let upper = rt.budget_usage();
    let exact = rt.exact_budget_usage().unwrap();
    assert!(
        upper.values_upper >= exact.values_upper,
        "values upper bound {} fell below exact {}",
        upper.values_upper,
        exact.values_upper
    );
    assert!(
        upper.bytes_upper >= exact.bytes_upper,
        "bytes upper bound {} fell below exact {}",
        upper.bytes_upper,
        exact.bytes_upper
    );
    assert!(
        upper.values_upper < exact.values_upper.saturating_mul(2),
        "values upper bound {} blew up >= 2x over exact {} (quadratic PlacementTouch overestimate!)",
        upper.values_upper,
        exact.values_upper
    );
    // Linear O(N) growth (`PLACED_COMPONENT_BYTES = 256` + `2 * change_bytes` + `SIBLING_BYTES * N`)
    // yields ~2.5x on 1,000 tombstoned components instead of the old ~15.7x quadratic (~4.8 MB) blowup.
    assert!(
        upper.bytes_upper < exact.bytes_upper.saturating_mul(3),
        "bytes upper bound {} blew up >= 3x over exact {} (quadratic PlacementTouch overestimate!)",
        upper.bytes_upper,
        exact.bytes_upper
    );
}

#[test]
fn tombstone_subtree_chunked_handles_over_4096_live_components_and_exact_budget_report() {
    use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
    use collab_types::{BlockRef, PinnedDefinitionKey, PlacementTarget};
    use std::collections::BTreeMap;

    let official = ComponentRegistry::official();
    let pin = |type_id: &str| {
        let def = official
            .definition(&ComponentDefinitionKey {
                type_id: type_id.into(),
                schema_version: 1,
            })
            .unwrap();
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: def.hash(),
        }
    };
    let quote_pin = pin("core.blockquote");
    let para_pin = pin("core.paragraph");

    let mut rt = author(0xb1);
    let q_res = rt
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: quote_pin,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let CreatedIdentity::Component(quote_id) = q_res.created[0] else {
        panic!("expected component");
    };
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[Command::AttachComponent {
            component_id: quote_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        }],
    )
    .unwrap();

    // Create and attach 4,200 child paragraphs inside `quote.content` (4,201 live components > 4,096!).
    const CHILDREN: usize = 4_200;
    let create_cmds: Vec<Command> = (0..CHILDREN)
        .map(|_| Command::CreateComponent {
            definition: para_pin.clone(),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .collect();
    let created = rt
        .transact_chunked_deferred_hash(TransactionMetadata::default(), &create_cmds)
        .unwrap();
    let child_ids: Vec<ComponentId> = created
        .created
        .iter()
        .filter_map(|id| match id {
            CreatedIdentity::Component(cid) => Some(*cid),
            _ => None,
        })
        .collect();
    assert_eq!(child_ids.len(), CHILDREN);

    let mut prev: Option<ComponentId> = None;
    let attach_cmds: Vec<Command> = child_ids
        .iter()
        .map(|&cid| {
            let cmd = Command::AttachComponent {
                component_id: cid,
                target: PlacementTarget::ComponentSlot {
                    parent: quote_id,
                    slot: "content".into(),
                },
                before: prev.map_or(BlockRef::Start, BlockRef::Component),
                after: BlockRef::End,
            };
            prev = Some(cid);
            cmd
        })
        .collect();
    rt.transact_chunked_deferred_hash(TransactionMetadata::default(), &attach_cmds)
        .unwrap();
    assert_eq!(rt.budget_usage().live_components, CHILDREN + 1);

    // Sync a second replica before tombstoning.
    let mut peer = DocumentRuntime::from_snapshot(
        rt.current_snapshot().validate().unwrap(),
        ActorId::from_bytes([0xb2; 16]),
    )
    .unwrap();

    // Single-change tombstone_subtree fails above 4,096 operations; chunked tombstone succeeds!
    assert!(rt.tombstone_subtree_deferred_hash(quote_id, false).is_err());

    let tomb = rt
        .tombstone_subtree_chunked(
            TransactionMetadata {
                undoable: false,
                ..TransactionMetadata::default()
            },
            quote_id,
        )
        .expect("tombstone_subtree_chunked must split >4,096 live components cleanly");
    assert!(
        tomb.changes.len() >= 3,
        "4,201 TombstoneComponent ops must split across >= 3 chunks, got {}",
        tomb.changes.len()
    );
    assert_eq!(rt.budget_usage().live_components, 0);
    assert_eq!(rt.budget_usage().tombstoned_components, CHILDREN + 1);

    for ch in &tomb.changes {
        peer.apply_change_deferred_hash(ch.canonical_bytes())
            .unwrap();
    }
    assert_eq!(peer.state_hash().unwrap(), tomb.state_hash);

    // `exact_budget_report()` returns `exact: true` matching exact snapshot usage!
    let exact_report = rt.exact_budget_report().unwrap();
    assert!(
        exact_report.metrics.iter().all(|m| m.exact),
        "exact_budget_report must report exact == true on all 5 metrics"
    );
    let exact_usage = rt.exact_budget_usage().unwrap();
    assert_eq!(exact_report.metrics[3].used, exact_usage.values_upper);
    assert_eq!(exact_report.metrics[4].used, exact_usage.bytes_upper);
}
