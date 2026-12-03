//! RM4.6 P2: the incremental placement reducer seen through the runtime (ADR-0022 decision 8,
//! ADR-0023 slot families and `root_placeable`). Each test names the rule that it holds.

use super::*;
use collab_types::{ComponentCreate, ComponentPlacementOp, PlacementConflictReason};

const TABLE: &str = "example.table";
const COLUMN: &str = "example.column";
const ROW: &str = "example.row";

fn text(value: &str) -> CanonicalValue {
    CanonicalValue::Text(value.into())
}

fn entry(key: &str, value: CanonicalValue) -> (CanonicalValue, CanonicalValue) {
    (text(key), value)
}

fn definition_key(type_id: &str) -> CanonicalValue {
    CanonicalValue::Map(vec![
        entry("schema_version", CanonicalValue::Int(1)),
        entry("type_id", text(type_id)),
    ])
}

/// A slot entry of a manifest: `allowed` definitions of version 1, min 0, and the given max. A
/// family entry carries the `slot_family` key of ADR-0023 decision 2.
fn slot_entry(allowed: &[&str], family: Option<(&str, &str, &str)>) -> CanonicalValue {
    let mut items = vec![
        entry(
            "allowed_definitions",
            CanonicalValue::Array(allowed.iter().map(|id| definition_key(id)).collect()),
        ),
        entry("max", CanonicalValue::Null),
        entry("min", CanonicalValue::Int(0)),
    ];
    if let Some((prefix, key_slot, key_definition)) = family {
        items.push(entry(
            "slot_family",
            CanonicalValue::Map(vec![
                entry("key_definition", definition_key(key_definition)),
                entry("key_slot", text(key_slot)),
                entry("prefix", text(prefix)),
            ]),
        ));
    }
    CanonicalValue::Map(items)
}

/// The official `core.paragraph@1` manifest retyped as `type_id`, with the given slots and the
/// optional `root_placeable` flag.
fn manifest(
    type_id: &str,
    slots: Vec<(&str, CanonicalValue)>,
    root_placeable: Option<bool>,
) -> CanonicalValue {
    let mut manifest = official_manifest_with_type("core.paragraph", 1, type_id);
    let CanonicalValue::Map(entries) = &mut manifest else {
        panic!("official manifests are maps")
    };
    entries.retain(|(key, _)| key != &text("slots") && key != &text("root_placeable"));
    entries.push(entry(
        "slots",
        CanonicalValue::Map(
            slots
                .into_iter()
                .map(|(name, slot)| (text(name), slot))
                .collect(),
        ),
    ));
    if let Some(flag) = root_placeable {
        entries.push(entry("root_placeable", CanonicalValue::Bool(flag)));
    }
    manifest
}

fn table_manifest() -> CanonicalValue {
    manifest(
        TABLE,
        vec![
            ("columns", slot_entry(&[COLUMN], None)),
            ("rows", slot_entry(&[ROW], None)),
        ],
        None,
    )
}

fn column_manifest() -> CanonicalValue {
    manifest(COLUMN, vec![], Some(false))
}

fn row_manifest() -> CanonicalValue {
    manifest(
        ROW,
        vec![(
            "cell",
            slot_entry(&["core.paragraph"], Some(("cell", "columns", COLUMN))),
        )],
        Some(false),
    )
}

fn pinned(manifest: &CanonicalValue, type_id: &str) -> PinnedDefinitionKey {
    PinnedDefinitionKey {
        type_id: type_id.into(),
        schema_version: 1,
        definition_hash: definition_hash(manifest),
    }
}

fn create(key: PinnedDefinitionKey) -> Command {
    Command::CreateComponent {
        definition: key,
        initial_fields: BTreeMap::new(),
        references: BTreeMap::new(),
    }
}

fn paragraph_key() -> PinnedDefinitionKey {
    let key = ComponentDefinitionKey {
        type_id: "core.paragraph".into(),
        schema_version: 1,
    };
    PinnedDefinitionKey {
        type_id: key.type_id.clone(),
        schema_version: 1,
        definition_hash: ComponentRegistry::official()
            .definition(&key)
            .unwrap()
            .hash(),
    }
}

fn create_one(rt: &mut DocumentRuntime, key: PinnedDefinitionKey) -> ComponentId {
    created_components(
        &rt.transact(TransactionMetadata::default(), &[create(key)])
            .unwrap()
            .created,
    )[0]
}

fn place(rt: &mut DocumentRuntime, component_id: ComponentId, target: PlacementTarget) {
    rt.transact(
        TransactionMetadata::default(),
        &[attach(component_id, target, BlockRef::Start, BlockRef::End)],
    )
    .unwrap();
}

fn family(row: ComponentId, column: ComponentId) -> PlacementTarget {
    slot(row, &format!("cell:{}", column.to_hex()))
}

/// A table with two columns, one row, and one paragraph in each cell, attached and committed.
struct Tabular {
    rt: DocumentRuntime,
    table: ComponentId,
    columns: [ComponentId; 2],
    row: ComponentId,
    cells: [ComponentId; 2],
}

fn tabular(actor: u8) -> Tabular {
    let mut rt = runtime(actor);
    let (table_m, column_m, row_m) = (table_manifest(), column_manifest(), row_manifest());
    rt.transact(
        TransactionMetadata::default(),
        &[append_command(vec![
            table_m.clone(),
            column_m.clone(),
            row_m.clone(),
        ])],
    )
    .unwrap();
    let table = create_one(&mut rt, pinned(&table_m, TABLE));
    let columns = [
        create_one(&mut rt, pinned(&column_m, COLUMN)),
        create_one(&mut rt, pinned(&column_m, COLUMN)),
    ];
    let row = create_one(&mut rt, pinned(&row_m, ROW));
    let cells = [
        create_one(&mut rt, paragraph_key()),
        create_one(&mut rt, paragraph_key()),
    ];
    place(&mut rt, table, PlacementTarget::ScopeRoot);
    place(&mut rt, columns[0], slot(table, "columns"));
    place(&mut rt, columns[1], slot(table, "columns"));
    place(&mut rt, row, slot(table, "rows"));
    place(&mut rt, cells[0], family(row, columns[0]));
    place(&mut rt, cells[1], family(row, columns[1]));
    Tabular {
        rt,
        table,
        columns,
        row,
        cells,
    }
}

fn by_component(mut patches: Vec<Patch>) -> Vec<Patch> {
    patches.sort_by_key(|patch| match patch {
        Patch::ComponentInserted { component_id, .. }
        | Patch::ComponentRemoved { component_id, .. } => *component_id,
        other => panic!("not a placement patch: {other:?}"),
    });
    patches
}

fn lifecycle(rt: &DocumentRuntime, component_id: ComponentId) -> ComponentLifecycleState {
    rt.component_state()
        .unwrap()
        .lifecycle(component_id)
        .cloned()
        .unwrap()
}

fn attached(target: PlacementTarget, index: u32) -> ComponentLifecycleState {
    ComponentLifecycleState::Attached { target, index }
}

fn root_order(rt: &DocumentRuntime) -> Vec<ComponentId> {
    rt.component_state()
        .unwrap()
        .slot_children(&PlacementTarget::ScopeRoot)
        .to_vec()
}

#[test]
fn inverted_anchor_move_inserts_immediately_after_before_on_every_replica() {
    // BK2 (owner decision 1, ADR-0022 8.2): with both anchors present and before positioned after
    // `after`, the move lands immediately after `before`. Only End before Start and the same
    // component on both sides are InvalidAnchorOrder.
    let mut author = runtime(60);
    let (a, _) = create_paragraph_at(&mut author, 0);
    let (b, _) = create_paragraph_at(&mut author, 1);
    let (c, _) = create_paragraph_at(&mut author, 2);
    assert_eq!(root_order(&author), vec![a, b, c]);
    // Without `a` the siblings are [b, c]: before = c is after `after` = b.
    let moved = author
        .transact(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: a,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(c),
                after: BlockRef::Component(b),
            }],
        )
        .expect("an inverted pair is a placement, not an error");
    assert_eq!(root_order(&author), vec![b, c, a]);
    assert!(author
        .component_state()
        .unwrap()
        .placement_diagnostics()
        .is_empty());
    let mut replica = runtime(61);
    for change in history(&author) {
        replica.apply_change(&change).unwrap();
    }
    assert_eq!(root_order(&replica), vec![b, c, a]);
    assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
    assert_eq!(moved.patches.len(), 1);
    // End before Start stays refused: the inversion is only that pair.
    let refused = author.transact(
        TransactionMetadata::default(),
        &[Command::MoveComponent {
            component_id: a,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::End,
            after: BlockRef::Start,
        }],
    );
    assert!(refused.is_err());
}

fn create_paragraph_at(rt: &mut DocumentRuntime, index: usize) -> (ComponentId, CommitResult) {
    let result = rt.transact_block(TextBlockKind::Paragraph, index).unwrap();
    (created_components(&result.created)[0], result)
}

#[test]
fn restore_reattaches_the_tombstone_cascade_in_prior_order() {
    // BK6 (ADR-0022 8.3): a Restore re-attaches the descendants that the reversed Tombstone
    // cascaded to Detached, each into its prior slot after its prior predecessor.
    let (mut rt, container, [first, second, aside]) = populated_container(62);
    rt.transact(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent {
            component_id: container,
        }],
    )
    .unwrap();
    for child in [first, second, aside] {
        assert_eq!(lifecycle(&rt, child), ComponentLifecycleState::Detached);
    }
    let restored = rt
        .transact(
            TransactionMetadata::default(),
            &[Command::RestoreComponent {
                component_id: container,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .unwrap();
    assert_eq!(
        lifecycle(&rt, container),
        attached(PlacementTarget::ScopeRoot, 0)
    );
    assert_eq!(
        lifecycle(&rt, first),
        attached(slot(container, "children"), 0)
    );
    assert_eq!(
        lifecycle(&rt, second),
        attached(slot(container, "children"), 1)
    );
    assert_eq!(lifecycle(&rt, aside), attached(slot(container, "aside"), 0));
    // One patch per component whose state changed (rule P-I).
    assert_eq!(
        by_component(restored.patches),
        by_component(vec![
            inserted(container, PlacementTarget::ScopeRoot, 0),
            inserted(first, slot(container, "children"), 0),
            inserted(second, slot(container, "children"), 1),
            inserted(aside, slot(container, "aside"), 0),
        ])
    );
    // A replica that applies the whole history agrees, change by change.
    let mut replica = runtime(63);
    let log = history(&rt);
    let (last, earlier) = log.split_last().unwrap();
    for change in earlier {
        replica.apply_change(change).unwrap();
    }
    apply_checked(&mut replica, last);
    assert_eq!(replica.state_hash().unwrap(), rt.state_hash().unwrap());
}

#[test]
fn restore_leaves_descendants_that_the_owner_decision_excludes_detached() {
    // Owner decision 2 and rules 2.2 and 2.4: a component placed after the tombstone, and one
    // that was detached before it (so it is not in the cascade set), stay where they are.
    let (mut rt, container, [first, second, aside]) = populated_container(64);
    let third = created_components(
        &rt.transact_block(TextBlockKind::Paragraph, 0)
            .unwrap()
            .created,
    )[0];
    rt.transact(
        TransactionMetadata::default(),
        &[Command::DetachComponent {
            component_id: third,
        }],
    )
    .unwrap();
    place(&mut rt, third, slot(container, "children"));
    rt.transact(
        TransactionMetadata::default(),
        &[Command::DetachComponent {
            component_id: third,
        }],
    )
    .unwrap();
    rt.transact(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent {
            component_id: container,
        }],
    )
    .unwrap();
    // `second` is placed again after the tombstone: it is no longer the cascade's to restore.
    place(&mut rt, second, PlacementTarget::ScopeRoot);
    rt.transact(
        TransactionMetadata::default(),
        &[Command::RestoreComponent {
            component_id: container,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        }],
    )
    .unwrap();
    assert_eq!(
        lifecycle(&rt, first),
        attached(slot(container, "children"), 0)
    );
    assert_eq!(lifecycle(&rt, aside), attached(slot(container, "aside"), 0));
    assert_eq!(lifecycle(&rt, third), ComponentLifecycleState::Detached);
    assert!(matches!(
        lifecycle(&rt, second),
        ComponentLifecycleState::Attached {
            target: PlacementTarget::ScopeRoot,
            ..
        }
    ));
}

#[test]
fn restore_cascade_through_slot_family_children_emits_one_patch_per_descendant() {
    // ADR-0023 F4 and BK8: the cascade enumerates every slot, including the family members
    // `cell:<hex>`, a tombstone detaches them, and a restore returns them to their families.
    let Tabular {
        mut rt,
        table,
        columns,
        row,
        cells,
        ..
    } = tabular(65);
    let cell = |index: usize| family(row, columns[index]);
    assert_eq!(lifecycle(&rt, cells[0]), attached(cell(0), 0));
    assert_eq!(lifecycle(&rt, cells[1]), attached(cell(1), 0));
    let tombstoned = rt
        .transact(
            TransactionMetadata::default(),
            &[Command::TombstoneComponent { component_id: row }],
        )
        .unwrap();
    assert_eq!(
        by_component(tombstoned.patches),
        by_component(vec![
            removed(
                row,
                Some((slot(table, "rows"), 0)),
                RemovedState::Tombstoned
            ),
            removed(cells[0], Some((cell(0), 0)), RemovedState::Detached),
            removed(cells[1], Some((cell(1), 0)), RemovedState::Detached),
        ])
    );
    let restored = rt
        .transact(
            TransactionMetadata::default(),
            &[Command::RestoreComponent {
                component_id: row,
                target: slot(table, "rows"),
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .unwrap();
    assert_eq!(
        by_component(restored.patches.clone()),
        by_component(vec![
            inserted(row, slot(table, "rows"), 0),
            inserted(cells[0], cell(0), 0),
            inserted(cells[1], cell(1), 0),
        ])
    );
    // A replica that applies the history reports the same list for the last change (the scoped
    // apply equals the full diff).
    let mut replica = runtime(66);
    let log = history(&rt);
    let (last, earlier) = log.split_last().unwrap();
    for change in earlier {
        replica.apply_change(change).unwrap();
    }
    assert_eq!(apply_checked(&mut replica, last), restored.patches);
    assert_eq!(replica.state_hash().unwrap(), rt.state_hash().unwrap());
}

#[test]
fn a_family_placement_needs_a_live_key_in_the_key_slot() {
    // ADR-0023 F2 and F3 for local authoring: a placement into `cell:<hex>` is valid only when the
    // component named by <hex> is a column attached in the key slot of the row's parent.
    let Tabular {
        mut rt,
        table,
        columns,
        row,
        ..
    } = tabular(67);
    let spare = created_components(
        &rt.transact_block(TextBlockKind::Paragraph, 0)
            .unwrap()
            .created,
    )[0];
    rt.transact(
        TransactionMetadata::default(),
        &[Command::DetachComponent {
            component_id: spare,
        }],
    )
    .unwrap();
    // The key names the table, which is not a column.
    let not_a_column = rt.transact(
        TransactionMetadata::default(),
        &[attach(
            spare,
            family(row, table),
            BlockRef::Start,
            BlockRef::End,
        )],
    );
    assert!(not_a_column.is_err());
    // A tombstoned column no longer admits placements into its family (F3).
    rt.transact(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent {
            component_id: columns[0],
        }],
    )
    .unwrap();
    let tombstoned_key = rt.transact(
        TransactionMetadata::default(),
        &[attach(
            spare,
            family(row, columns[0]),
            BlockRef::Start,
            BlockRef::End,
        )],
    );
    assert!(tombstoned_key.is_err());
    // The column that is still attached admits one.
    place(&mut rt, spare, family(row, columns[1]));
    assert_eq!(lifecycle(&rt, spare), attached(family(row, columns[1]), 1));
}

#[test]
fn remote_root_placement_of_a_non_root_placeable_definition_is_skipped_everywhere() {
    // ADR-0022 8.2 row 1: a root placement of a definition whose root_placeable is false is
    // skipped and recorded as SlotConstraintViolation. A remote peer may author it, so every
    // replica reaches the same state and the same diagnostic.
    let author = ActorId::from_bytes([68; 16]);
    let column_m = column_manifest();
    let column_key = pinned(&column_m, COLUMN);
    let column_id =
        collab_history::component_id_for_create(OperationId::new(author, 1, 1).unwrap()).unwrap();
    let placement_op = OperationId::new(author, 1, 2).unwrap();
    let forged = remote_change(
        author,
        1,
        Vec::new(),
        vec![
            registry_append_operation(vec![column_m]),
            Operation::ComponentCreate(ComponentCreate {
                definition: column_key,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }),
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: column_id,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            }),
        ],
    );
    let bytes = forged.canonical_bytes().unwrap();
    let mut first = runtime(69);
    let mut second = runtime(70);
    first.apply_change(&bytes).unwrap();
    second.apply_change(&bytes).unwrap();
    for replica in [&first, &second] {
        let state = replica.component_state().unwrap();
        assert_eq!(
            state.lifecycle(column_id),
            Some(&ComponentLifecycleState::Detached)
        );
        assert_eq!(
            state.placement_diagnostics(),
            &[collab_types::PlacementDiagnostic {
                operation_id: placement_op,
                component_id: column_id,
                reason: PlacementConflictReason::SlotConstraintViolation,
            }]
        );
    }
    assert_eq!(first.state_hash().unwrap(), second.state_hash().unwrap());
    // Local authoring refuses the same placement, because the reducer would skip it.
    let mut local = runtime(71);
    let column_m = column_manifest();
    local
        .transact(
            TransactionMetadata::default(),
            &[append_command(vec![column_m.clone()])],
        )
        .unwrap();
    let column = create_one(&mut local, pinned(&column_m, COLUMN));
    assert!(local
        .transact(
            TransactionMetadata::default(),
            &[attach(
                column,
                PlacementTarget::ScopeRoot,
                BlockRef::Start,
                BlockRef::End
            )],
        )
        .is_err());
}

#[test]
fn concurrent_insert_that_undoes_and_redoes_a_suffix_converges_in_every_delivery_order() {
    // The incremental reducer places a late concurrent entry before entries that were applied
    // earlier: it undoes that suffix, applies the entry, and redoes the suffix. Whatever the
    // delivery order, the state hash and the patches equal the other order's, and the scoped
    // apply equals the full diff.
    let mut base = runtime(72);
    let (a, _) = create_paragraph_at(&mut base, 0);
    let (b, _) = create_paragraph_at(&mut base, 1);
    let (c, _) = create_paragraph_at(&mut base, 2);
    let setup = history(&base);
    let mut left = runtime(73);
    let mut right = runtime(74);
    for change in &setup {
        left.apply_change(change).unwrap();
        right.apply_change(change).unwrap();
    }
    // Two concurrent moves of the same block, and a concurrent tombstone of another.
    let move_left = left
        .transact(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: a,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(c),
                after: BlockRef::End,
            }],
        )
        .unwrap();
    let move_right = right
        .transact(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: a,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::Component(b),
            }],
        )
        .unwrap();
    let tombstone_right = right
        .transact(
            TransactionMetadata::default(),
            &[Command::TombstoneComponent { component_id: c }],
        )
        .unwrap();
    let changes = [
        move_left.outbound_change.clone(),
        move_right.outbound_change.clone(),
        tombstone_right.outbound_change.clone(),
    ];
    let mut hashes = BTreeSet::new();
    let mut orders = BTreeSet::new();
    for order in permutations(changes.len()) {
        let mut replica = runtime(75);
        for change in &setup {
            replica.apply_change(change).unwrap();
        }
        for index in order {
            // The second change of the right author depends on its first, so it is delivered
            // only after it (a permutation that breaks that is pending, then promoted).
            apply_checked(&mut replica, &changes[index]);
        }
        hashes.insert(replica.state_hash().unwrap());
        orders.insert(root_order(&replica));
    }
    assert_eq!(hashes.len(), 1, "every delivery order converges");
    assert_eq!(orders.len(), 1);
}

#[test]
fn a_131_carrying_a_slot_family_prefix_other_than_cell_is_refused() {
    // ADR-0023 decision 2 fixes the slot family prefix to "cell". An operation 131 whose definition
    // names another prefix is refused as an invalid definition, locally and on a receiver, and
    // leaves the registry as it was; the same definition with "cell" is admitted.
    let column = column_manifest();
    let named = |prefix: &str| {
        manifest(
            "example.famrow",
            vec![(
                prefix,
                slot_entry(&["core.paragraph"], Some((prefix, "columns", COLUMN))),
            )],
            Some(false),
        )
    };
    let refused = named("row");
    let invalid = CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition);

    let mut local = runtime(0xB1);
    let before = local.state_hash().unwrap();
    assert_eq!(
        local
            .transact(
                TransactionMetadata::default(),
                &[append_command(vec![column.clone(), refused.clone()])],
            )
            .unwrap_err(),
        invalid
    );
    assert_eq!(
        local.state_hash().unwrap(),
        before,
        "a refused 131 leaves no trace"
    );
    assert!(local.graph().accepted().is_empty());

    let carried = |definitions: Vec<CanonicalValue>| {
        remote_change(
            ActorId::from_bytes([0xB2; 16]),
            1,
            Vec::new(),
            vec![registry_append_operation(definitions)],
        )
        .canonical_bytes()
        .unwrap()
    };
    let mut receiver = runtime(0xB3);
    let before = receiver.state_hash().unwrap();
    assert_eq!(
        receiver
            .apply_change(&carried(vec![column.clone(), refused]))
            .unwrap_err(),
        invalid
    );
    assert_eq!(receiver.state_hash().unwrap(), before);
    assert!(receiver.graph().accepted().is_empty());

    // The control: the prefix cell, on the same shape.
    let admitted = named("cell");
    local
        .transact(
            TransactionMetadata::default(),
            &[append_command(vec![column.clone(), admitted.clone()])],
        )
        .expect("the prefix cell is admitted locally");
    receiver
        .apply_change(&carried(vec![column, admitted]))
        .expect("the prefix cell is admitted on a receiver");
    for (name, replica) in [("local", &local), ("receiver", &receiver)] {
        assert!(
            replica
                .component_registry()
                .definition(&ComponentDefinitionKey {
                    type_id: "example.famrow".into(),
                    schema_version: 1,
                })
                .is_ok(),
            "{name}: the definition with the prefix cell is in the registry"
        );
    }
}
