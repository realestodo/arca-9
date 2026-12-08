//! Patch computation and materialized diffs (RM4.2 item 1 split; ADR-0022 decision 9, RM4.5 R3).
//!
//! The text and comment patches of a local command are computed before its apply, from the
//! command (their ranges are exact). Every component-layer patch is a difference of states: the
//! generic components that the operations touched, the visible cells of the dataset rows that they
//! write, the placement states of the reducer, and the registry. The local, scoped remote, and
//! rebuild paths all call the same functions, so they report the same list for the same change.
//!
//! Within one list the order is: text patches, comment patches, `ComponentChanged` by component
//! identity, `DerivedChanged` by component identity, placement patches by component identity, and
//! `RegistryChanged`.

use super::*;
use crate::affected::{
    registry_hashes, text_fingerprint, AffectedBefore, AffectedKeys, ComponentBefore,
};
use crate::causal::GraphCausalContext;
use crate::overlay::{MaterializedCowReads, MaterializedRefs};
use crate::views::{chart_fields_are_valid, chart_point, chart_points, row_cells, RowCells};
use collab_snapshot::kernel::{
    dataset_cell_key, parse_dataset_cell_key, ComponentKernelMetadata, ComponentState,
    DerivedViewKind, GenericComponent, GenericFieldState, PlacementDelta, DATASET_CELLS,
};
use collab_text::MarkRecord;
use collab_types::inline_catalog::INLINE_SCALAR;

/// The placement change of an apply, from which the placement patches follow (ADR-0022 rule P-I):
/// the full states of the reducer on each side (the rebuild path, and the tests that compare it with
/// the scoped path), or the delta that the reducer recorded, which holds the components and slots
/// that the apply touched with their state before the first touch and after the last. A cascaded or
/// restored descendant is a touched component, so it has its own entry in either form.
#[derive(Clone, Copy)]
pub(crate) enum PlacementChange<'a> {
    States(&'a ComponentState, &'a ComponentState),
    Delta(&'a PlacementDelta),
}

/// The text and comment patches of a command, computed before its apply. `creating` is the
/// OperationId of the command's first operation, which names the thread of a `CreateTextComment`
/// (ADR-0022 decision 2.1). A command of the component layer (blocks, datasets, views, placement,
/// registry, and the generic writes) has no patch here: its patches are the difference of states
/// that `component_patches` computes after the apply.
pub(crate) fn patches_for_command(
    command: &Command,
    reads: MaterializedCowReads<'_>,
    creating: OperationId,
) -> Result<Vec<Patch>> {
    if let Command::AnchoredText(anchored) = command {
        return patches_for_command(&resolve_anchored_command(anchored, reads)?, reads, creating);
    }
    let texts = reads.texts;
    match command {
        Command::AnchoredText(_) => unreachable!("anchored command resolved above"),
        Command::InsertText {
            text_id,
            scalar_index,
            text,
        } => {
            let start = texts
                .get(text_id)
                .ok_or(CollabError::InvalidRange)?
                .offset_from_scalar_index(IndexUnit::Utf16CodeUnit, *scalar_index)?;
            Ok(vec![Patch::TextInserted {
                text_id: *text_id,
                range: Utf16Range::new(start, text.encode_utf16().count()),
                text: text.clone(),
            }])
        }
        // An inline atom becomes visible: the ordinary insertion of its one scalar, then the
        // report of the atom at the same UTF-16 position (ADR-0024 decision 1, rule I9).
        Command::InsertInline {
            text_id,
            scalar_index,
            ..
        } => {
            let start = texts
                .get(text_id)
                .ok_or(CollabError::InvalidRange)?
                .offset_from_scalar_index(IndexUnit::Utf16CodeUnit, *scalar_index)?;
            Ok(vec![
                Patch::TextInserted {
                    text_id: *text_id,
                    range: Utf16Range::new(start, INLINE_SCALAR.len_utf16()),
                    text: INLINE_SCALAR.to_string(),
                },
                Patch::InlineChanged {
                    text_id: *text_id,
                    range: Utf16Range::new(start, 1),
                },
            ])
        }
        Command::DeleteText {
            text_id,
            start_scalar,
            end_scalar,
        } => {
            let state = texts.get(text_id).ok_or(CollabError::InvalidRange)?;
            let start = state.offset_from_scalar_index(IndexUnit::Utf16CodeUnit, *start_scalar)?;
            let end = state.offset_from_scalar_index(IndexUnit::Utf16CodeUnit, *end_scalar)?;
            // The inline atoms inside the range become hidden: each is reported, in the
            // coordinates before the removal, before the one deletion that removes it.
            let mut patches = hidden_inline_patches(state, *text_id, *start_scalar..*end_scalar);
            patches.push(Patch::TextDeleted {
                text_id: *text_id,
                range: Utf16Range::new(start, end - start),
            });
            Ok(patches)
        }
        // A mark command reports a winner change, which is a difference of states: its patches are
        // computed after the apply (`mark_patches`), from the text before and after.
        Command::SetMark { .. } | Command::ClearMark { .. } => Ok(Vec::new()),
        Command::CreateTextComment { .. } => Ok(vec![Patch::CommentChanged {
            comment_id: collab_history::comment_id_for_create(creating)?,
        }]),
        Command::AppendComment { comment_id, .. }
        | Command::SetCommentStatus { comment_id, .. } => Ok(vec![Patch::CommentChanged {
            comment_id: *comment_id,
        }]),
        Command::CreateRootText
        | Command::CreateComponent { .. }
        | Command::SetField { .. }
        | Command::AppendRegistryDefinitions { .. }
        | Command::AttachComponent { .. }
        | Command::MoveComponent { .. }
        | Command::DetachComponent { .. }
        | Command::TombstoneComponent { .. }
        | Command::RestoreComponent { .. }
        | Command::SetScopePolicy(_) => Ok(Vec::new()),
    }
}

/// Whether a command is of the component layer: its patches follow from the applied state, so the
/// single-command fast path (which computes patches before the apply) does not serve it.
pub(crate) fn is_component_command(command: &Command) -> bool {
    !matches!(
        command,
        Command::AnchoredText(_)
            | Command::InsertText { .. }
            | Command::InsertInline { .. }
            | Command::DeleteText { .. }
            | Command::SetMark { .. }
            | Command::ClearMark { .. }
            | Command::CreateTextComment { .. }
            | Command::AppendComment { .. }
            | Command::SetCommentStatus { .. }
            | Command::CreateRootText
    )
}

/// The visible field changes of one generic component (ADR-0022 decision 9, rule P-C). A component
/// that did not exist before has no visible field, so every field and key that it holds visibly is
/// reported. A hidden candidate change (rule R6) changes no visible value, so it reports nothing.
pub(crate) fn generic_field_paths(
    before: Option<&GenericComponent>,
    after: Option<&GenericComponent>,
) -> Vec<(String, Option<String>)> {
    let Some(after) = after else {
        return Vec::new();
    };
    let mut field_paths = Vec::new();
    let names: BTreeSet<&String> = before
        .map(|component| component.fields().keys())
        .into_iter()
        .flatten()
        .chain(after.fields().keys())
        .collect();
    for name in names {
        if before.and_then(|component| component.visible_value(name)) != after.visible_value(name) {
            field_paths.push((name.clone(), None));
        }
        let keys: BTreeSet<&String> = [before, Some(after)]
            .into_iter()
            .flatten()
            .flat_map(|component| match component.fields().get(name) {
                Some(GenericFieldState::Map(entries)) => entries.keys().collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect();
        for key in keys {
            if before.and_then(|component| component.visible_map_value(name, key))
                != after.visible_map_value(name, key)
            {
                field_paths.push((name.clone(), Some(key.clone())));
            }
        }
    }
    field_paths
}

/// The cell keys of one dataset row whose visible value changed, and (as a side effect) the
/// derived views that the row write changed (ADR-0022 rule P-D and ADR-0023 rule V3): every table
/// over the dataset, and a chart whose own point for the row changed.
fn row_changes(
    kernel: &ComponentKernelMetadata,
    dataset_id: ComponentId,
    row_id: &str,
    before: &RowCells,
    derived: &mut BTreeSet<ComponentId>,
) -> Vec<String> {
    let after = row_cells(kernel, dataset_id, row_id);
    if &after == before || kernel.dataset(dataset_id).is_none() {
        return Vec::new();
    }
    let fields: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let keys = fields
        .into_iter()
        .filter(|field| before.get(*field) != after.get(*field))
        .filter_map(|field| dataset_cell_key(row_id, field).ok())
        .collect();
    for view in kernel.derived_views_over(dataset_id) {
        match &view.kind {
            DerivedViewKind::Table => {
                derived.insert(view.component_id);
            }
            DerivedViewKind::Chart {
                label_field,
                value_field,
            } => {
                let valid = kernel.dataset(dataset_id).is_some_and(|dataset| {
                    chart_fields_are_valid(&dataset, label_field, value_field)
                });
                if valid
                    && chart_point(row_id, before, label_field, value_field)
                        != chart_point(row_id, &after, label_field, value_field)
                {
                    derived.insert(view.component_id);
                }
            }
        }
    }
    keys
}

/// The row of a dataset cell write, when `field` and `key` name a cell key.
pub(crate) fn cell_row(field: &str, key: Option<&str>) -> Option<String> {
    if field != DATASET_CELLS {
        return None;
    }
    parse_dataset_cell_key(key?).ok().map(|(row, _)| row)
}

fn collect_component_patches(
    changed: BTreeMap<ComponentId, BTreeSet<(String, Option<String>)>>,
    derived: BTreeSet<ComponentId>,
    placement: Option<PlacementChange<'_>>,
    placed: &BTreeSet<ComponentId>,
    registry_added: Vec<[u8; 32]>,
) -> Vec<Patch> {
    let mut patches = Vec::new();
    patches.extend(
        changed
            .into_iter()
            .map(|(component_id, paths)| Patch::ComponentChanged {
                component_id,
                field_paths: paths.into_iter().collect(),
            }),
    );
    patches.extend(
        derived
            .into_iter()
            .map(|component_id| Patch::DerivedChanged { component_id }),
    );
    if let Some(change) = placement {
        patches.extend(placement_patches(change, placed));
    }
    if !registry_added.is_empty() {
        patches.push(Patch::RegistryChanged {
            definition_hashes: registry_added,
        });
    }
    patches
}

/// The component-layer patches of an apply, scoped to what the operations touched (see the module
/// documentation for the order). `placement` is the placement state before and after the apply,
/// derived by the caller when an operation 128 is present.
pub(crate) fn component_patches(
    before: &ComponentBefore,
    kernel: &ComponentKernelMetadata,
    placement: Option<PlacementChange<'_>>,
) -> Vec<Patch> {
    let mut changed: BTreeMap<ComponentId, BTreeSet<(String, Option<String>)>> = BTreeMap::new();
    let mut derived = BTreeSet::new();
    for (component_id, captured) in &before.generic {
        let paths = generic_field_paths(captured.as_ref(), kernel.generic_component(*component_id));
        if !paths.is_empty() {
            changed.entry(*component_id).or_default().extend(paths);
        }
    }
    for ((dataset_id, row_id), cells) in &before.rows {
        for key in row_changes(kernel, *dataset_id, row_id, cells, &mut derived) {
            changed
                .entry(*dataset_id)
                .or_default()
                .insert((DATASET_CELLS.to_owned(), Some(key)));
        }
    }
    // A view that the apply created has a projection that did not exist before.
    for component_id in &before.created {
        if kernel.derived_view(*component_id).is_some() {
            derived.insert(*component_id);
        }
    }
    let registry_added = before
        .registry
        .as_ref()
        .map(|hashes| {
            registry_hashes(kernel)
                .difference(hashes)
                .copied()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    collect_component_patches(changed, derived, placement, &before.placed, registry_added)
}

/// The component-layer patches of a change of unknown extent (a rebuild after a quarantine): the
/// difference of every generic component, derived view, and registry hash between two kernels.
pub(crate) fn full_component_patches(
    before: &ComponentKernelMetadata,
    after: &ComponentKernelMetadata,
    placement: Option<(&ComponentState, &ComponentState)>,
) -> Vec<Patch> {
    let ids: BTreeSet<ComponentId> = before
        .generic_components()
        .chain(after.generic_components())
        .map(GenericComponent::component_id)
        .collect();
    let mut changed: BTreeMap<ComponentId, BTreeSet<(String, Option<String>)>> = BTreeMap::new();
    for component_id in &ids {
        let paths = generic_field_paths(
            before.generic_component(*component_id),
            after.generic_component(*component_id),
        );
        if !paths.is_empty() {
            changed.entry(*component_id).or_default().extend(paths);
        }
    }
    let mut derived = BTreeSet::new();
    for component_id in &ids {
        let left = before.derived_view(*component_id);
        let right = after.derived_view(*component_id);
        match (&left, &right) {
            (None, None) => {}
            (Some(old), Some(new)) if old == new => match &new.kind {
                // The view is unchanged, so its projection follows its source.
                DerivedViewKind::Table => {
                    if changed.contains_key(&new.dataset_id) {
                        derived.insert(*component_id);
                    }
                }
                DerivedViewKind::Chart { .. } => {
                    if chart_points(before, old) != chart_points(after, new) {
                        derived.insert(*component_id);
                    }
                }
            },
            // The view was created, removed, or redefined.
            _ => {
                derived.insert(*component_id);
            }
        }
    }
    let before_hashes = registry_hashes(before);
    let registry_added = registry_hashes(after)
        .difference(&before_hashes)
        .copied()
        .collect();
    // The components whose placement log entries differ are the ones that the change named, which
    // is what the scoped diff reads from the operations (see `ComponentBefore::placed`).
    let before_log = before.explicit_placement_log();
    let after_log = after.explicit_placement_log();
    let placed: BTreeSet<ComponentId> = before_log
        .iter()
        .filter(|(id, _)| !after_log.contains_key(*id))
        .chain(
            after_log
                .iter()
                .filter(|(id, _)| !before_log.contains_key(*id)),
        )
        .map(|(_, entry)| entry.component_id)
        .collect();
    collect_component_patches(
        changed,
        derived,
        placement.map(|(before, after)| PlacementChange::States(before, after)),
        &placed,
        registry_added,
    )
}

/// The indices of the elements of a permutation that a reorder moved: everything outside a
/// maximum-weight increasing subsequence of `positions`, where an element keeps weight 2 unless it
/// is `hinted` (an operation named it, so it is the likelier mover) and then weight 1. Ties break
/// toward the lower index, so the result is deterministic. O(n log n) with a Fenwick tree.
fn moved_in_sequence(positions: &[usize], hinted: &[bool]) -> BTreeSet<usize> {
    let count = positions.len();
    // best[p]: the best (weight, lowest index) of an increasing subsequence that ends at a position
    // of at most p, as a Fenwick tree for prefix maxima.
    let mut tree: Vec<Option<(u64, std::cmp::Reverse<usize>)>> = vec![None; count + 1];
    let mut weight = vec![0u64; count];
    let mut parent: Vec<Option<usize>> = vec![None; count];
    let better =
        |left: Option<(u64, std::cmp::Reverse<usize>)>,
         right: Option<(u64, std::cmp::Reverse<usize>)>| match (left, right) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, None) => a,
            (None, b) => b,
        };
    let mut overall: Option<(u64, std::cmp::Reverse<usize>)> = None;
    for (index, position) in positions.iter().enumerate() {
        // Prefix maximum over the positions below this one (positions are 0-based; the tree is
        // 1-based, so the prefix [0, position) is the tree prefix `position`).
        let mut best = None;
        let mut node = *position;
        while node > 0 {
            best = better(best, tree[node]);
            node -= node & node.wrapping_neg();
        }
        let own = if hinted[index] { 1 } else { 2 };
        weight[index] = own + best.map_or(0, |(total, _)| total);
        parent[index] = best.map(|(_, std::cmp::Reverse(previous))| previous);
        let entry = Some((weight[index], std::cmp::Reverse(index)));
        let mut node = *position + 1;
        while node <= count {
            tree[node] = better(tree[node], entry);
            node += node & node.wrapping_neg();
        }
        overall = better(overall, entry);
    }
    let mut stable = BTreeSet::new();
    let mut cursor = overall.map(|(_, std::cmp::Reverse(index))| index);
    while let Some(index) = cursor {
        stable.insert(index);
        cursor = parent[index];
    }
    (0..count).filter(|index| !stable.contains(index)).collect()
}

/// The placement patches between two states of the reducer (ADR-0022 decision 9, rule P-I): one
/// patch for each component whose own placement changed, by component identity. A component that
/// only shifts because a sibling was inserted or removed gets no patch (indices are positional).
/// A cascaded descendant is a component whose state changed, so it gets its own patch. `placed` is
/// the set of components that the applied operations name: when a reorder cannot say which sibling
/// moved, the operations decide.
pub(crate) fn placement_patches(
    change: PlacementChange<'_>,
    placed: &BTreeSet<ComponentId>,
) -> Vec<Patch> {
    // The two sides: the slots that have children and the lifecycle of each component. A delta
    // lists only what the apply touched, which is every component whose own state changed and
    // every slot whose order changed (a component that only shifts is in neither).
    let (before_slots, after_slots, before_states, after_states, touched) = match change {
        PlacementChange::States(before, after) => (
            before.all_slot_children(),
            after.all_slot_children(),
            before.lifecycles(),
            after.lifecycles(),
            None,
        ),
        PlacementChange::Delta(delta) => (
            &delta.slots_before,
            &delta.slots_after,
            &delta.before,
            &delta.after,
            Some(&delta.before),
        ),
    };
    let children = |slots: &'_ BTreeMap<PlacementTarget, Vec<ComponentId>>,
                    target: &PlacementTarget|
     -> Vec<ComponentId> { slots.get(target).cloned().unwrap_or_default() };
    // Components that kept their slot but changed their order against the siblings that also kept
    // it. On the O(k log n) fast path, `delta.reordered` already holds any proven single-mover
    // reorder and `before_slots`/`after_slots` remain empty so the `moved_in_sequence` loop below
    // runs zero iterations.
    let mut reordered: BTreeSet<ComponentId> = match change {
        PlacementChange::States(_, _) => BTreeSet::new(),
        PlacementChange::Delta(delta) => delta.reordered.clone(),
    };
    let targets: BTreeSet<&PlacementTarget> =
        before_slots.keys().chain(after_slots.keys()).collect();
    for target in targets {
        let after_children = children(after_slots, target);
        let new_positions: BTreeMap<ComponentId, usize> = after_children
            .iter()
            .enumerate()
            .map(|(position, component_id)| (*component_id, position))
            .collect();
        let before_children = children(before_slots, target);
        let common: Vec<(ComponentId, usize)> = before_children
            .iter()
            .filter_map(|component_id| {
                new_positions
                    .get(component_id)
                    .map(|position| (*component_id, *position))
            })
            .collect();
        let positions: Vec<usize> = common.iter().map(|(_, position)| *position).collect();
        if positions.windows(2).all(|pair| pair[0] < pair[1]) {
            continue;
        }
        // Rank the new positions among the common elements, so the permutation is 0..n.
        let mut ranked: Vec<usize> = positions.clone();
        ranked.sort_unstable();
        let permutation: Vec<usize> = positions
            .iter()
            .map(|position| {
                ranked
                    .binary_search(position)
                    .expect("a position of the list")
            })
            .collect();
        // The operations name the likelier movers; a delta knows the components that were touched.
        let hinted: Vec<bool> = common
            .iter()
            .map(|(component_id, _)| {
                placed.contains(component_id)
                    || touched.is_some_and(|touched| touched.contains_key(component_id))
            })
            .collect();
        for index in moved_in_sequence(&permutation, &hinted) {
            reordered.insert(common[index].0);
        }
    }
    let ids: BTreeSet<ComponentId> = before_states
        .keys()
        .chain(after_states.keys())
        .copied()
        .collect();
    let mut patches = Vec::new();
    for component_id in ids {
        use ComponentLifecycleState as State;
        let old = before_states.get(&component_id);
        let Some(new) = after_states.get(&component_id) else {
            continue;
        };
        let patch = match (old, new) {
            (
                None | Some(State::Detached) | Some(State::Tombstoned),
                State::Attached { target, index },
            ) => Some(Patch::ComponentInserted {
                component_id,
                parent: target.clone(),
                index: *index,
            }),
            (Some(State::Attached { target, index }), State::Detached) => {
                Some(Patch::ComponentRemoved {
                    component_id,
                    old_target: Some(target.clone()),
                    old_index: Some(*index),
                    new_state: RemovedState::Detached,
                })
            }
            (Some(State::Attached { target, index }), State::Tombstoned) => {
                Some(Patch::ComponentRemoved {
                    component_id,
                    old_target: Some(target.clone()),
                    old_index: Some(*index),
                    new_state: RemovedState::Tombstoned,
                })
            }
            (Some(State::Detached), State::Tombstoned) | (None, State::Tombstoned) => {
                Some(Patch::ComponentRemoved {
                    component_id,
                    old_target: None,
                    old_index: None,
                    new_state: RemovedState::Tombstoned,
                })
            }
            (Some(State::Tombstoned), State::Detached) => Some(Patch::ComponentRemoved {
                component_id,
                old_target: None,
                old_index: None,
                new_state: RemovedState::Detached,
            }),
            (
                Some(State::Attached {
                    target: old_target,
                    index: old_index,
                }),
                State::Attached {
                    target: new_target,
                    index: new_index,
                },
            ) if old_target != new_target || reordered.contains(&component_id) => {
                Some(Patch::ComponentMoved {
                    component_id,
                    old_target: old_target.clone(),
                    old_index: *old_index,
                    new_target: new_target.clone(),
                    new_index: *new_index,
                })
            }
            _ => None,
        };
        patches.extend(patch);
    }
    patches
}

/// The placement state of a materialized state under `graph` (the output of the placement
/// reducer).
pub(crate) fn placement_state(
    scope_id: ScopeId,
    graph: &ChangeGraph,
    refs: MaterializedRefs<'_>,
) -> Result<ComponentState> {
    refs.component_kernel.derive_state_from_graph(
        scope_id,
        graph,
        SnapshotMaterializedRefs {
            texts: refs.texts,
            comments: refs.comments,
        },
    )
}

/// Patch diff between captured pre-apply values and the live post-apply state, scoped to the
/// affected entries. Produces the same patch sequence as `diff_materialized_to_patches` because
/// unaffected entries never differ; the per-map order matches (BTreeSet iterates sorted, as the
/// full diff sorts).
pub(crate) fn diff_affected_before_to_patches(
    before: &AffectedBefore,
    after: MaterializedRefs<'_>,
    affected: &AffectedKeys,
    placement: Option<PlacementChange<'_>>,
    causal: &impl CausalContext,
) -> Vec<Patch> {
    let mut patches = Vec::new();
    for text_id in &affected.texts {
        let Some(captured) = before.texts.get(text_id) else {
            continue;
        };
        let after_state = after.texts.get(text_id);
        let old_text = captured
            .as_ref()
            .map(|text| text.visible.as_str())
            .unwrap_or_default();
        let new_text = after_state
            .map(|state| state.visible_text())
            .unwrap_or_default();
        if old_text != new_text {
            patches.extend(visible_text_patches(
                *text_id,
                captured.as_ref().map(|text| &*text.entry),
                old_text,
                after_state.map(|state| &**state),
                &new_text,
            ));
            // The marks that the change added are reported after the text patches, in the
            // coordinates of the text after the edit (RM4.7 review fix, X5). The text before the
            // edit has other coordinates, so no winner of the old text is compared with them: the
            // range of each added mark is reported where the new text holds a value.
            if let Some(after_state) = after_state {
                let known = captured.as_ref().map_or(0, |text| text.entry.marks().len());
                let added = after_state.marks().get(known..).unwrap_or(&[]);
                patches.extend(mark_patches(None, after_state, causal, added));
            }
            continue;
        }
        // Visible text is unchanged: a winner of a mark can still have changed (ADR-0024 decision
        // 4). A text that is new, or gone, with no visible text has nothing to report. Operations
        // only ever add runs, deletion coverage, marks, and inline atoms, so the growth fingerprint
        // tells whether the text changed at all, and the marks of the apply are the ones appended
        // since.
        let (Some(captured), Some(after_state)) = (captured, after_state) else {
            continue;
        };
        if captured.fingerprint == text_fingerprint(after_state) {
            continue;
        }
        // An atom can become visible or hidden while the string stays equal (an atom replaced by a
        // typed U+FFFC in one change): the atoms that changed are reported, hidden first.
        patches.extend(inline_visibility_patches(
            *text_id,
            Some(&*captured.entry),
            Some(&**after_state),
        ));
        let new_marks = &after_state.marks()[captured.entry.marks().len()..];
        // The positions of the marks over the text move only when the atoms that show changed,
        // which needs a new run; that is checked exactly, and only then.
        let structure_changed = captured.entry.runs_len() != after_state.runs_len()
            && captured.entry.visible_atoms() != after_state.visible_atoms();
        patches.extend(mark_diff_patches(
            Some((&*captured.entry, causal)),
            (after_state, causal),
            new_marks,
            &[],
            structure_changed,
        ));
    }
    for comment_id in &affected.comments {
        let Some(captured) = before.comments.get(comment_id) else {
            continue;
        };
        if captured.as_ref() != after.comments.get(comment_id).map(|thread| &**thread) {
            patches.push(Patch::CommentChanged {
                comment_id: *comment_id,
            });
        }
    }
    patches.extend(component_patches(
        &before.component,
        after.component_kernel,
        placement,
    ));
    patches
}

/// The patches of a change of unknown extent (a rebuild after a quarantine, or a history rebuild):
/// the difference of the two materialized states. `placement` is the placement state of each
/// side, derived by the caller from its own graph.
pub(crate) fn diff_materialized_to_patches(
    before: MaterializedRefs<'_>,
    after: MaterializedRefs<'_>,
    placement: Option<(&ComponentState, &ComponentState)>,
    graphs: (&ChangeGraph, &ChangeGraph),
) -> Result<Vec<Patch>> {
    let mut patches = diff_text_maps_to_patches(before.texts, after.texts, graphs)?;
    let mut comment_ids: Vec<_> = before
        .comments
        .keys()
        .chain(after.comments.keys())
        .copied()
        .collect();
    comment_ids.sort();
    comment_ids.dedup();
    for comment_id in comment_ids {
        if before.comments.get(&comment_id) != after.comments.get(&comment_id) {
            patches.push(Patch::CommentChanged { comment_id });
        }
    }
    patches.extend(full_component_patches(
        before.component_kernel,
        after.component_kernel,
        placement,
    ));
    Ok(patches)
}

pub(crate) fn diff_text_maps_to_patches(
    before: &BTreeMap<TextId, TextEntry>,
    after: &BTreeMap<TextId, TextEntry>,
    graphs: (&ChangeGraph, &ChangeGraph),
) -> Result<Vec<Patch>> {
    // Each side resolves the winners of its marks under its own graph: a rebuild can remove marks,
    // and their causal relations are those of the graph before.
    let before_causal = GraphCausalContext::new(graphs.0);
    let after_causal = GraphCausalContext::new(graphs.1);
    let mut text_ids: Vec<_> = before.keys().chain(after.keys()).copied().collect();
    text_ids.sort();
    text_ids.dedup();

    let mut patches = Vec::new();
    for text_id in text_ids {
        let old_text = before
            .get(&text_id)
            .map(|state| state.visible_text())
            .unwrap_or_default();
        let new_text = after
            .get(&text_id)
            .map(|state| state.visible_text())
            .unwrap_or_default();
        if old_text != new_text {
            patches.extend(visible_text_patches(
                text_id,
                before.get(&text_id).map(|state| &**state),
                &old_text,
                after.get(&text_id).map(|state| &**state),
                &new_text,
            ));
            // The marks that the rebuild added are reported after the text patches, in the
            // coordinates of the text after the edit (RM4.7 review fix, X5; see
            // `diff_affected_before_to_patches`).
            if let Some(after_state) = after.get(&text_id) {
                let held: BTreeSet<OperationId> = before
                    .get(&text_id)
                    .map(|state| state.marks().iter().map(|mark| mark.operation_id).collect())
                    .unwrap_or_default();
                let added: Vec<MarkRecord> = after_state
                    .marks()
                    .iter()
                    .filter(|mark| !held.contains(&mark.operation_id))
                    .cloned()
                    .collect();
                patches.extend(mark_patches(None, after_state, &after_causal, &added));
            }
            continue;
        }

        // Visible text is unchanged; detect a mark-only (non-visible) change.
        // ProductionTextState equality compares text_id, runs, per-run deletion
        // state, and marks, which is exactly the content canonical_cbor encodes,
        // so comparing the states directly avoids materializing canonical CBOR for
        // both sides on every unchanged text.
        let (Some(before_state), Some(after_state)) = (before.get(&text_id), after.get(&text_id))
        else {
            continue;
        };
        if before_state == after_state {
            continue;
        }
        patches.extend(inline_visibility_patches(
            text_id,
            Some(&**before_state),
            Some(&**after_state),
        ));
        // A rebuild can both add and remove marks: the marks that only one side holds are the
        // changed ones (the identity of a mark is its OperationId), and the winners are compared
        // over the range of each.
        let before_ids: BTreeSet<OperationId> = before_state
            .marks()
            .iter()
            .map(|mark| mark.operation_id)
            .collect();
        let after_ids: BTreeSet<OperationId> = after_state
            .marks()
            .iter()
            .map(|mark| mark.operation_id)
            .collect();
        let added: Vec<MarkRecord> = after_state
            .marks()
            .iter()
            .filter(|mark| !before_ids.contains(&mark.operation_id))
            .cloned()
            .collect();
        let removed: Vec<MarkRecord> = before_state
            .marks()
            .iter()
            .filter(|mark| !after_ids.contains(&mark.operation_id))
            .cloned()
            .collect();
        let structure_changed = before_state.visible_atoms() != after_state.visible_atoms();
        patches.extend(mark_diff_patches(
            Some((&**before_state, &before_causal)),
            (&**after_state, &after_causal),
            &added,
            &removed,
            structure_changed,
        ));
    }
    Ok(patches)
}

/// The texts that the mark operations among `operations` write, by the handle of their entry before
/// the apply, which `mark_patches_of_appended` reads as the state before. The stores hold `Arc`
/// entries and a staged write clones the entry that it touches, so holding the handle of a mark's
/// text copies nothing; the entry of any other text is not held, so a text command costs what it did.
pub(crate) fn mark_texts_before(
    operations: &[Operation],
    find: impl Fn(&TextId) -> Option<TextEntry>,
) -> BTreeMap<TextId, TextEntry> {
    operations
        .iter()
        .filter_map(|operation| match operation {
            Operation::TextMarkSpan(mark) => Some(mark.text_id),
            _ => None,
        })
        .filter_map(|text_id| find(&text_id).map(|entry| (text_id, entry)))
        .collect()
}

/// The `MarksChanged` patches of a text over which an apply appended marks: marks are only appended,
/// so the new marks are the tail of `after` past the marks that `before` held.
pub(crate) fn mark_patches_of_appended(
    before: &ProductionTextState,
    after: &ProductionTextState,
    causal: &impl CausalContext,
) -> Vec<Patch> {
    let appended = after.marks().get(before.marks().len()..).unwrap_or(&[]);
    mark_patches(Some(before), after, causal, appended)
}

/// The `MarksChanged` patches of a text over which `new_marks` were added (ADR-0024 decision 4,
/// SPEC-005 section 13.4): for each new mark, the range of the mark in `after`, and over it the
/// winners of its key in `before` (none when the text is new) and in `after`; one patch covers the
/// smallest range of UTF-16 units where they differ, and none is emitted when they are equal. The
/// patches of one text that touch or overlap are coalesced. The caller has judged that the visible
/// text did not change; a text whose atoms changed while it shows the same string is judged over
/// every key (see `mark_diff_patches`).
pub(crate) fn mark_patches(
    before: Option<&ProductionTextState>,
    after: &ProductionTextState,
    causal: &impl CausalContext,
    new_marks: &[MarkRecord],
) -> Vec<Patch> {
    let structure_changed = before.is_some_and(|before| {
        before.runs_len() != after.runs_len() && before.visible_atoms() != after.visible_atoms()
    });
    mark_diff_patches(
        before.map(|before| (before, causal)),
        (after, causal),
        new_marks,
        &[],
        structure_changed,
    )
}

type Ranges = Vec<(usize, usize, collab_types::CanonicalValue)>;

/// The generalization of `mark_patches` that the rebuild diff needs: each side has the causal
/// context of its own graph, and a mark that only `before` holds (`removed`) is judged over its
/// range in `before`. With `structure_changed` (the atoms that show differ although the string does
/// not, so the marks that already existed may have moved) every key of either side is compared over
/// the whole text.
fn mark_diff_patches<B: CausalContext, A: CausalContext>(
    before: Option<(&ProductionTextState, &B)>,
    after: (&ProductionTextState, &A),
    added: &[MarkRecord],
    removed: &[MarkRecord],
    structure_changed: bool,
) -> Vec<Patch> {
    let (after_state, after_causal) = after;
    let len = after_state.scalar_len();
    // The projection of a key, on a side, computed once per key.
    let mut before_cache: BTreeMap<String, Ranges> = BTreeMap::new();
    let mut after_cache: BTreeMap<String, Ranges> = BTreeMap::new();
    let mut projections = |key: &str| -> (Ranges, Ranges) {
        let before_ranges = before_cache
            .entry(key.to_string())
            .or_insert_with(|| {
                before
                    .map(|(state, causal)| state.projected_mark_ranges(key, causal))
                    .unwrap_or_default()
            })
            .clone();
        let after_ranges = after_cache
            .entry(key.to_string())
            .or_insert_with(|| after_state.projected_mark_ranges(key, after_causal))
            .clone();
        (before_ranges, after_ranges)
    };

    // The scalar ranges over which a winner differs, one per judged range.
    let mut differing: Vec<(usize, usize)> = Vec::new();
    if structure_changed {
        let mut keys: BTreeSet<&str> = after_state
            .marks()
            .iter()
            .map(|mark| mark.span.key.as_str())
            .collect();
        if let Some((state, _)) = before {
            keys.extend(state.marks().iter().map(|mark| mark.span.key.as_str()));
        }
        for key in keys {
            let (before_ranges, after_ranges) = projections(key);
            differing.extend(differing_range(&before_ranges, &after_ranges, 0, len));
        }
    } else {
        for (marks, state) in [
            (added, Some(after_state)),
            (removed, before.map(|(state, _)| state)),
        ] {
            let Some(state) = state else { continue };
            for mark in marks {
                let (Ok(start), Ok(end)) = (
                    state.resolve_anchor_scalar(&mark.span.start),
                    state.resolve_anchor_scalar(&mark.span.end),
                ) else {
                    continue;
                };
                let (start, end) = (start.min(len), end.min(len));
                if start >= end {
                    continue;
                }
                let (before_ranges, after_ranges) = projections(&mark.span.key);
                differing.extend(differing_range(&before_ranges, &after_ranges, start, end));
            }
        }
    }

    // Coalesce the ranges that overlap or touch, then convert to UTF-16 units.
    differing.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in differing {
        match merged.last_mut() {
            Some((_, last_end)) if start <= *last_end => *last_end = (*last_end).max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
        .into_iter()
        .filter_map(|(start, end)| {
            let start = after_state
                .offset_from_scalar_index(IndexUnit::Utf16CodeUnit, start)
                .ok()?;
            let end = after_state
                .offset_from_scalar_index(IndexUnit::Utf16CodeUnit, end)
                .ok()?;
            Some(Patch::MarksChanged {
                text_id: after_state.text_id(),
                range: Utf16Range::new(start, end - start),
            })
        })
        .collect()
}

/// The smallest scalar range inside `[low, high)` over which two projections of one key differ, or
/// `None` when they are equal there. A projection is sorted, non-overlapping ranges of one value.
fn differing_range(
    before: &Ranges,
    after: &Ranges,
    low: usize,
    high: usize,
) -> Option<(usize, usize)> {
    fn value_at(ranges: &Ranges, position: usize) -> Option<&collab_types::CanonicalValue> {
        let index = ranges.partition_point(|(_, end, _)| *end <= position);
        ranges
            .get(index)
            .filter(|(start, _, _)| *start <= position)
            .map(|(_, _, value)| value)
    }
    // Between two consecutive cut points both projections are constant.
    let mut cuts: Vec<usize> = vec![low, high];
    for (start, end, _) in before.iter().chain(after.iter()) {
        cuts.extend(
            [*start, *end]
                .into_iter()
                .filter(|cut| (low..=high).contains(cut)),
        );
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut found: Option<(usize, usize)> = None;
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if value_at(before, start) != value_at(after, start) {
            found = Some(match found {
                Some((first, _)) => (first, end),
                None => (start, end),
            });
        }
    }
    found
}

/// The `InlineChanged` patches of the inline atoms of `range` (visible scalar indexes) of `state`,
/// at their UTF-16 positions in `state`, ascending. A text with no inline atom costs nothing.
fn hidden_inline_patches(
    state: &ProductionTextState,
    text_id: TextId,
    range: std::ops::Range<usize>,
) -> Vec<Patch> {
    if state.inline_count() == 0 {
        return Vec::new();
    }
    let mut indexes: Vec<usize> = state
        .inline_atoms()
        .into_iter()
        .filter_map(|atom| atom.visible_scalar_index)
        .filter(|index| range.contains(index))
        .collect();
    indexes.sort_unstable();
    inline_changed_patches(state, text_id, indexes)
}

fn inline_changed_patches(
    state: &ProductionTextState,
    text_id: TextId,
    scalar_indexes: Vec<usize>,
) -> Vec<Patch> {
    scalar_indexes
        .into_iter()
        .filter_map(|index| {
            state
                .offset_from_scalar_index(IndexUnit::Utf16CodeUnit, index)
                .ok()
        })
        .map(|start| Patch::InlineChanged {
            text_id,
            range: Utf16Range::new(start, 1),
        })
        .collect()
}

/// The inline atoms that are visible in `state`, by operation identity and visible scalar index.
fn visible_inline_atoms(state: Option<&ProductionTextState>) -> BTreeMap<OperationId, usize> {
    state
        .filter(|state| state.inline_count() > 0)
        .map(|state| {
            state
                .inline_atoms()
                .into_iter()
                .filter_map(|atom| Some((atom.operation_id, atom.visible_scalar_index?)))
                .collect()
        })
        .unwrap_or_default()
}

/// The patches of the inline atoms whose visibility differs between two states of one text
/// (ADR-0024 decision 1, rule I9): the atoms that were visible and are not, as `InlineChanged` at
/// their UTF-16 position before, then the atoms that are visible and were not, at their position
/// after. The caller places the first group before the text deletion and the second after the text
/// insertion (`visible_text_patches`). An atom that kept its visibility reports nothing, except
/// when `texts` (the visible string before and after) says that the text diff replaces a region
/// that holds it (RM4.7 review fix, X4): the diff then reports the region as deleted and inserted,
/// so a consumer that dropped the atom with the deleted text has to read it again, and the atom is
/// reported at its position before (with the first group) and at its position after (with the
/// second).
fn inline_visibility_changes(
    before: Option<&ProductionTextState>,
    after: Option<&ProductionTextState>,
    text_id: TextId,
    texts: Option<(&str, &str)>,
) -> (Vec<Patch>, Vec<Patch>) {
    let before_visible = visible_inline_atoms(before);
    let after_visible = visible_inline_atoms(after);
    if before_visible.is_empty() && after_visible.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // The scalar ranges that the text diff replaces, before and after, when the caller has a diff.
    let replaced = texts.map(|(old_text, new_text)| replaced_scalar_ranges(old_text, new_text));
    let positions = |state: Option<&ProductionTextState>,
                     own: &BTreeMap<OperationId, usize>,
                     other: &BTreeMap<OperationId, usize>,
                     region: Option<&std::ops::Range<usize>>| {
        let mut indexes: Vec<usize> = own
            .iter()
            .filter(|(id, index)| match other.contains_key(id) {
                false => true,
                // Kept: reported only when it lies inside the replaced region.
                true => region.is_some_and(|region| region.contains(index)),
            })
            .map(|(_, index)| *index)
            .collect();
        indexes.sort_unstable();
        state
            .map(|state| inline_changed_patches(state, text_id, indexes))
            .unwrap_or_default()
    };
    (
        positions(
            before,
            &before_visible,
            &after_visible,
            replaced.as_ref().map(|(old, _)| old),
        ),
        positions(
            after,
            &after_visible,
            &before_visible,
            replaced.as_ref().map(|(_, new)| new),
        ),
    )
}

/// The `InlineChanged` patches of a text whose visible string did not change.
fn inline_visibility_patches(
    text_id: TextId,
    before: Option<&ProductionTextState>,
    after: Option<&ProductionTextState>,
) -> Vec<Patch> {
    let (hidden, shown) = inline_visibility_changes(before, after, text_id, None);
    hidden.into_iter().chain(shown).collect()
}

/// The text patches of a text whose visible string changed, with the inline atoms that became
/// hidden reported before the deletion and the ones that became visible after the insertion
/// (ADR-0024 decision 1, rule I9), so a local command, a remote change, and a rebuild report one
/// list.
pub(crate) fn visible_text_patches(
    text_id: TextId,
    before: Option<&ProductionTextState>,
    old_text: &str,
    after: Option<&ProductionTextState>,
    new_text: &str,
) -> Vec<Patch> {
    let (hidden, shown) =
        inline_visibility_changes(before, after, text_id, Some((old_text, new_text)));
    let mut patches = hidden;
    patches.extend(diff_visible_text_to_patches(text_id, old_text, new_text));
    patches.extend(shown);
    patches
}

/// The region that a text diff replaces: the common byte prefix, and the byte offsets of the common
/// suffix in the old and in the new string, snapped to scalar boundaries. Snapping on one side is
/// valid for both because the compared regions are identical bytes, so their boundary structure is
/// identical.
struct VisibleTextEdit {
    prefix: usize,
    before_suffix: usize,
    after_suffix: usize,
}

fn visible_text_edit(before: &str, after: &str) -> VisibleTextEdit {
    // Byte-wise common prefix/suffix snapped to char boundaries. A scalar matches iff
    // all of its bytes match, so the snapped byte prefix/suffix equals the
    // maximal scalar prefix/suffix the retired Vec<char> scan produced.
    let max_prefix = before
        .as_bytes()
        .iter()
        .zip(after.as_bytes())
        .take_while(|(lhs, rhs)| lhs == rhs)
        .count();
    let mut prefix = max_prefix;
    while !before.is_char_boundary(prefix) {
        prefix -= 1;
    }

    let suffix_budget = before.len().min(after.len()) - prefix;
    let max_suffix = before
        .as_bytes()
        .iter()
        .rev()
        .zip(after.as_bytes().iter().rev())
        .take(suffix_budget)
        .take_while(|(lhs, rhs)| lhs == rhs)
        .count();
    let mut before_suffix = before.len() - max_suffix;
    while !before.is_char_boundary(before_suffix) {
        before_suffix += 1;
    }
    let after_suffix = after.len() - (before.len() - before_suffix);
    VisibleTextEdit {
        prefix,
        before_suffix,
        after_suffix,
    }
}

/// The scalar ranges that the diff of two strings replaces, in the old and in the new string.
fn replaced_scalar_ranges(
    before: &str,
    after: &str,
) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
    let edit = visible_text_edit(before, after);
    let start = before[..edit.prefix].chars().count();
    let old_end = start + before[edit.prefix..edit.before_suffix].chars().count();
    let new_end = start + after[edit.prefix..edit.after_suffix].chars().count();
    (start..old_end, start..new_end)
}

pub(crate) fn diff_visible_text_to_patches(
    text_id: TextId,
    before: &str,
    after: &str,
) -> Vec<Patch> {
    let VisibleTextEdit {
        prefix,
        before_suffix,
        after_suffix,
    } = visible_text_edit(before, after);
    let start_utf16 = before[..prefix].encode_utf16().count();
    let deleted_utf16 = before[prefix..before_suffix].encode_utf16().count();
    let inserted = &after[prefix..after_suffix];
    let mut patches = Vec::new();
    if deleted_utf16 > 0 {
        patches.push(Patch::TextDeleted {
            text_id,
            range: Utf16Range::new(start_utf16, deleted_utf16),
        });
    }
    if !inserted.is_empty() {
        patches.push(Patch::TextInserted {
            text_id,
            range: Utf16Range::new(start_utf16, inserted.encode_utf16().count()),
            text: inserted.to_string(),
        });
    }
    patches
}

#[cfg(test)]
mod placement_delta_differential_tests {
    use super::*;
    use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
    use collab_types::{ActorId, PinnedDefinitionKey};

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn pinned(type_id: &str) -> PinnedDefinitionKey {
        let key = ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
        };
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: ComponentRegistry::official()
                .definition(&key)
                .expect("official definition exists")
                .hash(),
        }
    }

    fn create_cmd(type_id: &str) -> Command {
        Command::CreateComponent {
            definition: pinned(type_id),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        }
    }

    fn created_components(created: &[CreatedIdentity]) -> Vec<ComponentId> {
        created
            .iter()
            .filter_map(|id| match id {
                CreatedIdentity::Component(cid) => Some(*cid),
                _ => None,
            })
            .collect()
    }

    /// Applies `change_bytes` to `rt` via the incremental `PlacementDelta` path and asserts that
    /// the emitted patches are byte-for-byte identical to a full `PlacementChange::States`
    /// (`moved_in_sequence`) diff between pre-apply and post-apply materialized states.
    fn apply_and_assert_matches_full_diff(
        rt: &mut DocumentRuntime,
        change_bytes: &[u8],
        label: &str,
    ) -> Vec<Patch> {
        let graph_before = rt.graph.clone();
        let mat_before = rt.shared_materialized();
        let applied = rt.apply_change_deferred_hash(change_bytes).unwrap();
        let placement = crate::apply::rebuild_placement(
            rt.scope_id,
            (
                &graph_before,
                crate::replay::materialized_state_refs(&mat_before),
            ),
            (&rt.graph, rt.materialized_refs()),
        )
        .unwrap();
        let full_patches = diff_materialized_to_patches(
            crate::replay::materialized_state_refs(&mat_before),
            rt.materialized_refs(),
            placement.as_ref().map(|(left, right)| (left, right)),
            (&graph_before, &rt.graph),
        )
        .unwrap();
        assert_eq!(
            applied.patches, full_patches,
            "{label}: fast-path PlacementDelta patches diverged from full States diff"
        );
        applied.patches
    }

    #[test]
    fn fast_path_placement_patches_match_full_moved_in_sequence_diff() {
        let mut author = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(1));
        let mut peer = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(2));

        // 1. Batch insert 80 paragraphs into ScopeRoot (multi-leaf SlotChildren, pure inserts).
        let create_cmds: Vec<Command> = (0..80).map(|_| create_cmd("core.paragraph")).collect();
        let created = author
            .transact_deferred_hash(TransactionMetadata::default(), &create_cmds)
            .unwrap();
        let ids = created_components(&created.created);
        apply_and_assert_matches_full_diff(&mut peer, &created.outbound_change, "create 80");

        let mut attach_cmds = Vec::new();
        for (i, &id) in ids.iter().enumerate() {
            let before = if i == 0 {
                BlockRef::Start
            } else {
                BlockRef::Component(ids[i - 1])
            };
            attach_cmds.push(Command::AttachComponent {
                component_id: id,
                target: PlacementTarget::ScopeRoot,
                before,
                after: BlockRef::End,
            });
        }
        let attached = author
            .transact_deferred_hash(TransactionMetadata::default(), &attach_cmds)
            .unwrap();
        // Verify direct delta tracker stays on the zero-clone fast path for pure batch inserts.
        {
            let record = ChangeRecord::decode(&attached.outbound_change).unwrap();
            let mut fast_peer = peer.clone();
            let causal = crate::causal::AuthoringCausalContext::new(
                &fast_peer.graph,
                record.body().actor_id(),
                record.body().actor_sequence(),
            );
            fast_peer.component_kernel.begin_placement_delta();
            for (idx, op) in record.body().operations().iter().enumerate() {
                if let Operation::ComponentPlacement(pl) = op {
                    let op_id = OperationId::new(
                        record.body().actor_id(),
                        record.body().actor_sequence(),
                        idx as u32,
                    )
                    .unwrap();
                    fast_peer
                        .component_kernel
                        .insert_placement(
                            collab_snapshot::kernel::PlacementLogEntry {
                                operation_id: op_id,
                                component_id: pl.component_id,
                                action: pl.action.clone(),
                            },
                            &causal,
                        )
                        .unwrap();
                }
            }
            let delta = fast_peer.component_kernel.take_placement_delta();
            assert!(
                delta.slots_before.is_empty() && delta.slots_after.is_empty(),
                "pure batch insert must stay on zero-clone fast path"
            );
            assert_eq!(
                delta.slot_max_lens.get(&PlacementTarget::ScopeRoot),
                Some(&80)
            );
            assert!(delta.reordered.is_empty());
        }
        apply_and_assert_matches_full_diff(&mut peer, &attached.outbound_change, "batch attach 80");

        // 2. Single intra-slot moves: forward, backward, to index 0, to end, and no-op move.
        let moves = [
            (
                "move backward to start",
                ids[75],
                BlockRef::Start,
                BlockRef::Component(ids[0]),
                true,
            ),
            (
                "move forward to end",
                ids[10],
                BlockRef::Component(ids[79]),
                BlockRef::End,
                true,
            ),
            (
                "move middle forward",
                ids[20],
                BlockRef::Component(ids[50]),
                BlockRef::Component(ids[51]),
                true,
            ),
            (
                "no-op move in place",
                ids[30],
                BlockRef::Component(ids[29]),
                BlockRef::Component(ids[31]),
                false,
            ),
        ];
        for (label, id, before, after, expect_reordered) in moves {
            let committed = author
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[Command::MoveComponent {
                        component_id: id,
                        target: PlacementTarget::ScopeRoot,
                        before,
                        after,
                    }],
                )
                .unwrap();
            {
                let record = ChangeRecord::decode(&committed.outbound_change).unwrap();
                let mut fast_peer = peer.clone();
                let causal = crate::causal::AuthoringCausalContext::new(
                    &fast_peer.graph,
                    record.body().actor_id(),
                    record.body().actor_sequence(),
                );
                fast_peer.component_kernel.begin_placement_delta();
                if let Operation::ComponentPlacement(pl) = &record.body().operations()[0] {
                    let op_id = OperationId::new(
                        record.body().actor_id(),
                        record.body().actor_sequence(),
                        0,
                    )
                    .unwrap();
                    fast_peer
                        .component_kernel
                        .insert_placement(
                            collab_snapshot::kernel::PlacementLogEntry {
                                operation_id: op_id,
                                component_id: pl.component_id,
                                action: pl.action.clone(),
                            },
                            &causal,
                        )
                        .unwrap();
                }
                let delta = fast_peer.component_kernel.take_placement_delta();
                assert!(
                    delta.slots_before.is_empty() && delta.slots_after.is_empty(),
                    "{label}: single intra-slot move must stay on zero-clone fast path"
                );
                assert_eq!(delta.reordered.contains(&id), expect_reordered);
            }
            apply_and_assert_matches_full_diff(&mut peer, &committed.outbound_change, label);
        }

        // 3. Cross-slot move into a blockquote container + 2-sibling swap inside the container.
        let bq_create = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[create_cmd("core.blockquote")],
            )
            .unwrap();
        let bq = created_components(&bq_create.created)[0];
        apply_and_assert_matches_full_diff(&mut peer, &bq_create.outbound_change, "create bq");

        let bq_attach = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: bq,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(&mut peer, &bq_attach.outbound_change, "attach bq");

        let bq_slot = PlacementTarget::ComponentSlot {
            parent: bq,
            slot: "content".into(),
        };
        let move_in_1 = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: ids[1],
                    target: bq_slot.clone(),
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(&mut peer, &move_in_1.outbound_change, "move into bq 1");

        let move_in_2 = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: ids[2],
                    target: bq_slot.clone(),
                    before: BlockRef::Component(ids[1]),
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(&mut peer, &move_in_2.outbound_change, "move into bq 2");

        // 2-sibling swap (n=2 tie-break check: move second before first, then first after second).
        let swap_a = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: ids[2],
                    target: bq_slot.clone(),
                    before: BlockRef::Start,
                    after: BlockRef::Component(ids[1]),
                }],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(&mut peer, &swap_a.outbound_change, "2-sibling swap a");

        let swap_b = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: ids[2],
                    target: bq_slot.clone(),
                    before: BlockRef::Component(ids[1]),
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(&mut peer, &swap_b.outbound_change, "2-sibling swap b");

        // 4. Tombstone + Restore cascade on container holding attached children.
        let tomb = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::TombstoneComponent { component_id: bq }],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(&mut peer, &tomb.outbound_change, "tombstone cascade");

        let restore = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::RestoreComponent {
                    component_id: bq,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(&mut peer, &restore.outbound_change, "restore cascade");

        // 5. Block replacement in one transaction (`[Detach(old), Attach(new)]` on same slot).
        let repl_create = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[create_cmd("core.paragraph")],
            )
            .unwrap();
        let repl_id = created_components(&repl_create.created)[0];
        apply_and_assert_matches_full_diff(
            &mut peer,
            &repl_create.outbound_change,
            "create replacement",
        );

        let replace = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[
                    Command::DetachComponent {
                        component_id: ids[40],
                    },
                    Command::AttachComponent {
                        component_id: repl_id,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(ids[39]),
                        after: BlockRef::Component(ids[41]),
                    },
                ],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(
            &mut peer,
            &replace.outbound_change,
            "detach+attach replacement",
        );

        // 6. Multi-move inside same slot in ONE transaction (exercises slow-path fallback).
        let multi_move = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[
                    Command::MoveComponent {
                        component_id: ids[5],
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(ids[60]),
                        after: BlockRef::End,
                    },
                    Command::MoveComponent {
                        component_id: ids[6],
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::Component(ids[0]),
                    },
                    Command::MoveComponent {
                        component_id: ids[70],
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(ids[3]),
                        after: BlockRef::Component(ids[4]),
                    },
                ],
            )
            .unwrap();
        apply_and_assert_matches_full_diff(
            &mut peer,
            &multi_move.outbound_change,
            "multi-move same slot",
        );

        // 7. Concurrent two-replica merge forcing `pop_suffix` + redo on both replicas.
        let author_concurrent = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[
                    Command::MoveComponent {
                        component_id: ids[12],
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                    Command::MoveComponent {
                        component_id: ids[15],
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(ids[25]),
                        after: BlockRef::End,
                    },
                ],
            )
            .unwrap();
        let peer_concurrent = peer
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[
                    Command::MoveComponent {
                        component_id: ids[15],
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                    Command::DetachComponent {
                        component_id: ids[18],
                    },
                ],
            )
            .unwrap();

        apply_and_assert_matches_full_diff(
            &mut author,
            &peer_concurrent.outbound_change,
            "concurrent merge on author",
        );
        apply_and_assert_matches_full_diff(
            &mut peer,
            &author_concurrent.outbound_change,
            "concurrent merge on peer",
        );
        assert_eq!(author.state_hash().unwrap(), peer.state_hash().unwrap());
    }
}
