//! RM4.6 P2: tests of the incremental placement reducer (ADR-0022 decision 8, ADR-0023 slot
//! families and `root_placeable`). The cost tests count reducer steps and never time anything. The
//! differential tests compare the incremental reducer with a naive batch reference that orders the
//! entries by Kahn's algorithm with minimum-OperationId tie-breaking over a breadth-first
//! happens-before, then applies the rules of the entries in that order on a fresh state. The
//! reference shares the per-entry rule function with the reducer (the rules are verified
//! independently by the oracle in tools/oracle); what it checks is the ordering, the version-vector
//! queries, and the undo and redo of the incremental route.

use super::*;
use crate::kernel::generic::StateCausality;
use crate::kernel::snapshot_happens_before;
use collab_types::{
    ActorId, BlockRef, ChangeId, ComponentId, ComponentLifecycleState, OperationId,
    PlacementAction, PlacementConflictReason, PlacementTarget,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

type Reason = PlacementConflictReason;

fn op(actor: u8, sequence: u64, index: u32) -> OperationId {
    OperationId::new(ActorId::from_bytes([actor; 16]), sequence, index).unwrap()
}

fn cid(n: u8) -> ComponentId {
    ComponentId::from_bytes([n; 16])
}

fn key(type_id: &str) -> serde_json::Value {
    json!({"type_id": type_id, "schema_version": 1})
}

fn slot_json(allowed: &[&str], min: u64, max: Option<u64>) -> serde_json::Value {
    json!({
        "allowed_definitions": allowed.iter().map(|id| key(id)).collect::<Vec<_>>(),
        "min": min,
        "max": max,
    })
}

fn definition(
    type_id: &str,
    slots: serde_json::Value,
    root_placeable: Option<bool>,
) -> Arc<ComponentDefinition> {
    let mut manifest = json!({
        "manifest_format": 1,
        "type_id": type_id,
        "schema_version": 1,
        "state_profile": "core.generic.v1",
        "fields": {},
        "slots": slots,
        "commands": [],
        "anchors": [],
        "capabilities": [],
        "migration_policy": "explicit_only",
    });
    if let Some(flag) = root_placeable {
        manifest["root_placeable"] = json!(flag);
    }
    Arc::new(ComponentDefinition::from_json(manifest).unwrap())
}

/// The definitions of the tests: plain leaves, a box with a `kids` slot, a limited box with a
/// minimum and a maximum, a table with columns and rows, a column and a row that are not root
/// placeable, and the row's slot family `cell` keyed by a column attached in `columns`.
struct World {
    components: BTreeMap<ComponentId, (OperationId, Arc<ComponentDefinition>)>,
}

impl World {
    fn new() -> Self {
        Self {
            components: BTreeMap::new(),
        }
    }

    fn plain() -> Arc<ComponentDefinition> {
        definition("example.plain", json!({}), None)
    }

    fn boxed() -> Arc<ComponentDefinition> {
        definition(
            "example.box",
            json!({"kids": slot_json(&["example.plain", "example.box"], 0, None)}),
            None,
        )
    }

    fn limited() -> Arc<ComponentDefinition> {
        definition(
            "example.limited",
            json!({"kids": slot_json(&["example.plain"], 1, Some(2))}),
            None,
        )
    }

    fn table() -> Arc<ComponentDefinition> {
        definition(
            "example.table",
            json!({
                "columns": slot_json(&["example.column"], 0, None),
                "rows": slot_json(&["example.row"], 0, None),
            }),
            None,
        )
    }

    fn column() -> Arc<ComponentDefinition> {
        definition("example.column", json!({}), Some(false))
    }

    fn row() -> Arc<ComponentDefinition> {
        let mut family = slot_json(&["example.plain"], 0, None);
        family["slot_family"] = json!({
            "prefix": "cell",
            "key_slot": "columns",
            "key_definition": key("example.column"),
        });
        definition("example.row", json!({"cell": family}), Some(false))
    }

    /// Adds a component created by the operation `(0xA0, 1, n)`: every history of the tests starts
    /// with that creating change, which every other change depends on.
    fn add(&mut self, id: u8, definition: Arc<ComponentDefinition>) -> ComponentId {
        let component = cid(id);
        self.components
            .insert(component, (op(0xa0, 1, u32::from(id)), definition));
        component
    }
}

impl PlacementEnv for World {
    fn component(&self, id: ComponentId) -> Result<Option<PlacedComponent<'_>>> {
        Ok(self
            .components
            .get(&id)
            .map(|(created_by, definition)| PlacedComponent {
                created_by: *created_by,
                definition,
            }))
    }
}

fn entry(
    operation: OperationId,
    component: ComponentId,
    action: PlacementAction,
) -> PlacementLogEntry {
    PlacementLogEntry {
        operation_id: operation,
        component_id: component,
        action,
    }
}

fn attach(target: PlacementTarget, before: BlockRef, after: BlockRef) -> PlacementAction {
    PlacementAction::Attach {
        target,
        before,
        after,
    }
}

fn mv(target: PlacementTarget, before: BlockRef, after: BlockRef) -> PlacementAction {
    PlacementAction::Move {
        target,
        before,
        after,
    }
}

fn restore(target: PlacementTarget, before: BlockRef, after: BlockRef) -> PlacementAction {
    PlacementAction::Restore {
        target,
        before,
        after,
    }
}

fn slot(parent: ComponentId, name: &str) -> PlacementTarget {
    PlacementTarget::ComponentSlot {
        parent,
        slot: name.into(),
    }
}

fn family(row: ComponentId, column: ComponentId) -> PlacementTarget {
    slot(row, &format!("cell:{}", column.to_hex()))
}

fn component(id: ComponentId) -> BlockRef {
    BlockRef::Component(id)
}

/// One actor, one chain: every operation of a later sequence follows the earlier ones.
fn chain(a: OperationId, b: OperationId) -> Result<bool> {
    Ok((a.actor_sequence, a.operation_index) < (b.actor_sequence, b.operation_index))
}

/// A world and a reducer fed by one author, one entry per step of the chain.
struct Chain {
    world: World,
    reducer: PlacementReducer,
    next: u64,
}

impl Chain {
    fn new(world: World) -> Self {
        Self {
            world,
            reducer: PlacementReducer::new(),
            next: 2,
        }
    }

    fn put(&mut self, component: ComponentId, action: PlacementAction) -> InsertReport {
        let operation = op(1, self.next, 0);
        self.next += 1;
        self.reducer
            .insert(entry(operation, component, action), &self.world, &mut chain)
            .unwrap()
    }

    fn outcome(&self) -> PlacementOutcome {
        self.reducer.outcome(self.world.components.keys().copied())
    }

    fn lifecycle(&self, component: ComponentId) -> ComponentLifecycleState {
        self.outcome().lifecycles[&component].clone()
    }

    fn children(&self, target: &PlacementTarget) -> Vec<ComponentId> {
        self.outcome()
            .slot_children
            .get(target)
            .cloned()
            .unwrap_or_default()
    }

    fn reasons(&self) -> Vec<Reason> {
        self.outcome()
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.reason)
            .collect()
    }
}

fn attached(target: PlacementTarget, index: u32) -> ComponentLifecycleState {
    ComponentLifecycleState::Attached { target, index }
}

// ---------------------------------------------------------------------------------------------
// ADR-0022 decision 8.2: the rows of the anchor table, in order.

#[test]
fn rows_of_the_anchor_table_decide_in_order() {
    let mut world = World::new();
    let [a, b, c, d] = [
        world.add(1, World::plain()),
        world.add(2, World::plain()),
        world.add(3, World::plain()),
        world.add(4, World::plain()),
    ];
    let root = PlacementTarget::ScopeRoot;
    let mut chain = Chain::new(world);
    chain.put(a, attach(root.clone(), BlockRef::Start, BlockRef::End));
    chain.put(b, attach(root.clone(), component(a), BlockRef::End));
    chain.put(c, attach(root.clone(), component(b), BlockRef::End));
    assert_eq!(chain.children(&root), vec![a, b, c]);
    assert!(chain.reasons().is_empty());

    // Row 2: End before Start. Row 3: the same component on both sides. Row 4: an anchor that names
    // the placed component. Row 5: an anchor that was never placed in the target.
    for (before, after) in [
        (BlockRef::End, BlockRef::Start),
        (component(b), component(b)),
        (component(a), BlockRef::End),
        (BlockRef::Start, component(a)),
        (component(d), BlockRef::End),
    ] {
        let before_state = chain.outcome();
        chain.put(a, mv(root.clone(), before, after));
        let after_state = chain.outcome();
        assert_eq!(chain.reasons().last(), Some(&Reason::InvalidAnchorOrder));
        assert_eq!(after_state.slot_children, before_state.slot_children);
    }

    // Rows 6 and 7. The siblings without `a` are [b, c]. With before = c and after = b the pair is
    // inverted, so the move lands immediately after `before` (BK2).
    chain.put(a, mv(root.clone(), component(c), component(b)));
    assert_eq!(chain.children(&root), vec![b, c, a]);
    // Row 6: both present and in order, immediately before `after`.
    chain.put(a, mv(root.clone(), component(b), component(c)));
    assert_eq!(chain.children(&root), vec![b, a, c]);
    // Start as `before` is position 0, and `after` End is the end: row 6 appends before End.
    chain.put(a, mv(root.clone(), BlockRef::Start, BlockRef::End));
    assert_eq!(chain.children(&root), vec![b, c, a]);
    // Row 8: End as `before` is absent, so `after` decides.
    chain.put(a, mv(root.clone(), BlockRef::End, component(b)));
    assert_eq!(chain.children(&root), vec![a, b, c]);
    // Row 7: Start as `after` is absent, so `before` decides: immediately after b.
    chain.put(a, mv(root.clone(), component(b), BlockRef::Start));
    assert_eq!(chain.children(&root), vec![b, a, c]);
    // Start on both sides is position 0 through `before`.
    chain.put(a, mv(root.clone(), BlockRef::Start, BlockRef::Start));
    assert_eq!(chain.children(&root), vec![a, b, c]);
    // End on both sides appends through `after`.
    chain.put(a, mv(root.clone(), BlockRef::End, BlockRef::End));
    assert_eq!(chain.children(&root), vec![b, c, a]);
}

#[test]
fn a_non_root_placeable_definition_is_skipped_at_the_root_before_any_anchor_row() {
    // Row 1 precedes every other row: the root placement is SlotConstraintViolation even when the
    // pair is also inverted. The same definition is placeable into a slot of its parent.
    let mut world = World::new();
    let table = world.add(1, World::table());
    let column = world.add(2, World::column());
    let root = PlacementTarget::ScopeRoot;
    let mut chain = Chain::new(world);
    chain.put(column, attach(root.clone(), BlockRef::End, BlockRef::Start));
    assert_eq!(chain.reasons(), vec![Reason::SlotConstraintViolation]);
    assert_eq!(chain.lifecycle(column), ComponentLifecycleState::Detached);
    chain.put(table, attach(root.clone(), BlockRef::Start, BlockRef::End));
    chain.put(
        column,
        attach(slot(table, "columns"), BlockRef::Start, BlockRef::End),
    );
    assert_eq!(chain.reasons(), vec![Reason::SlotConstraintViolation]);
    assert_eq!(chain.lifecycle(column), attached(slot(table, "columns"), 0));
}

// ---------------------------------------------------------------------------------------------
// ADR-0022 decision 8.3: the Restore cascade.

struct Tree {
    chain: Chain,
    outer: ComponentId,
    kids: [ComponentId; 3],
    inner: ComponentId,
    leaf: ComponentId,
}

/// `outer` at the root with the kids k0, k1, `inner` in `kids`, and `leaf` inside `inner`.
fn tree() -> Tree {
    let mut world = World::new();
    let outer = world.add(1, World::boxed());
    let kids = [
        world.add(2, World::plain()),
        world.add(3, World::plain()),
        world.add(5, World::plain()),
    ];
    let inner = world.add(4, World::boxed());
    let leaf = world.add(6, World::plain());
    let mut chain = Chain::new(world);
    let all = |target: PlacementTarget| attach(target, BlockRef::Start, BlockRef::End);
    chain.put(outer, all(PlacementTarget::ScopeRoot));
    chain.put(kids[0], all(slot(outer, "kids")));
    chain.put(kids[1], all(slot(outer, "kids")));
    chain.put(inner, all(slot(outer, "kids")));
    chain.put(leaf, all(slot(inner, "kids")));
    Tree {
        chain,
        outer,
        kids,
        inner,
        leaf,
    }
}

#[test]
fn restore_cascade_rules_2_1_to_2_4() {
    // The tombstone cascades every descendant, nested ones included, to Detached.
    let Tree {
        mut chain,
        outer,
        kids,
        inner,
        leaf,
    } = tree();
    let root = PlacementTarget::ScopeRoot;
    chain.put(outer, PlacementAction::Tombstone);
    for descendant in [kids[0], kids[1], inner, leaf] {
        assert_eq!(
            chain.lifecycle(descendant),
            ComponentLifecycleState::Detached
        );
    }
    // Rule 1 and the cascade in prior order, top-down: the nested leaf returns after `inner`.
    chain.put(outer, restore(root.clone(), BlockRef::Start, BlockRef::End));
    assert_eq!(
        chain.children(&slot(outer, "kids")),
        vec![kids[0], kids[1], inner]
    );
    assert_eq!(chain.children(&slot(inner, "kids")), vec![leaf]);
    assert!(chain.reasons().is_empty());
    // Rule 2.1: a second restore (the concurrent one) finds every descendant attached and skips it
    // silently; it only moves the restored component.
    chain.put(outer, restore(root.clone(), BlockRef::Start, BlockRef::End));
    assert_eq!(
        chain.children(&slot(outer, "kids")),
        vec![kids[0], kids[1], inner]
    );
    assert!(chain.reasons().is_empty());

    // Rule 2.2: a descendant with an entry between the tombstone and the restore stays where that
    // entry put it, and a descendant with a skipped entry in that interval does too.
    let Tree {
        mut chain,
        outer,
        kids,
        inner,
        leaf,
    } = tree();
    chain.put(outer, PlacementAction::Tombstone);
    chain.put(
        kids[0],
        attach(root.clone(), BlockRef::Start, BlockRef::End),
    );
    chain.put(kids[1], PlacementAction::Detach);
    chain.put(outer, restore(root.clone(), BlockRef::Start, BlockRef::End));
    // The restore, placed between the Start and End anchors, lands after the kid that is already
    // at the root.
    assert_eq!(chain.lifecycle(kids[0]), attached(root.clone(), 0));
    assert_eq!(chain.lifecycle(outer), attached(root.clone(), 1));
    assert_eq!(chain.lifecycle(kids[1]), ComponentLifecycleState::Detached);
    assert_eq!(chain.children(&slot(outer, "kids")), vec![inner]);
    assert_eq!(chain.children(&slot(inner, "kids")), vec![leaf]);

    // Rule 2.3: when the prior parent is not Attached after its own step, the descendant stays
    // Detached and the restore records TargetUnavailable for it.
    let Tree {
        mut chain,
        outer,
        inner,
        leaf,
        ..
    } = tree();
    chain.put(outer, PlacementAction::Tombstone);
    chain.put(inner, PlacementAction::Tombstone);
    chain.put(outer, restore(root.clone(), BlockRef::Start, BlockRef::End));
    assert_eq!(chain.lifecycle(inner), ComponentLifecycleState::Tombstoned);
    assert_eq!(chain.lifecycle(leaf), ComponentLifecycleState::Detached);
    let last = chain.outcome().diagnostics.last().cloned().unwrap();
    assert_eq!(last.reason, Reason::TargetUnavailable);
    assert_eq!(last.component_id, leaf);

    // Rule 3 of 8.3: a descendant that was Detached by its own action before the tombstone is not
    // in the cascade set, and a Detach cascade is not reversed by a later Restore (8.4).
    let Tree {
        mut chain,
        outer,
        kids,
        ..
    } = tree();
    chain.put(kids[0], PlacementAction::Detach);
    chain.put(outer, PlacementAction::Detach);
    chain.put(outer, attach(root.clone(), BlockRef::Start, BlockRef::End));
    assert_eq!(
        chain.children(&slot(outer, "kids")),
        Vec::<ComponentId>::new()
    );
    assert_eq!(chain.lifecycle(kids[1]), ComponentLifecycleState::Detached);
}

// ---------------------------------------------------------------------------------------------
// ADR-0023 rules F1 to F4.

struct Table {
    chain: Chain,
    table: ComponentId,
    columns: [ComponentId; 2],
    row: ComponentId,
    cells: [ComponentId; 2],
}

fn tabular() -> Table {
    let mut world = World::new();
    let table = world.add(1, World::table());
    let columns = [world.add(2, World::column()), world.add(3, World::column())];
    let row = world.add(4, World::row());
    let cells = [world.add(5, World::plain()), world.add(6, World::plain())];
    let mut chain = Chain::new(world);
    let all = |target: PlacementTarget| attach(target, BlockRef::Start, BlockRef::End);
    chain.put(table, all(PlacementTarget::ScopeRoot));
    chain.put(columns[0], all(slot(table, "columns")));
    chain.put(columns[1], all(slot(table, "columns")));
    chain.put(row, all(slot(table, "rows")));
    chain.put(cells[0], all(family(row, columns[0])));
    chain.put(cells[1], all(family(row, columns[1])));
    Table {
        chain,
        table,
        columns,
        row,
        cells,
    }
}

#[test]
fn family_placement_requires_a_live_key_component_in_the_key_slot() {
    // F2: the component named by the hex digits exists, has the key definition, and is Attached in
    // the key slot of the row's parent. Every other key is TargetUnavailable.
    let Table {
        mut chain,
        table,
        columns,
        row,
        cells,
    } = tabular();
    assert!(chain.reasons().is_empty());
    assert_eq!(
        chain.lifecycle(cells[0]),
        attached(family(row, columns[0]), 0)
    );
    let stray = chain.world.add(7, World::plain());
    // The key names a component that exists but is not a column.
    chain.put(
        stray,
        attach(family(row, table), BlockRef::Start, BlockRef::End),
    );
    // The key names a component that does not exist.
    chain.put(
        stray,
        attach(family(row, cid(99)), BlockRef::Start, BlockRef::End),
    );
    // A slot name that is not a family member of the row, and one with the wrong digit count.
    chain.put(
        stray,
        attach(slot(row, "cell:abc"), BlockRef::Start, BlockRef::End),
    );
    chain.put(
        stray,
        attach(slot(row, "cells"), BlockRef::Start, BlockRef::End),
    );
    assert_eq!(
        chain.reasons(),
        vec![
            Reason::TargetUnavailable,
            Reason::TargetUnavailable,
            Reason::SlotConstraintViolation,
            Reason::SlotConstraintViolation,
        ]
    );
    assert_eq!(chain.lifecycle(stray), ComponentLifecycleState::Detached);
    // A live key admits a second member of the same family: F1 has no maximum.
    chain.put(
        stray,
        attach(family(row, columns[0]), BlockRef::Start, BlockRef::End),
    );
    assert_eq!(chain.lifecycle(stray), attached(family(row, columns[0]), 1));
}

#[test]
fn a_tombstoned_key_makes_family_placements_unavailable_and_keeps_the_cells() {
    // F3: a tombstoned column is not Attached, so a placement into its family is TargetUnavailable.
    // Its cells keep their blocks as children of the row. Restoring the column reveals them.
    let Table {
        mut chain,
        table,
        columns,
        row,
        cells,
    } = tabular();
    chain.put(columns[0], PlacementAction::Tombstone);
    assert_eq!(
        chain.lifecycle(cells[0]),
        attached(family(row, columns[0]), 0)
    );
    let stray = chain.world.add(7, World::plain());
    chain.put(
        stray,
        attach(family(row, columns[0]), BlockRef::Start, BlockRef::End),
    );
    assert_eq!(chain.reasons(), vec![Reason::TargetUnavailable]);
    chain.put(
        columns[0],
        restore(slot(table, "columns"), BlockRef::Start, BlockRef::End),
    );
    chain.put(
        stray,
        attach(family(row, columns[0]), BlockRef::Start, BlockRef::End),
    );
    assert_eq!(chain.reasons(), vec![Reason::TargetUnavailable]);
    assert_eq!(chain.lifecycle(stray), attached(family(row, columns[0]), 1));
}

#[test]
fn tombstone_and_detach_cascade_through_family_children_and_restore_returns_them() {
    // F4: the cascade enumerates slot-family children. A tombstoned row is restored with its cells
    // in their prior families. A detach followed by an attach does not restore them.
    let Table {
        mut chain,
        table,
        columns,
        row,
        cells,
    } = tabular();
    chain.put(row, PlacementAction::Tombstone);
    assert_eq!(chain.lifecycle(cells[0]), ComponentLifecycleState::Detached);
    assert_eq!(chain.lifecycle(cells[1]), ComponentLifecycleState::Detached);
    chain.put(
        row,
        restore(slot(table, "rows"), BlockRef::Start, BlockRef::End),
    );
    assert_eq!(
        chain.lifecycle(cells[0]),
        attached(family(row, columns[0]), 0)
    );
    assert_eq!(
        chain.lifecycle(cells[1]),
        attached(family(row, columns[1]), 0)
    );
    // A Detach cascades too, and a later Attach leaves the cells detached (decision 8.4).
    chain.put(row, PlacementAction::Detach);
    assert_eq!(chain.lifecycle(cells[0]), ComponentLifecycleState::Detached);
    chain.put(
        row,
        attach(slot(table, "rows"), BlockRef::Start, BlockRef::End),
    );
    assert_eq!(chain.lifecycle(cells[0]), ComponentLifecycleState::Detached);
    assert_eq!(chain.lifecycle(cells[1]), ComponentLifecycleState::Detached);
}

// ---------------------------------------------------------------------------------------------
// Cost: deterministic operation counts (ADR-0022 decision 8.6).

/// A history of `n` entries that each follow the one before: one chain.
fn long_chain(count: usize) -> (World, PlacementReducer, Vec<ComponentId>) {
    let mut world = World::new();
    let ids: Vec<ComponentId> = (0..4u8).map(|i| world.add(i + 1, World::plain())).collect();
    let mut reducer = PlacementReducer::new();
    for index in 0..count {
        let component = ids[index % ids.len()];
        let action = if index % 3 == 0 {
            attach(PlacementTarget::ScopeRoot, BlockRef::Start, BlockRef::End)
        } else if index % 3 == 1 {
            mv(PlacementTarget::ScopeRoot, BlockRef::Start, BlockRef::End)
        } else {
            PlacementAction::Detach
        };
        reducer
            .insert(
                entry(op(1, index as u64 + 2, 0), component, action),
                &world,
                &mut chain,
            )
            .unwrap();
    }
    (world, reducer, ids)
}

#[test]
fn an_append_after_everything_costs_one_scan_step_whatever_the_history_length() {
    let mut reports = Vec::new();
    for prior in [100usize, 10_000] {
        let (world, mut reducer, ids) = long_chain(prior);
        assert_eq!(reducer.len(), prior);
        let report = reducer
            .insert(
                entry(
                    op(1, prior as u64 + 2, 0),
                    ids[0],
                    attach(PlacementTarget::ScopeRoot, BlockRef::Start, BlockRef::End),
                ),
                &world,
                &mut chain,
            )
            .unwrap();
        reports.push(report);
    }
    for report in &reports {
        assert_eq!(
            report.scanned, 1,
            "one happens-before query: the last entry precedes it"
        );
        assert_eq!(report.undone, 0);
        assert_eq!(report.applied, 1, "one step, no redo");
    }
    assert_eq!(reports[0].scanned, reports[1].scanned);
    assert_eq!(reports[0].applied, reports[1].applied);
}

/// `base` entries of one chain, and then `concurrent` entries by distinct actors that follow the
/// whole chain and no other (they are pairwise concurrent).
#[test]
fn a_concurrent_insert_costs_its_concurrent_suffix() {
    for base in [50usize, 5_000] {
        let (world, mut reducer, ids) = long_chain(base);
        // The chain ends at sequence base + 1. Eight actors then act concurrently: each of them
        // follows the whole chain. `after_chain` says that an operation of the chain precedes the
        // concurrent ones, and the concurrent ones are unrelated to each other.
        let mut after_chain = |a: OperationId, b: OperationId| -> Result<bool> {
            if a.actor_id == b.actor_id {
                return chain(a, b);
            }
            // The creating change (actor 0xA0) and the chain precede every concurrent actor.
            Ok(a.actor_id == ActorId::from_bytes([0xa0; 16])
                || a.actor_id == ActorId::from_bytes([1; 16]))
        };
        // The concurrent actors have identities above the chain actor, so each new entry sorts
        // after the earlier ones except the last, whose actor is lowest of them: it lands first.
        let actors: [u8; 4] = [9, 8, 7, 6];
        let mut last = None;
        for actor in actors {
            last = Some(
                reducer
                    .insert(
                        entry(
                            op(actor, 1, 0),
                            ids[0],
                            mv(PlacementTarget::ScopeRoot, BlockRef::Start, BlockRef::End),
                        ),
                        &world,
                        &mut after_chain,
                    )
                    .unwrap(),
            );
        }
        let last = last.unwrap();
        // The last insert scans the three concurrent entries before it reaches the chain entry
        // that precedes it, undoes the three that sort after it, applies itself, and redoes them.
        assert_eq!(last.scanned, 4);
        assert_eq!(last.undone, 3);
        assert_eq!(last.applied, 4, "its own step and three redos");
        assert_eq!(last.position, base);
    }
}

// ---------------------------------------------------------------------------------------------
// The premise of the sink-insertion theorem.

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "sink-insertion premise")]
fn inserting_an_entry_whose_component_creation_is_not_in_its_past_trips_the_debug_assertion() {
    let mut world = World::new();
    let a = world.add(1, World::plain());
    let mut reducer = PlacementReducer::new();
    // No operation of the creating change precedes the placement: the 129 is concurrent with it.
    let mut concurrent = |_: OperationId, _: OperationId| -> Result<bool> { Ok(false) };
    let _ = reducer.insert(
        entry(
            op(1, 2, 0),
            a,
            attach(PlacementTarget::ScopeRoot, BlockRef::Start, BlockRef::End),
        ),
        &world,
        &mut concurrent,
    );
}

// ---------------------------------------------------------------------------------------------
// Differential tests: the incremental reducer against the naive batch Kahn-min reference.

/// One change of a test history: its actor, sequence, the earlier changes it depends on, and its
/// placement operations.
struct ChangeSpec {
    actor: u8,
    sequence: u64,
    depends_on: Vec<usize>,
    operations: Vec<(ComponentId, PlacementAction)>,
}

struct History {
    world: World,
    changes: Vec<ChangeSpec>,
    clock: BTreeMap<(ActorId, u64), ChangeId>,
    dependencies: BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    entries: Vec<Vec<PlacementLogEntry>>,
}

fn change_id(index: usize) -> ChangeId {
    ChangeId::from_bytes([index as u8 + 1; 32])
}

impl History {
    /// Change 0 is the genesis that creates every component of the world (actor 0xA0).
    fn new(world: World, changes: Vec<ChangeSpec>) -> Self {
        let mut clock = BTreeMap::new();
        let mut dependencies = BTreeMap::new();
        let mut entries = Vec::new();
        let genesis_actor = ActorId::from_bytes([0xa0; 16]);
        clock.insert((genesis_actor, 1), change_id(0));
        dependencies.insert(change_id(0), BTreeSet::new());
        entries.push(Vec::new());
        let mut last_of_actor: BTreeMap<u8, usize> = BTreeMap::new();
        for (offset, change) in changes.iter().enumerate() {
            let index = offset + 1;
            let actor = ActorId::from_bytes([change.actor; 16]);
            clock.insert((actor, change.sequence), change_id(index));
            let mut deps: BTreeSet<ChangeId> = BTreeSet::from([change_id(0)]);
            deps.extend(change.depends_on.iter().map(|d| change_id(*d)));
            if let Some(previous) = last_of_actor.insert(change.actor, index) {
                deps.insert(change_id(previous));
            }
            dependencies.insert(change_id(index), deps);
            entries.push(
                change
                    .operations
                    .iter()
                    .enumerate()
                    .map(|(position, (component, action))| {
                        entry(
                            op(change.actor, change.sequence, position as u32),
                            *component,
                            action.clone(),
                        )
                    })
                    .collect(),
            );
        }
        Self {
            world,
            changes,
            clock,
            dependencies,
            entries,
        }
    }

    /// Changes that a delivery order may deliver now: those whose dependencies are delivered.
    fn deliverable(&self, delivered: &BTreeSet<usize>, index: usize) -> bool {
        let spec = &self.changes[index - 1];
        let deps: BTreeSet<ChangeId> = self.dependencies[&change_id(index)].clone();
        let _ = spec;
        deps.iter()
            .all(|dep| delivered.iter().any(|d| change_id(*d) == *dep) || *dep == change_id(0))
    }

    /// The naive reference: Kahn's algorithm with minimum-OperationId tie-breaking over the
    /// breadth-first happens-before of the dependency map, then the rules on a fresh state.
    fn batch(&self, delivered: &[PlacementLogEntry]) -> PlacementOutcome {
        let count = delivered.len();
        let before: Vec<Vec<bool>> = (0..count)
            .map(|i| {
                (0..count)
                    .map(|j| {
                        i != j
                            && snapshot_happens_before(
                                &self.clock,
                                &self.dependencies,
                                delivered[i].operation_id,
                                delivered[j].operation_id,
                            )
                    })
                    .collect()
            })
            .collect();
        let mut popped = vec![false; count];
        let mut order = Vec::new();
        while order.len() < count {
            let next = (0..count)
                .filter(|&j| !popped[j] && (0..count).all(|i| !before[i][j] || popped[i]))
                .min_by_key(|&j| delivered[j].operation_id)
                .expect("the dependency relation is acyclic");
            popped[next] = true;
            order.push(delivered[next].clone());
        }
        PlacementReducer::from_order(order, &self.world)
            .unwrap()
            .outcome(self.world.components.keys().copied())
    }

    /// Feeds the changes in `order` to an incremental reducer and compares it with the batch
    /// reference after every insert. Returns the final outcome.
    fn run_counting(&self, order: &[usize], coverage: &mut Coverage) -> PlacementOutcome {
        let causality = StateCausality::from_maps(Some(&self.clock), Some(&self.dependencies));
        let mut reducer = PlacementReducer::new();
        let mut delivered: Vec<PlacementLogEntry> = Vec::new();
        for &index in order {
            for placement in &self.entries[index] {
                let mut precedes =
                    |a: OperationId, b: OperationId| causality.operation_happens_before(a, b);
                let report = reducer
                    .insert(placement.clone(), &self.world, &mut precedes)
                    .unwrap();
                coverage.inserts += 1;
                coverage.undone_inserts += usize::from(report.undone > 0);
                coverage.undone_steps += report.undone;
                delivered.push(placement.clone());
                assert_eq!(
                    reducer.outcome(self.world.components.keys().copied()),
                    self.batch(&delivered),
                    "after {} entries of the order {order:?}",
                    delivered.len()
                );
            }
        }
        let outcome = reducer.outcome(self.world.components.keys().copied());
        coverage.record(&outcome);
        outcome
    }

    /// Every delivery order of the changes: a permutation in which each change follows the changes
    /// it depends on.
    fn delivery_orders(&self) -> Vec<Vec<usize>> {
        fn extend(
            history: &History,
            order: &mut Vec<usize>,
            delivered: &mut BTreeSet<usize>,
            out: &mut Vec<Vec<usize>>,
        ) {
            if order.len() == history.changes.len() {
                out.push(order.clone());
                return;
            }
            for index in 1..=history.changes.len() {
                if delivered.contains(&index) || !history.deliverable(delivered, index) {
                    continue;
                }
                delivered.insert(index);
                order.push(index);
                extend(history, order, delivered, out);
                order.pop();
                delivered.remove(&index);
            }
        }
        let mut out = Vec::new();
        extend(self, &mut Vec::new(), &mut BTreeSet::new(), &mut out);
        out
    }
}

/// What the differential runs exercised, so that a pass cannot mean that nothing happened.
#[derive(Default)]
struct Coverage {
    inserts: usize,
    undone_inserts: usize,
    undone_steps: usize,
    reasons: BTreeSet<String>,
    attached: usize,
    tombstoned: usize,
    family_children: usize,
    nested: usize,
}

impl Coverage {
    fn record(&mut self, outcome: &PlacementOutcome) {
        for diagnostic in &outcome.diagnostics {
            self.reasons.insert(format!("{:?}", diagnostic.reason));
        }
        for (target, children) in &outcome.slot_children {
            self.attached += children.len();
            if let PlacementTarget::ComponentSlot { slot, .. } = target {
                self.nested += children.len();
                if slot.starts_with("cell:") {
                    self.family_children += children.len();
                }
            }
        }
        self.tombstoned += outcome
            .lifecycles
            .values()
            .filter(|state| matches!(state, ComponentLifecycleState::Tombstoned))
            .count();
    }

    fn assert_exercised(&self) {
        println!(
            "differential coverage: {} inserts, {} with an undo ({} steps undone), reasons {:?}, \
             {} attached children ({} nested, {} in slot families), {} tombstoned components",
            self.inserts,
            self.undone_inserts,
            self.undone_steps,
            self.reasons,
            self.attached,
            self.nested,
            self.family_children,
            self.tombstoned
        );
        assert!(
            self.undone_inserts > 100,
            "undo and redo ran {} times",
            self.undone_inserts
        );
        assert!(self.undone_steps >= self.undone_inserts);
        for reason in [
            "CycleDetected",
            "TargetUnavailable",
            "SlotConstraintViolation",
            "InvalidAnchorOrder",
            "InvalidLifecycleTransition",
        ] {
            assert!(
                self.reasons.contains(reason),
                "no history produced {reason}"
            );
        }
        assert!(
            self.attached > 100 && self.nested > 20,
            "attached {} nested {}",
            self.attached,
            self.nested
        );
        assert!(self.tombstoned > 10, "tombstoned {}", self.tombstoned);
        assert!(
            self.family_children > 0,
            "no history placed a slot-family child"
        );
    }
}

/// A deterministic generator (a 64-bit linear congruential generator): the seeds are the test.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % bound
    }

    fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        items[self.next(items.len() as u64) as usize].clone()
    }
}

/// The world of the random histories: boxes, a limited box, a table, columns, rows, and leaves.
fn random_world() -> (World, Vec<ComponentId>) {
    let mut world = World::new();
    let mut ids = Vec::new();
    for (id, definition) in [
        (1, World::boxed()),
        (2, World::boxed()),
        (3, World::limited()),
        (4, World::table()),
        (5, World::column()),
        (6, World::column()),
        (7, World::row()),
        (8, World::plain()),
        (9, World::plain()),
        (10, World::plain()),
        (11, World::plain()),
    ] {
        ids.push(world.add(id, definition));
    }
    (world, ids)
}

fn random_action(rng: &mut Lcg, ids: &[ComponentId]) -> (ComponentId, PlacementAction) {
    let component = rng.pick(ids);
    let targets = [
        PlacementTarget::ScopeRoot,
        PlacementTarget::ScopeRoot,
        slot(ids[0], "kids"),
        slot(ids[1], "kids"),
        slot(ids[2], "kids"),
        slot(ids[3], "columns"),
        slot(ids[3], "rows"),
        family(ids[6], ids[4]),
        family(ids[6], ids[5]),
        family(ids[6], ids[7]),
        slot(ids[0], "missing"),
    ];
    let target = rng.pick(&targets);
    let anchor = |rng: &mut Lcg, edge: BlockRef| match rng.next(4) {
        0 => component_of(rng.pick(ids)),
        _ => edge,
    };
    let before = anchor(rng, BlockRef::Start);
    let after = anchor(rng, BlockRef::End);
    let action = match rng.next(7) {
        0..=2 => attach(target, before, after),
        3 | 4 => mv(target, before, after),
        5 => PlacementAction::Detach,
        _ => match rng.next(3) {
            0 => PlacementAction::Tombstone,
            _ => restore(target, before, after),
        },
    };
    (component, action)
}

fn component_of(id: ComponentId) -> BlockRef {
    BlockRef::Component(id)
}

fn random_history(seed: u64, change_count: usize) -> History {
    let mut rng = Lcg(seed);
    let (world, ids) = random_world();
    let actors = [3u8, 5, 4];
    let mut sequence = [0u64; 3];
    let mut changes: Vec<ChangeSpec> = Vec::new();
    // The first change builds a structure that the random changes then churn: boxes, a limited box,
    // a table with two columns and a row, and leaves in slots and in the cells of the row.
    let all = |target: PlacementTarget| attach(target, BlockRef::Start, BlockRef::End);
    sequence[0] = 1;
    changes.push(ChangeSpec {
        actor: actors[0],
        sequence: 1,
        depends_on: vec![],
        operations: vec![
            (ids[0], all(PlacementTarget::ScopeRoot)),
            (ids[1], all(PlacementTarget::ScopeRoot)),
            (ids[2], all(PlacementTarget::ScopeRoot)),
            (ids[3], all(PlacementTarget::ScopeRoot)),
            (ids[4], all(slot(ids[3], "columns"))),
            (ids[5], all(slot(ids[3], "columns"))),
            (ids[6], all(slot(ids[3], "rows"))),
            (ids[7], all(slot(ids[0], "kids"))),
            (ids[8], all(slot(ids[0], "kids"))),
            (ids[9], all(family(ids[6], ids[4]))),
            (ids[10], all(slot(ids[2], "kids"))),
        ],
    });
    for index in 1..change_count {
        let which = rng.next(actors.len() as u64) as usize;
        sequence[which] += 1;
        // Every change follows the setup. The other dependencies are sparse, so most pairs of
        // changes are concurrent, which is where the order of the delivery matters.
        let mut depends_on = vec![1];
        for earlier in 2..=index {
            if rng.next(8) == 0 {
                depends_on.push(earlier);
            }
        }
        let operations = (0..1 + rng.next(3))
            .map(|_| random_action(&mut rng, &ids))
            .collect();
        changes.push(ChangeSpec {
            actor: actors[which],
            sequence: sequence[which],
            depends_on,
            operations,
        });
    }
    History::new(world, changes)
}

#[test]
fn incremental_equals_kahn_min_batch_for_every_delivery_order_of_small_histories() {
    // Every delivery order of every small history: attach, move, detach, tombstone, restore,
    // cycles, slot families, minimum and maximum slots, concurrent actors.
    let mut orders_checked = 0;
    let mut coverage = Coverage::default();
    for seed in 0..40u64 {
        let history = random_history(seed * 7919 + 1, 6);
        let mut finals = BTreeSet::new();
        for order in history.delivery_orders() {
            let outcome = history.run_counting(&order, &mut coverage);
            finals.insert(format!("{outcome:?}"));
            orders_checked += 1;
        }
        assert_eq!(
            finals.len(),
            1,
            "seed {seed}: every delivery order converges"
        );
    }
    assert!(orders_checked > 400, "{orders_checked} orders were checked");
    coverage.assert_exercised();
}

#[test]
fn incremental_equals_kahn_min_batch_on_seeded_histories_after_every_insert() {
    // Larger seeded histories with sampled delivery orders (a seeded shuffle that respects the
    // dependencies): the comparison with the batch reference runs after every insert.
    let mut coverage = Coverage::default();
    for seed in 0..16u64 {
        let history = random_history(seed * 104_729 + 3, 12);
        let mut rng = Lcg(seed + 99);
        let mut finals = BTreeSet::new();
        for _ in 0..6 {
            let mut delivered = BTreeSet::new();
            let mut order = Vec::new();
            while order.len() < history.changes.len() {
                let ready: Vec<usize> = (1..=history.changes.len())
                    .filter(|i| !delivered.contains(i) && history.deliverable(&delivered, *i))
                    .collect();
                let next = rng.pick(&ready);
                delivered.insert(next);
                order.push(next);
            }
            finals.insert(format!("{:?}", history.run_counting(&order, &mut coverage)));
        }
        assert_eq!(
            finals.len(),
            1,
            "seed {seed}: every sampled order converges"
        );
    }
    coverage.assert_exercised();
}

#[test]
fn removing_the_last_inserted_entry_restores_byte_identical_state() {
    // Undo is the inverse of apply: inserting a concurrent entry in the middle of the order (which
    // undoes and redoes a suffix) and then removing it leaves the state it had before, and the
    // same holds for a removal in the middle.
    for seed in 0..12u64 {
        let history = random_history(seed * 31 + 5, 8);
        let causality =
            StateCausality::from_maps(Some(&history.clock), Some(&history.dependencies));
        let mut reducer = PlacementReducer::new();
        let order = history.delivery_orders().into_iter().next().unwrap();
        let mut snapshots = Vec::new();
        let mut inserted = Vec::new();
        for index in order {
            for placement in &history.entries[index] {
                snapshots.push(reducer.outcome(history.world.components.keys().copied()));
                let mut precedes =
                    |a: OperationId, b: OperationId| causality.operation_happens_before(a, b);
                reducer
                    .insert(placement.clone(), &history.world, &mut precedes)
                    .unwrap();
                inserted.push(placement.operation_id);
            }
        }
        // Remove the entries newest first: each removal returns the state before its insert.
        let mut precedes =
            |a: OperationId, b: OperationId| causality.operation_happens_before(a, b);
        for (operation, before) in inserted.iter().zip(snapshots.iter()).rev() {
            reducer
                .remove(*operation, &history.world, &mut precedes)
                .unwrap();
            assert_eq!(
                &reducer.outcome(history.world.components.keys().copied()),
                before
            );
        }
        assert_eq!(reducer.len(), 0);
    }
}

/// A world that cannot resolve one component: its definition is refused, as a registry that no
/// longer holds the pinned definition would refuse it.
struct Broken<'a> {
    world: &'a World,
    broken: ComponentId,
}

impl PlacementEnv for Broken<'_> {
    fn component(&self, id: ComponentId) -> Result<Option<PlacedComponent<'_>>> {
        if id == self.broken {
            return Err(Error::UnsupportedComponentVersion.into());
        }
        self.world.component(id)
    }
}

/// Failure detected (RM4.6 P3, BK5): `insert` popped the suffix after the new entry, applied the
/// new entry, and returned the error without redoing the suffix, so a refused entry left the reducer
/// with a log that held entries its order did not. A failed insert must leave the reducer exactly as
/// it was, because a failed change is rolled back by removing its entries and every other entry must
/// still be there. The refusal is reached after the pop: the new entry detaches a leaf, so the step
/// reads the definition of the leaf's current parent, which the world refuses (the entry names only
/// the leaf, so the premise check that runs first does not read the parent). Two concurrent entries
/// follow the new one, so the suffix that the pop undoes is not empty.
#[test]
fn failed_insert_leaves_the_reducer_unchanged() {
    let mut world = World::new();
    let parent = world.add(1, World::boxed());
    let leaves: Vec<ComponentId> = (2..=4).map(|id| world.add(id, World::plain())).collect();
    // The creating operations (actor 0xa0) precede everything; the other actors are concurrent, except
    // that the attach of the first leaf precedes the detach.
    let attach_first = op(3, 2, 0);
    let detach = op(4, 2, 0);
    let mut causal = |a: OperationId, b: OperationId| -> Result<bool> {
        Ok(a.actor_id == ActorId::from_bytes([0xa0; 16])
            || (a.actor_id == b.actor_id && a.actor_sequence < b.actor_sequence)
            || (a == attach_first && b == detach))
    };
    let mut reducer = PlacementReducer::new();
    let held = [
        // The box is attached first by the creating actor, so its slots are available.
        (op(0xa0, 2, 0), parent, PlacementTarget::ScopeRoot),
        (attach_first, leaves[0], slot(parent, "kids")),
        (op(5, 2, 0), leaves[1], PlacementTarget::ScopeRoot),
        (op(6, 2, 0), leaves[2], PlacementTarget::ScopeRoot),
    ];
    for (operation, leaf, target) in held {
        reducer
            .insert(
                entry(
                    operation,
                    leaf,
                    attach(target, BlockRef::Start, BlockRef::End),
                ),
                &world,
                &mut causal,
            )
            .unwrap();
    }
    let outcome = reducer.outcome(world.components.keys().copied());
    let log = reducer.log().clone();
    let held = reducer.order.len();
    let broken = Broken {
        world: &world,
        broken: parent,
    };
    let error = reducer
        .insert(
            entry(detach, leaves[0], PlacementAction::Detach),
            &broken,
            &mut causal,
        )
        .expect_err("the step reads a definition that the world refuses");
    assert_eq!(
        error,
        collab_types::CollabError::ComponentKernel(Error::UnsupportedComponentVersion)
    );
    assert_eq!(
        reducer.order.len(),
        held,
        "the order holds every entry again"
    );
    assert_eq!(reducer.log(), &log, "the log is unchanged");
    assert_eq!(
        reducer.outcome(world.components.keys().copied()),
        outcome,
        "the reduction is unchanged"
    );
}

// ---------------------------------------------------------------------------------------------
// The manifest grammar of ADR-0023 decision 2 (slot_family) and ADR-0022 decision 6 (root_placeable).

fn try_definition(
    type_id: &str,
    slots: serde_json::Value,
    root_placeable: Option<serde_json::Value>,
) -> Result<ComponentDefinition> {
    let mut manifest = json!({
        "manifest_format": 1,
        "type_id": type_id,
        "schema_version": 1,
        "state_profile": "core.generic.v1",
        "fields": {},
        "slots": slots,
        "commands": [],
        "anchors": [],
        "capabilities": [],
        "migration_policy": "explicit_only",
    });
    if let Some(flag) = root_placeable {
        manifest["root_placeable"] = flag;
    }
    ComponentDefinition::from_json(manifest)
}

fn family_slot(prefix: &str, key_slot: &str) -> serde_json::Value {
    let mut slot = slot_json(&["example.plain"], 0, None);
    slot["slot_family"] = json!({
        "prefix": prefix,
        "key_slot": key_slot,
        "key_definition": key("example.column"),
    });
    slot
}

#[test]
fn slot_family_manifest_grammar_is_closed() {
    let admitted = try_definition(
        "example.row",
        json!({"cell": family_slot("cell", "columns")}),
        None,
    )
    .expect("a family entry named by its prefix is admitted");
    let rule = admitted.slots()["cell"]
        .family
        .as_ref()
        .expect("the family rule is kept");
    assert_eq!(rule.prefix, "cell");
    assert_eq!(rule.key_slot, "columns");
    assert_eq!(rule.key_definition.type_id, "example.column");
    assert_eq!(rule.key_definition.schema_version, 1);
    // A static slot beside the family is admitted: F1 forbids only a static name with the prefix.
    try_definition(
        "example.row",
        json!({"cell": family_slot("cell", "columns"), "note": slot_json(&["example.plain"], 0, None)}),
        None,
    )
    .expect("a static slot may coexist with a family");

    let reject = |name: &str, slots: serde_json::Value| {
        assert!(
            try_definition("example.row", slots, None).is_err(),
            "{name} must be refused"
        );
    };
    // The entry is named by its prefix.
    reject(
        "a prefix that differs from the entry name",
        json!({"cells": family_slot("cell", "columns")}),
    );
    // F1: a family has min 0 and max null.
    let mut with_minimum = family_slot("cell", "columns");
    with_minimum["min"] = json!(1);
    reject("a family minimum", json!({"cell": with_minimum}));
    let mut with_maximum = family_slot("cell", "columns");
    with_maximum["max"] = json!(4);
    reject("a family maximum", json!({"cell": with_maximum}));
    // The rule is closed: exactly prefix, key_slot, and key_definition, each well formed.
    for (name, mutate) in [
        (
            "a missing key_slot",
            json!({"prefix": "cell", "key_definition": key("example.column")}),
        ),
        (
            "an extra key",
            json!({"prefix": "cell", "key_slot": "columns", "key_definition": key("example.column"), "extra": 1}),
        ),
        (
            "a key_slot with a colon",
            json!({"prefix": "cell", "key_slot": "co:lumns", "key_definition": key("example.column")}),
        ),
        (
            "an uppercase key_slot",
            json!({"prefix": "cell", "key_slot": "Columns", "key_definition": key("example.column")}),
        ),
        (
            "a key_definition with an extra key",
            json!({"prefix": "cell", "key_slot": "columns", "key_definition": {"type_id": "example.column", "schema_version": 1, "x": 1}}),
        ),
        (
            "a key_definition with version 0",
            json!({"prefix": "cell", "key_slot": "columns", "key_definition": {"type_id": "example.column", "schema_version": 0}}),
        ),
        (
            "a prefix with a colon",
            json!({"prefix": "cell:", "key_slot": "columns", "key_definition": key("example.column")}),
        ),
        ("a rule that is not an object", json!("cell")),
    ] {
        let mut slot = slot_json(&["example.plain"], 0, None);
        slot["slot_family"] = mutate;
        reject(name, json!({"cell": slot}));
    }
    // F1: a static slot name never contains the family separator.
    reject(
        "a static slot with a colon",
        json!({"cell:00000000000000000000000000000000": slot_json(&["example.plain"], 0, None)}),
    );
}

#[test]
fn slot_family_prefix_is_closed_to_cell() {
    // ADR-0023 decision 2 fixes the prefix to "cell". The entry is named by its prefix, so a family
    // named "row" by the prefix "row" is consistent in itself and is still refused, with the class
    // of every other invalid manifest.
    try_definition(
        "example.row",
        json!({"cell": family_slot("cell", "columns")}),
        None,
    )
    .expect("the prefix cell is admitted");
    for prefix in ["row", "cells", "c", "cell_", "item"] {
        let refused = try_definition(
            "example.row",
            json!({ prefix: family_slot(prefix, "columns") }),
            None,
        );
        assert_eq!(
            refused.err(),
            Some(collab_types::CollabError::ComponentKernel(
                Error::InvalidDefinition
            )),
            "the prefix {prefix:?} must be refused as an invalid definition"
        );
    }
}

#[test]
fn root_placeable_is_stored_and_defaults_to_true() {
    let default = try_definition("example.plain", json!({}), None).unwrap();
    assert!(default.root_placeable());
    let explicit = try_definition("example.plain", json!({}), Some(json!(true))).unwrap();
    assert!(explicit.root_placeable());
    let refused = try_definition("example.plain", json!({}), Some(json!(false))).unwrap();
    assert!(!refused.root_placeable());
    assert!(try_definition("example.plain", json!({}), Some(json!("no"))).is_err());
}
