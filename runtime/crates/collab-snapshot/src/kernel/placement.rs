//! The incremental placement reducer (ADR-0022 decision 8, ADR-0023 decision 2, the planner rulings
//! of RM4.6 P2).
//!
//! The log of operations 128 is reduced in one total order: Kahn's algorithm with
//! minimum-OperationId tie-breaking over happens-before between the entries, and over nothing else.
//! After rule O1 and decision 8.1 every component that a 128 names has its 129 in the causal past of
//! that 128, and a 129 writes no log entry, so the ADR-0018 creation-before-reference edge is
//! vacuous and causality is the only edge.
//!
//! # The sink-insertion theorem
//!
//! A new entry `N` arrives after its causal predecessors (a change is applied only when its declared
//! dependencies are accepted, and the operations of one change apply in index order), so no entry
//! held depends on `N`: `N` is a sink of the DAG. Popping a sink releases nothing, so adding `N`
//! never changes the relative order of the entries held. `N` becomes ready once its last causal
//! predecessor is popped, and it is popped at the first step after that where its OperationId is
//! below the entry the ordinary run would pop. Its position is therefore the first index after its
//! last causal predecessor whose entry has a greater OperationId, and the end if there is none.
//!
//! # The incremental route
//!
//! `insert` scans back from the end over the entries that are not predecessors of `N` (one
//! version-vector query each, so O(concurrent suffix)), finds that position, undoes the suffix after
//! it through the per-entry undo journals, applies `N`, and redoes the suffix. A batch build inserts
//! the entries of a log one by one in a linear extension of causality (ordered by causal depth) with
//! the same routine, which equals Kahn-min by induction on the theorem.
//!
//! The undo journal of an entry stores, for every mutation the entry made, the inverse that restores
//! the prior lifecycle state and position of the placed component and of every cascaded or restored
//! descendant, the diagnostics the entry emitted, and the Tombstone cascade record that a later
//! Restore reads (ADR-0022 decision 8.3). The state and the journals are derived, never canonical.

use super::{ComponentDefinition, ComponentDefinitionKey, PlacementLogEntry};
use collab_types::{
    BlockRef, ComponentId, ComponentKernelError as Error, ComponentLifecycleState, OperationId,
    PlacementAction, PlacementConflictReason as Reason, PlacementDiagnostic, PlacementTarget,
    Result,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::sync::Arc;

/// What the reducer reads of a component: the operation 129 that created it and its pinned
/// definition (slots, slot families, and `root_placeable`).
pub(crate) struct PlacedComponent<'a> {
    pub(crate) created_by: OperationId,
    pub(crate) definition: &'a ComponentDefinition,
}

/// The components of a document, as the reducer sees them.
pub(crate) trait PlacementEnv {
    /// The component, or `None` when the document holds no such component.
    fn component(&self, id: ComponentId) -> Result<Option<PlacedComponent<'_>>>;
}

/// Whether the operation 128 `a` happens before `b`.
pub(crate) type Precedes<'a> = dyn FnMut(OperationId, OperationId) -> Result<bool> + 'a;

/// What one insert or removal cost, in reducer steps: the happens-before queries of the scan, the
/// entries undone, and the entries applied (the new entry and the redone suffix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsertReport {
    /// The index of the entry in the total order.
    pub position: usize,
    /// Happens-before queries made to find the position.
    pub scanned: usize,
    /// Entries undone, which are the entries ordered after the new one.
    pub undone: usize,
    /// Steps applied: the new entry and every redone entry.
    pub applied: usize,
}

/// The reduction of a log: the lifecycle of every component, the children of every slot, and the
/// conflict diagnostics, in the order the entries emitted them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlacementOutcome {
    pub(crate) lifecycles: BTreeMap<ComponentId, ComponentLifecycleState>,
    pub(crate) slot_children: BTreeMap<PlacementTarget, Vec<ComponentId>>,
    pub(crate) diagnostics: Vec<PlacementDiagnostic>,
}

/// The components and slots that a stretch of inserts touched, with their state before the first
/// touch and after the last (ADR-0022 rule P-I). A component that only shifted because a sibling
/// came or went is in a touched slot but not in `before`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacementDelta {
    /// The lifecycle of each touched component before the stretch.
    pub before: BTreeMap<ComponentId, ComponentLifecycleState>,
    /// The lifecycle of each touched component after the stretch.
    pub after: BTreeMap<ComponentId, ComponentLifecycleState>,
    /// The children of each touched slot before the stretch.
    pub slots_before: BTreeMap<PlacementTarget, Vec<ComponentId>>,
    /// The children of each touched slot after the stretch.
    pub slots_after: BTreeMap<PlacementTarget, Vec<ComponentId>>,
}

/// One slot of a cascade and its children in the order they had.
#[derive(Debug, PartialEq, Eq)]
struct Group {
    slot: PlacementTarget,
    children: Vec<ComponentId>,
}

/// A descendant of a cascade: its identity and the group (slot and sibling order) it was in.
#[derive(Debug, PartialEq, Eq)]
struct Cascaded {
    id: ComponentId,
    group: usize,
}

/// The cascade set of an accepted Tombstone (ADR-0022 decision 8.3): the attached descendants in
/// pre-order, each with the slot and prior sibling order it had. Derived and never canonical.
#[derive(Debug, PartialEq, Eq)]
struct TombstoneRecord {
    position: usize,
    cascade: Vec<Cascaded>,
    groups: Vec<Group>,
}

/// The inverse of one mutation.
#[derive(Debug, Clone)]
enum Undo {
    /// The component was removed from `children[target]` at `index`.
    Removed {
        component: ComponentId,
        target: PlacementTarget,
        index: usize,
    },
    /// The component was inserted into `children[target]` at `index`.
    Inserted {
        component: ComponentId,
        target: PlacementTarget,
        index: usize,
    },
    /// `children[target]` was taken whole, and every child detached.
    Took {
        target: PlacementTarget,
        children: Vec<ComponentId>,
    },
    Tombstoned {
        component: ComponentId,
        was: bool,
    },
    EverTombstoned(ComponentId),
    EverPlaced(PlacementTarget, ComponentId),
    TombstoneRecord {
        component: ComponentId,
        prior: Option<Arc<TombstoneRecord>>,
    },
    LastEntry {
        component: ComponentId,
        prior: Option<usize>,
    },
    Diagnostic,
}

type Journal = Vec<Undo>;

#[derive(Debug, Clone, Default)]
struct Tracker {
    slots: BTreeMap<PlacementTarget, Vec<ComponentId>>,
    components: BTreeMap<ComponentId, (Option<PlacementTarget>, bool)>,
}

/// The live reduction state after the entries applied so far.
#[derive(Debug, Clone, Default)]
struct State {
    /// The slot that each attached component is in.
    attached: BTreeMap<ComponentId, PlacementTarget>,
    /// The children of every slot that has any, in order. An empty list is never stored.
    children: BTreeMap<PlacementTarget, Vec<ComponentId>>,
    tombstoned: BTreeSet<ComponentId>,
    /// Components that an accepted Tombstone ever reached (the precondition of a Restore).
    ever_tombstoned: BTreeSet<ComponentId>,
    /// `(target, component)` pairs that an accepted placement put in the target at least once.
    ever_placed: BTreeSet<(PlacementTarget, ComponentId)>,
    /// The latest accepted Tombstone of each component.
    tombstones: BTreeMap<ComponentId, Arc<TombstoneRecord>>,
    /// The position of the latest entry of each component, accepted or skipped.
    last_entry: BTreeMap<ComponentId, usize>,
    diagnostics: Vec<PlacementDiagnostic>,
    tracker: Option<Tracker>,
}

#[derive(Clone)]
struct Ordered {
    entry: Arc<PlacementLogEntry>,
    undo: Journal,
}

/// The log of placement entries and its incremental reduction. `reduced` is false for a log built
/// from raw records, whose reduction is built on demand by `build`.
pub(crate) struct PlacementReducer {
    log: BTreeMap<OperationId, Arc<PlacementLogEntry>>,
    order: Vec<Arc<Ordered>>,
    state: State,
    reduced: bool,
}

impl Clone for PlacementReducer {
    fn clone(&self) -> Self {
        crate::instrumentation::count(crate::instrumentation::Counter::ReducerClones);
        Self {
            log: self.log.clone(),
            order: self.order.clone(),
            state: self.state.clone(),
            reduced: self.reduced,
        }
    }
}

impl std::fmt::Debug for PlacementReducer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacementReducer")
            .field("entries", &self.log.len())
            .field("reduced", &self.reduced)
            .finish()
    }
}

/// Two reducers are equal when they hold the same log: the reduction is a function of the log and
/// of the causal relation.
impl PartialEq for PlacementReducer {
    fn eq(&self, other: &Self) -> bool {
        self.log.len() == other.log.len()
            && self
                .log
                .iter()
                .zip(other.log.iter())
                .all(|((left_id, left), (right_id, right))| left_id == right_id && left == right)
    }
}

impl Eq for PlacementReducer {}

impl Default for PlacementReducer {
    fn default() -> Self {
        Self::new()
    }
}

fn skip(state: &mut State, journal: &mut Journal, entry: &PlacementLogEntry, reason: Reason) {
    state.push_diagnostic(
        journal,
        PlacementDiagnostic {
            operation_id: entry.operation_id,
            component_id: entry.component_id,
            reason,
        },
    );
}

impl State {
    // ---- tracking ---------------------------------------------------------------------------

    fn touch_slot(&mut self, target: &PlacementTarget) {
        if let Some(tracker) = &mut self.tracker {
            if !tracker.slots.contains_key(target) {
                let list = self.children.get(target).cloned().unwrap_or_default();
                tracker.slots.insert(target.clone(), list);
            }
        }
    }

    fn touch_component(&mut self, component: ComponentId) {
        if let Some(tracker) = &mut self.tracker {
            tracker.components.entry(component).or_insert_with(|| {
                (
                    self.attached.get(&component).cloned(),
                    self.tombstoned.contains(&component),
                )
            });
        }
    }

    // ---- primitives; each journals its own inverse -------------------------------------------

    fn push_diagnostic(&mut self, journal: &mut Journal, diagnostic: PlacementDiagnostic) {
        self.diagnostics.push(diagnostic);
        journal.push(Undo::Diagnostic);
    }

    fn set_last_entry(&mut self, journal: &mut Journal, component: ComponentId, position: usize) {
        let prior = self.last_entry.insert(component, position);
        journal.push(Undo::LastEntry { component, prior });
    }

    fn set_tombstoned(&mut self, journal: &mut Journal, component: ComponentId, value: bool) {
        self.touch_component(component);
        let was = if value {
            !self.tombstoned.insert(component)
        } else {
            self.tombstoned.remove(&component)
        };
        journal.push(Undo::Tombstoned { component, was });
    }

    /// Removes `component` from the slot it is attached in, if any.
    fn detach(&mut self, journal: &mut Journal, component: ComponentId) {
        let Some(target) = self.attached.get(&component).cloned() else {
            return;
        };
        self.touch_component(component);
        self.touch_slot(&target);
        self.attached.remove(&component);
        let list = self
            .children
            .get_mut(&target)
            .expect("an attached component is in the children of its slot");
        let index = list
            .iter()
            .position(|id| *id == component)
            .expect("an attached component is in the children of its slot");
        list.remove(index);
        if list.is_empty() {
            self.children.remove(&target);
        }
        journal.push(Undo::Removed {
            component,
            target,
            index,
        });
    }

    fn insert_child(
        &mut self,
        journal: &mut Journal,
        component: ComponentId,
        target: &PlacementTarget,
        index: usize,
    ) {
        self.touch_component(component);
        self.touch_slot(target);
        self.children
            .entry(target.clone())
            .or_default()
            .insert(index, component);
        self.attached.insert(component, target.clone());
        journal.push(Undo::Inserted {
            component,
            target: target.clone(),
            index,
        });
    }

    /// Takes every child of `target`, which become Detached.
    fn take_children(&mut self, journal: &mut Journal, target: &PlacementTarget) {
        let Some(children) = self.children.get(target).cloned() else {
            return;
        };
        self.touch_slot(target);
        for child in &children {
            self.touch_component(*child);
            self.attached.remove(child);
        }
        self.children.remove(target);
        journal.push(Undo::Took {
            target: target.clone(),
            children,
        });
    }

    fn undo(&mut self, journal: &mut Journal) {
        while let Some(undo) = journal.pop() {
            match undo {
                Undo::Removed {
                    component,
                    target,
                    index,
                } => {
                    self.touch_component(component);
                    self.touch_slot(&target);
                    self.children
                        .entry(target.clone())
                        .or_default()
                        .insert(index, component);
                    self.attached.insert(component, target);
                }
                Undo::Inserted {
                    component,
                    target,
                    index,
                } => {
                    self.touch_component(component);
                    self.touch_slot(&target);
                    self.attached.remove(&component);
                    let list = self
                        .children
                        .get_mut(&target)
                        .expect("an inserted child is in its slot");
                    debug_assert_eq!(list[index], component);
                    list.remove(index);
                    if list.is_empty() {
                        self.children.remove(&target);
                    }
                }
                Undo::Took { target, children } => {
                    self.touch_slot(&target);
                    for child in &children {
                        self.touch_component(*child);
                        self.attached.insert(*child, target.clone());
                    }
                    self.children.insert(target, children);
                }
                Undo::Tombstoned { component, was } => {
                    self.touch_component(component);
                    if was {
                        self.tombstoned.insert(component);
                    } else {
                        self.tombstoned.remove(&component);
                    }
                }
                Undo::EverTombstoned(component) => {
                    self.ever_tombstoned.remove(&component);
                }
                Undo::EverPlaced(target, component) => {
                    self.ever_placed.remove(&(target, component));
                }
                Undo::TombstoneRecord { component, prior } => match prior {
                    Some(record) => {
                        self.tombstones.insert(component, record);
                    }
                    None => {
                        self.tombstones.remove(&component);
                    }
                },
                Undo::LastEntry { component, prior } => match prior {
                    Some(position) => {
                        self.last_entry.insert(component, position);
                    }
                    None => {
                        self.last_entry.remove(&component);
                    }
                },
                Undo::Diagnostic => {
                    self.diagnostics.pop();
                }
            }
        }
    }

    // ---- queries ----------------------------------------------------------------------------

    fn lifecycle(&self, component: ComponentId) -> ComponentLifecycleState {
        if self.tombstoned.contains(&component) {
            return ComponentLifecycleState::Tombstoned;
        }
        match self.attached.get(&component) {
            Some(target) => {
                let index = self
                    .children
                    .get(target)
                    .and_then(|list| list.iter().position(|id| *id == component))
                    .expect("an attached component is in the children of its slot");
                ComponentLifecycleState::Attached {
                    target: target.clone(),
                    index: index as u32,
                }
            }
            None => ComponentLifecycleState::Detached,
        }
    }

    /// The slots of `parent` that have children, in slot-name order: the static slots and the
    /// members of every slot family alike (ADR-0023 rule F4).
    fn slots_of(&self, parent: ComponentId) -> Vec<PlacementTarget> {
        let start = PlacementTarget::ComponentSlot {
            parent,
            slot: String::new(),
        };
        self.children
            .range((Bound::Included(start), Bound::Unbounded))
            .map(|(target, _)| target)
            .take_while(|target| {
                matches!(target, PlacementTarget::ComponentSlot { parent: owner, .. } if *owner == parent)
            })
            .cloned()
            .collect()
    }

    /// The attached descendants of `root` in pre-order (a component, then its slots in order, each
    /// child followed by its own descendants), with the slot and sibling order of each.
    fn cascade_of(&self, root: ComponentId) -> (Vec<Cascaded>, Vec<Group>) {
        enum Work {
            Enter(ComponentId),
            Emit(ComponentId, usize),
        }
        let mut cascade = Vec::new();
        let mut groups: Vec<Group> = Vec::new();
        let mut stack = vec![Work::Enter(root)];
        while let Some(work) = stack.pop() {
            match work {
                Work::Emit(id, group) => cascade.push(Cascaded { id, group }),
                Work::Enter(parent) => {
                    let mut items = Vec::new();
                    for slot in self.slots_of(parent) {
                        let children = self.children[&slot].clone();
                        let group = groups.len();
                        for child in &children {
                            items.push(Work::Emit(*child, group));
                            items.push(Work::Enter(*child));
                        }
                        groups.push(Group { slot, children });
                    }
                    stack.extend(items.into_iter().rev());
                }
            }
        }
        (cascade, groups)
    }
}

/// Whether removing `component` from the slot it is in, for `new_target`, would leave that slot
/// under its minimum (ADR-0018 section 3).
fn leaving_violates_minimum(
    state: &State,
    env: &dyn PlacementEnv,
    component: ComponentId,
    new_target: Option<&PlacementTarget>,
) -> Result<bool> {
    let Some(previous) = state.attached.get(&component) else {
        return Ok(false);
    };
    if new_target == Some(previous) {
        return Ok(false);
    }
    if let PlacementTarget::ComponentSlot { parent, slot } = previous {
        if let Some(owner) = env.component(*parent)? {
            if let Some(spec) = owner.definition.slot(slot) {
                if spec.min > 0 {
                    let length = state.children.get(previous).map_or(0, Vec::len) as u64;
                    if length <= spec.min {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

/// The slot rules of a slot of `parent`: its static slot, or the family that the name belongs to
/// and the key component named by the digits.
struct SlotRules<'a> {
    allowed: &'a [ComponentDefinitionKey],
    max: Option<u64>,
    /// The family key and the rule that names where it must be attached (rule F2).
    family: Option<(ComponentId, &'a super::SlotFamilyRule)>,
}

fn slot_rules<'a>(definition: &'a ComponentDefinition, slot: &str) -> Option<SlotRules<'a>> {
    if let Some(spec) = definition.slot(slot) {
        return Some(SlotRules {
            allowed: &spec.allowed_definitions,
            max: spec.max,
            family: None,
        });
    }
    definition
        .family_of(slot)
        .map(|(spec, rule, key)| SlotRules {
            allowed: &spec.allowed_definitions,
            max: spec.max,
            family: Some((key, rule)),
        })
}

/// Rule F2 (ADR-0023): the key component exists, has the key definition, has its 129 in the causal
/// past of the placement (rule O4), and is attached in the key slot of the owner's parent.
fn family_key_is_live(
    state: &State,
    env: &dyn PlacementEnv,
    precedes: &mut Precedes<'_>,
    operation: OperationId,
    owner: ComponentId,
    key: ComponentId,
    rule: &super::SlotFamilyRule,
) -> Result<bool> {
    let Some(placed) = env.component(key)? else {
        return Ok(false);
    };
    if placed.definition.key() != &rule.key_definition || !precedes(placed.created_by, operation)? {
        return Ok(false);
    }
    let Some(PlacementTarget::ComponentSlot {
        parent: owners_parent,
        ..
    }) = state.attached.get(&owner)
    else {
        return Ok(false);
    };
    Ok(state.attached.get(&key)
        == Some(&PlacementTarget::ComponentSlot {
            parent: *owners_parent,
            slot: rule.key_slot.clone(),
        }))
}

/// Applies one entry at `position` to the state, journaling every mutation. Returns the reason when
/// the entry was skipped. The rules are those of ADR-0022 8.2 and 8.3 and ADR-0023 F1 to F4, in
/// the order recorded in the brief (RM4.6 P2 failure list, R3).
fn step(
    state: &mut State,
    journal: &mut Journal,
    position: usize,
    entry: &PlacementLogEntry,
    env: &dyn PlacementEnv,
    precedes: &mut Precedes<'_>,
) -> Result<Option<Reason>> {
    let component = entry.component_id;
    state.set_last_entry(journal, component, position);
    let Some(placed) = env.component(component)? else {
        return Err(Error::InvalidPlacement.into());
    };

    match &entry.action {
        PlacementAction::Tombstone | PlacementAction::Detach => {
            let tombstone = matches!(entry.action, PlacementAction::Tombstone);
            if state.tombstoned.contains(&component) {
                skip(state, journal, entry, Reason::InvalidLifecycleTransition);
                return Ok(Some(Reason::InvalidLifecycleTransition));
            }
            if leaving_violates_minimum(state, env, component, None)? {
                skip(state, journal, entry, Reason::SlotConstraintViolation);
                return Ok(Some(Reason::SlotConstraintViolation));
            }
            state.detach(journal, component);
            let (cascade, groups) = state.cascade_of(component);
            for group in &groups {
                state.take_children(journal, &group.slot);
            }
            if tombstone {
                state.set_tombstoned(journal, component, true);
                if state.ever_tombstoned.insert(component) {
                    journal.push(Undo::EverTombstoned(component));
                }
                let prior = state.tombstones.insert(
                    component,
                    Arc::new(TombstoneRecord {
                        position,
                        cascade,
                        groups,
                    }),
                );
                journal.push(Undo::TombstoneRecord { component, prior });
            }
            Ok(None)
        }
        PlacementAction::Attach {
            target,
            before,
            after,
        }
        | PlacementAction::Move {
            target,
            before,
            after,
        }
        | PlacementAction::Restore {
            target,
            before,
            after,
        } => {
            let is_restore = matches!(entry.action, PlacementAction::Restore { .. });
            let invalid_lifecycle = if is_restore {
                !state.tombstoned.contains(&component)
                    && !state.ever_tombstoned.contains(&component)
            } else {
                state.tombstoned.contains(&component)
            };
            if invalid_lifecycle {
                skip(state, journal, entry, Reason::InvalidLifecycleTransition);
                return Ok(Some(Reason::InvalidLifecycleTransition));
            }

            // The target: a slot of a parent, or the scope root.
            let refusal = match target {
                PlacementTarget::ScopeRoot => {
                    (!placed.definition.root_placeable()).then_some(Reason::SlotConstraintViolation)
                }
                PlacementTarget::ComponentSlot { parent, slot } => {
                    check_slot_target(state, env, precedes, entry, &placed, *parent, slot, target)?
                }
            };
            if let Some(reason) = refusal {
                skip(state, journal, entry, reason);
                return Ok(Some(reason));
            }
            if leaving_violates_minimum(state, env, component, Some(target))? {
                skip(state, journal, entry, Reason::SlotConstraintViolation);
                return Ok(Some(Reason::SlotConstraintViolation));
            }

            // Rows 2 to 5 of the table of ADR-0022 decision 8.2.
            let names = |block: &BlockRef| match block {
                BlockRef::Component(id) => Some(*id),
                BlockRef::Start | BlockRef::End => None,
            };
            let inverted_edges = *before == BlockRef::End && *after == BlockRef::Start;
            let same_component = names(before).is_some() && names(before) == names(after);
            let names_itself = names(before) == Some(component) || names(after) == Some(component);
            let never_placed = [before, after]
                .into_iter()
                .filter_map(names)
                .any(|anchor| !state.ever_placed.contains(&(target.clone(), anchor)));
            if inverted_edges || same_component || names_itself || never_placed {
                skip(state, journal, entry, Reason::InvalidAnchorOrder);
                return Ok(Some(Reason::InvalidAnchorOrder));
            }

            // Rows 6 to 9: the position among the siblings that are not the component itself.
            let siblings: Vec<ComponentId> = state
                .children
                .get(target)
                .into_iter()
                .flatten()
                .copied()
                .filter(|id| *id != component)
                .collect();
            let find = |id: ComponentId| siblings.iter().position(|sibling| *sibling == id);
            let left = match before {
                BlockRef::Start => Some(0usize),
                BlockRef::Component(id) => find(*id).map(|index| index + 1),
                BlockRef::End => None,
            };
            let right = match after {
                BlockRef::End => Some(siblings.len() + 1),
                BlockRef::Component(id) => find(*id).map(|index| index + 1),
                BlockRef::Start => None,
            };
            let index = match (left, right) {
                (Some(left), Some(right)) if left < right => right - 1,
                (Some(left), _) => left,
                (None, Some(right)) => right - 1,
                (None, None) => siblings.len(),
            };

            state.detach(journal, component);
            if is_restore {
                state.set_tombstoned(journal, component, false);
            }
            state.insert_child(journal, component, target, index);
            if state.ever_placed.insert((target.clone(), component)) {
                journal.push(Undo::EverPlaced(target.clone(), component));
            }
            if is_restore {
                restore_cascade(state, journal, entry, env)?;
            }
            Ok(None)
        }
    }
}

/// The parent and slot checks of ADR-0018 section 3, with the slot-family rule F2 (ADR-0023). The
/// first failing check decides.
#[allow(clippy::too_many_arguments)]
fn check_slot_target(
    state: &State,
    env: &dyn PlacementEnv,
    precedes: &mut Precedes<'_>,
    entry: &PlacementLogEntry,
    placed: &PlacedComponent<'_>,
    parent: ComponentId,
    slot: &str,
    target: &PlacementTarget,
) -> Result<Option<Reason>> {
    let component = entry.component_id;
    if parent == component {
        return Ok(Some(Reason::CycleDetected));
    }
    let Some(owner) = env.component(parent)? else {
        return Ok(Some(Reason::TargetUnavailable));
    };
    if state.tombstoned.contains(&parent) {
        return Ok(Some(Reason::TargetUnavailable));
    }
    let Some(rules) = slot_rules(owner.definition, slot) else {
        return Ok(Some(Reason::SlotConstraintViolation));
    };
    if !rules.allowed.contains(placed.definition.key()) {
        return Ok(Some(Reason::SlotConstraintViolation));
    }
    // The ancestors of the parent: the component among them is a cycle, and the chain must reach
    // the scope root.
    let mut cursor = parent;
    let mut rooted = false;
    while let Some(above) = state.attached.get(&cursor) {
        match above {
            PlacementTarget::ScopeRoot => {
                rooted = true;
                break;
            }
            PlacementTarget::ComponentSlot { parent: next, .. } => {
                if *next == component {
                    return Ok(Some(Reason::CycleDetected));
                }
                cursor = *next;
            }
        }
    }
    if !rooted {
        return Ok(Some(Reason::TargetUnavailable));
    }
    if let Some((key, rule)) = rules.family {
        if !family_key_is_live(state, env, precedes, entry.operation_id, parent, key, rule)? {
            return Ok(Some(Reason::TargetUnavailable));
        }
    }
    if let Some(maximum) = rules.max {
        let already_there = state.attached.get(&component) == Some(target);
        let length = state.children.get(target).map_or(0, Vec::len) as u64;
        if !already_there && length >= maximum {
            return Ok(Some(Reason::SlotConstraintViolation));
        }
    }
    Ok(None)
}

/// ADR-0022 decision 8.3, steps 2 and 3: re-attaches the cascade set of the latest accepted
/// Tombstone of the restored component, top-down in prior order. The key-component check of rule F2
/// is not applied, because a restored slot family is restored as it was.
fn restore_cascade(
    state: &mut State,
    journal: &mut Journal,
    entry: &PlacementLogEntry,
    env: &dyn PlacementEnv,
) -> Result<()> {
    let Some(record) = state.tombstones.get(&entry.component_id).cloned() else {
        return Ok(());
    };
    for cascaded in &record.cascade {
        let descendant = cascaded.id;
        // 2.1: a descendant that is not Detached now (a concurrent restore already placed it) is
        // skipped silently.
        if state.attached.contains_key(&descendant) || state.tombstoned.contains(&descendant) {
            continue;
        }
        // 2.2: any entry for the descendant ordered after the tombstone (the owner decision).
        if state
            .last_entry
            .get(&descendant)
            .is_some_and(|last| *last > record.position)
        {
            continue;
        }
        let group = &record.groups[cascaded.group];
        let PlacementTarget::ComponentSlot { parent, slot } = &group.slot else {
            continue;
        };
        let diagnose = |state: &mut State, journal: &mut Journal, reason: Reason| {
            state.push_diagnostic(
                journal,
                PlacementDiagnostic {
                    operation_id: entry.operation_id,
                    component_id: descendant,
                    reason,
                },
            );
        };
        // 2.3: the prior parent must be Attached after its own step.
        if !state.attached.contains_key(parent) {
            diagnose(state, journal, Reason::TargetUnavailable);
            continue;
        }
        // 2.4: the slot must still allow the descendant.
        let (Some(owner), Some(child)) = (env.component(*parent)?, env.component(descendant)?)
        else {
            diagnose(state, journal, Reason::TargetUnavailable);
            continue;
        };
        let Some(rules) = slot_rules(owner.definition, slot) else {
            diagnose(state, journal, Reason::SlotConstraintViolation);
            continue;
        };
        let length = state.children.get(&group.slot).map_or(0, Vec::len) as u64;
        if !rules.allowed.contains(child.definition.key())
            || rules.max.is_some_and(|maximum| length >= maximum)
        {
            diagnose(state, journal, Reason::SlotConstraintViolation);
            continue;
        }
        // After the nearest preceding sibling of the recorded order that is attached in the slot
        // now, or at the start of the slot.
        let prior_index = group
            .children
            .iter()
            .position(|id| *id == descendant)
            .expect("a cascaded descendant is in its group");
        let index = group.children[..prior_index]
            .iter()
            .rev()
            .find(|sibling| state.attached.get(sibling) == Some(&group.slot))
            .map_or(0, |sibling| {
                state.children[&group.slot]
                    .iter()
                    .position(|id| id == sibling)
                    .expect("an attached sibling is in its slot")
                    + 1
            });
        state.insert_child(journal, descendant, &group.slot, index);
    }
    Ok(())
}

impl PlacementReducer {
    /// An empty, reduced log.
    pub(crate) fn new() -> Self {
        Self {
            log: BTreeMap::new(),
            order: Vec::new(),
            state: State::default(),
            reduced: true,
        }
    }

    /// A log that is not reduced yet: the entries as they were recorded, without an order.
    pub(crate) fn from_raw(log: BTreeMap<OperationId, Arc<PlacementLogEntry>>) -> Self {
        let reduced = log.is_empty();
        Self {
            log,
            order: Vec::new(),
            state: State::default(),
            reduced,
        }
    }

    pub(crate) fn log(&self) -> &BTreeMap<OperationId, Arc<PlacementLogEntry>> {
        &self.log
    }

    pub(crate) fn len(&self) -> usize {
        self.log.len()
    }

    /// Whether the reduction is held: false after a raw record, until `build`.
    pub(crate) fn is_reduced(&self) -> bool {
        self.reduced
    }

    /// Records an entry without reducing it. The reduction is dropped, because the entry has no
    /// place in the order yet.
    pub(crate) fn record_raw(&mut self, entry: PlacementLogEntry) {
        self.log.insert(entry.operation_id, Arc::new(entry));
        self.order.clear();
        self.state = State::default();
        self.reduced = false;
    }

    fn push_step(
        &mut self,
        entry: Arc<PlacementLogEntry>,
        env: &dyn PlacementEnv,
        precedes: &mut Precedes<'_>,
    ) -> Result<()> {
        let mut undo = Vec::new();
        let position = self.order.len();
        match step(&mut self.state, &mut undo, position, &entry, env, precedes) {
            Ok(_) => {
                self.order.push(Arc::new(Ordered { entry, undo }));
                Ok(())
            }
            Err(error) => {
                self.state.undo(&mut undo);
                Err(error)
            }
        }
    }

    /// Pops the last `count` entries of the order, undoing each, and returns them oldest first.
    fn pop_suffix(&mut self, count: usize) -> Vec<Arc<PlacementLogEntry>> {
        let mut suffix = Vec::with_capacity(count);
        for _ in 0..count {
            let ordered = self.order.pop().expect("the suffix is part of the order");
            // A clone of the reducer (a transaction overlay) may share the journal.
            let mut ordered = Arc::try_unwrap(ordered).unwrap_or_else(|shared| (*shared).clone());
            self.state.undo(&mut ordered.undo);
            suffix.push(ordered.entry);
        }
        suffix.reverse();
        suffix
    }

    /// The premise of the sink-insertion theorem for one entry: every component that the entry
    /// names, and that the document holds, has its 129 in the causal past of the entry. A violation
    /// is refused as `InvalidPlacement`.
    fn check_premise(
        entry: &PlacementLogEntry,
        env: &dyn PlacementEnv,
        precedes: &mut Precedes<'_>,
    ) -> Result<()> {
        let named = std::iter::once(entry.component_id)
            .chain(super::placement_named_components(&entry.action));
        for id in named {
            if let Some(placed) = env.component(id)? {
                if !precedes(placed.created_by, entry.operation_id)? {
                    return Err(Error::InvalidPlacement.into());
                }
            }
        }
        Ok(())
    }

    /// Finds the position of `entry` by scanning back over the entries that are not its causal
    /// predecessors, undoes the suffix after it, applies the entry, and redoes the suffix. An error
    /// leaves the reducer exactly as it was (RM4.6 P3): a staged change is undone by removing its
    /// entries, so a refused entry must not leave the suffix undone.
    fn place(
        &mut self,
        entry: Arc<PlacementLogEntry>,
        env: &dyn PlacementEnv,
        precedes: &mut Precedes<'_>,
    ) -> Result<InsertReport> {
        let count = self.order.len();
        let mut scanned = 0;
        let mut start = count;
        while start > 0 {
            scanned += 1;
            let earlier = self.order[start - 1].entry.operation_id;
            if precedes(earlier, entry.operation_id)? {
                break;
            }
            debug_assert!(
                matches!(precedes(entry.operation_id, earlier), Ok(false)),
                "sink-insertion premise: an entry held depends on the entry being inserted"
            );
            start -= 1;
        }
        let position = (start..count)
            .find(|&index| self.order[index].entry.operation_id > entry.operation_id)
            .unwrap_or(count);
        let suffix = self.pop_suffix(count - position);
        let applied = self.push_step(entry, env, precedes).and_then(|()| {
            suffix
                .iter()
                .cloned()
                .try_for_each(|redone| self.push_step(redone, env, precedes))
        });
        if let Err(error) = applied {
            // Restore the order that was held: drop what the failed attempt pushed, then redo the
            // suffix that it popped. Those entries applied in this order before, and a refusal of
            // an entry depends on the entry and the registry, not on the order, so the redo
            // cannot refuse them.
            self.pop_suffix(self.order.len() - position);
            for redone in suffix {
                self.push_step(redone, env, precedes)?;
            }
            return Err(error);
        }
        Ok(InsertReport {
            position,
            scanned,
            undone: suffix.len(),
            applied: 1 + suffix.len(),
        })
    }

    /// Inserts one entry into the total order (the incremental route). The entry must arrive after
    /// its causal predecessors (the sink-insertion theorem); a debug build asserts the premise.
    pub(crate) fn insert(
        &mut self,
        entry: PlacementLogEntry,
        env: &dyn PlacementEnv,
        precedes: &mut Precedes<'_>,
    ) -> Result<InsertReport> {
        debug_assert!(self.reduced, "an insert needs a reduced log");
        if self.log.contains_key(&entry.operation_id) {
            // The same operation again replaces the entry it recorded.
            self.remove(entry.operation_id, env, precedes)?;
        }
        #[cfg(debug_assertions)]
        for id in std::iter::once(entry.component_id)
            .chain(super::placement_named_components(&entry.action))
        {
            if let Some(placed) = env.component(id)? {
                assert!(
                    matches!(precedes(placed.created_by, entry.operation_id), Ok(true)),
                    "sink-insertion premise: the creation of a component that the entry names is \
                     not in its causal past"
                );
            }
        }
        let entry = Arc::new(entry);
        let report = self.place(entry.clone(), env, precedes)?;
        self.log.insert(entry.operation_id, entry);
        Ok(report)
    }

    /// Removes one entry (the rollback of a failed command): undoes the entries from the end down
    /// to it, drops it, and redoes the ones that followed it. `None` when no such entry is held.
    pub(crate) fn remove(
        &mut self,
        operation: OperationId,
        env: &dyn PlacementEnv,
        precedes: &mut Precedes<'_>,
    ) -> Result<Option<InsertReport>> {
        let Some(position) = self
            .order
            .iter()
            .rposition(|ordered| ordered.entry.operation_id == operation)
        else {
            self.log.remove(&operation);
            return Ok(None);
        };
        let count = self.order.len();
        let original = self.pop_suffix(count - position);
        let mut suffix = original.clone();
        let removed = suffix.remove(0);
        let redone_all = suffix
            .iter()
            .cloned()
            .try_for_each(|redone| self.push_step(redone, env, precedes));
        if let Err(error) = redone_all {
            // Put the removed entry back in its place, so a refusal leaves the reducer as it was.
            self.pop_suffix(self.order.len() - position);
            for redone in original {
                self.push_step(redone, env, precedes)?;
            }
            return Err(error);
        }
        self.log.remove(&removed.operation_id);
        Ok(Some(InsertReport {
            position,
            scanned: 0,
            undone: suffix.len() + 1,
            applied: suffix.len(),
        }))
    }

    /// Builds the reduction of the log in a linear extension of causality: the entries ordered by
    /// their rank (a causal depth that grows strictly along happens-before), inserted one by one with
    /// the routine of `insert`. `rank` is `Err` for an operation that no change covers. The
    /// premise is checked as a refusal before any entry is inserted, so untrusted input never
    /// reaches the debug assertion.
    pub(crate) fn build(
        &mut self,
        env: &dyn PlacementEnv,
        rank: &mut dyn FnMut(OperationId) -> Result<(u64, u32)>,
        precedes: &mut Precedes<'_>,
    ) -> Result<()> {
        let mut entries: Vec<((u64, u32), Arc<PlacementLogEntry>)> =
            Vec::with_capacity(self.log.len());
        for entry in self.log.values() {
            entries.push((rank(entry.operation_id)?, entry.clone()));
        }
        entries.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then(left.1.operation_id.cmp(&right.1.operation_id))
        });
        for (_, entry) in &entries {
            Self::check_premise(entry, env, precedes)?;
        }
        self.order.clear();
        self.state = State::default();
        self.reduced = true;
        for (_, entry) in entries {
            self.place(entry, env, precedes)?;
        }
        Ok(())
    }

    /// Applies the entries in the given order to a fresh reduction, without scanning: the batch
    /// reference of the differential tests, which orders the entries itself.
    #[cfg(test)]
    pub(crate) fn from_order(
        entries: impl IntoIterator<Item = PlacementLogEntry>,
        env: &dyn PlacementEnv,
    ) -> Result<Self> {
        let mut reducer = Self::new();
        let mut never = |_: OperationId, _: OperationId| -> Result<bool> { Ok(true) };
        for entry in entries {
            let entry = Arc::new(entry);
            reducer.log.insert(entry.operation_id, entry.clone());
            reducer.push_step(entry, env, &mut never)?;
        }
        Ok(reducer)
    }

    // ---- reads ------------------------------------------------------------------------------

    pub(crate) fn lifecycle(&self, component: ComponentId) -> ComponentLifecycleState {
        self.state.lifecycle(component)
    }

    /// The components that an accepted Tombstone took, as the tombstoned budget counts them
    /// (ADR-0022 decision 8.5). O(1): the set is maintained by every apply and undo.
    pub(crate) fn tombstoned_len(&self) -> usize {
        self.state.tombstoned.len()
    }

    pub(crate) fn children(&self, target: &PlacementTarget) -> &[ComponentId] {
        self.state.children.get(target).map_or(&[], Vec::as_slice)
    }

    /// The slots of `parent` that have an entry in the reduction, in slot-name order: static slots
    /// and slot family members alike.
    pub(crate) fn slots_of(&self, parent: ComponentId) -> Vec<PlacementTarget> {
        self.state.slots_of(parent)
    }

    /// The reduction for the given components: the lifecycle of each, the non-empty slots, and the
    /// diagnostics.
    pub(crate) fn outcome(
        &self,
        components: impl IntoIterator<Item = ComponentId>,
    ) -> PlacementOutcome {
        let mut lifecycles: BTreeMap<ComponentId, ComponentLifecycleState> = components
            .into_iter()
            .map(|id| {
                let state = if self.state.tombstoned.contains(&id) {
                    ComponentLifecycleState::Tombstoned
                } else {
                    ComponentLifecycleState::Detached
                };
                (id, state)
            })
            .collect();
        for (target, children) in &self.state.children {
            for (index, id) in children.iter().enumerate() {
                lifecycles.insert(
                    *id,
                    ComponentLifecycleState::Attached {
                        target: target.clone(),
                        index: index as u32,
                    },
                );
            }
        }
        PlacementOutcome {
            lifecycles,
            slot_children: self.state.children.clone(),
            diagnostics: self.state.diagnostics.clone(),
        }
    }

    /// Why an entry of `action` for `component` would be skipped if it followed every entry held,
    /// or `None` when it would apply. The entry is applied to the live state through a scratch
    /// journal and undone, so local validation and the reducer share their rules (BK14) and no state
    /// is copied (RM4.6 P3).
    pub(crate) fn would_skip(
        &mut self,
        component: ComponentId,
        action: &PlacementAction,
        env: &dyn PlacementEnv,
        precedes: &mut Precedes<'_>,
    ) -> Result<Option<Reason>> {
        let tracker = self.state.tracker.take();
        let actor = collab_types::ActorId::from_bytes([0xff; 16]);
        let entry = PlacementLogEntry {
            operation_id: OperationId::new(actor, u64::MAX, 0)?,
            component_id: component,
            action: action.clone(),
        };
        let mut journal = Vec::new();
        let outcome = step(
            &mut self.state,
            &mut journal,
            self.order.len(),
            &entry,
            env,
            precedes,
        );
        self.state.undo(&mut journal);
        self.state.tracker = tracker;
        outcome
    }

    /// The reading of `would_skip` for a reducer that another owner holds (a snapshot handle): the
    /// state is cloned and the entry applied to the clone, so the shared reducer is not written.
    pub(crate) fn would_skip_shared(
        &self,
        component: ComponentId,
        action: &PlacementAction,
        env: &dyn PlacementEnv,
        precedes: &mut Precedes<'_>,
    ) -> Result<Option<Reason>> {
        let mut scratch = self.state.clone();
        scratch.tracker = None;
        let actor = collab_types::ActorId::from_bytes([0xff; 16]);
        let entry = PlacementLogEntry {
            operation_id: OperationId::new(actor, u64::MAX, 0)?,
            component_id: component,
            action: action.clone(),
        };
        step(
            &mut scratch,
            &mut Vec::new(),
            self.order.len(),
            &entry,
            env,
            precedes,
        )
    }

    // ---- patch deltas -----------------------------------------------------------------------

    /// Starts recording the components and slots that the next inserts touch.
    pub(crate) fn begin_delta(&mut self) {
        self.state.tracker = Some(Tracker::default());
    }

    /// Stops recording and returns what was touched, with its state before and after.
    pub(crate) fn take_delta(&mut self) -> PlacementDelta {
        let Some(tracker) = self.state.tracker.take() else {
            return PlacementDelta::default();
        };
        let slot_index = |slots: &BTreeMap<PlacementTarget, Vec<ComponentId>>,
                          target: &PlacementTarget,
                          component: ComponentId| {
            slots
                .get(target)
                .and_then(|list| list.iter().position(|id| *id == component))
        };
        let mut delta = PlacementDelta::default();
        for (component, (target, tombstoned)) in &tracker.components {
            let before = if *tombstoned {
                ComponentLifecycleState::Tombstoned
            } else {
                match target {
                    Some(target) => ComponentLifecycleState::Attached {
                        target: target.clone(),
                        index: slot_index(&tracker.slots, target, *component)
                            .expect("a touched attached component's slot was touched first")
                            as u32,
                    },
                    None => ComponentLifecycleState::Detached,
                }
            };
            delta.before.insert(*component, before);
            delta
                .after
                .insert(*component, self.state.lifecycle(*component));
        }
        for (target, before) in tracker.slots {
            delta.slots_after.insert(
                target.clone(),
                self.state
                    .children
                    .get(&target)
                    .cloned()
                    .unwrap_or_default(),
            );
            delta.slots_before.insert(target, before);
        }
        delta
    }
}

#[cfg(test)]
mod tests;
