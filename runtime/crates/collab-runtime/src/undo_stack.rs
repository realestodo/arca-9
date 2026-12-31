//! The undo and redo stacks of a runtime (roadmap step 3, RM4.12).
//!
//! Every local transaction records, when each of its commands runs, the inverse of that command,
//! read from the state that the command is about to change. An undo replays the inverses of the
//! newest entry, newest first, as one ordinary transaction: it is a new change built from the
//! existing commands, so it replicates like any other change and the wire format does not know
//! about undo. The inverses of that transaction are recorded in turn as a redo entry, and a redo
//! replays them the same way.
//!
//! An undo keeps the work of other actors. The inverse of an insertion deletes the atoms of that
//! run that are still visible, and never the text that another run put between them. The inverse
//! of a deletion inserts the deleted text again, as new atoms, where it was. Because restored
//! text has new atoms, the stack remembers which run stands for which older atoms (`aliases`), so
//! that the undo of an insertion also removes what an earlier undo restored of it.
//!
//! The stacks belong to the session: they are not part of the document state, and a runtime
//! restored from a snapshot starts with empty stacks. A host that replaces the runtime of a live
//! session moves its stacks with `adopt_undo_history`. The runtime has no clock; a host that wants
//! a pause in typing to start a new entry calls `close_undo_group`.

use super::*;
use crate::causal::AuthoringCausalContext;
use crate::overlay::MaterializedCowReads;
use crate::projection::resolve_anchored_command;
use collab_snapshot::kernel::{GenericComponent, GenericFieldState};
use collab_text::CausalContext;
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    ActorId, AnchorAssociation, AtomId, AtomInterval, AtomRef, BlockRef, CanonicalValue,
    ComponentId, ComponentLifecycleState, MarkBoundaryMode, MarkValue, PlacementTarget,
    ProfileRegister, TextAnchor, TransactionHandle,
};
use std::collections::BTreeSet;
use std::sync::Arc;

type StagedUndoRecords = Option<(Vec<Arc<ChangeRecord>>, Vec<Patch>)>;

/// Result of [`DocumentRuntime::undo_to_mark_deferred_hash`] (`ADR-0029` Item 10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredUndoToMarkResult {
    pub mark_id: u64,
    pub change_ids: Vec<ChangeId>,
    pub changes: Vec<Vec<u8>>,
    pub patches: Vec<Patch>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_depth: usize,
    pub redo_depth: usize,
}

/// Result of [`DocumentRuntime::undo_to_mark`] (`ADR-0029` Item 10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoToMarkResult {
    pub mark_id: u64,
    pub change_ids: Vec<ChangeId>,
    pub changes: Vec<Vec<u8>>,
    pub patches: Vec<Patch>,
    pub state_hash: KernelStateHash,
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_depth: usize,
    pub redo_depth: usize,
}

impl DeferredUndoToMarkResult {
    pub(crate) fn with_state_hash(self, state_hash: KernelStateHash) -> UndoToMarkResult {
        UndoToMarkResult {
            mark_id: self.mark_id,
            change_ids: self.change_ids,
            changes: self.changes,
            patches: self.patches,
            state_hash,
            can_undo: self.can_undo,
            can_redo: self.can_redo,
            undo_depth: self.undo_depth,
            redo_depth: self.redo_depth,
        }
    }
}

/// One piece of deleted content, in document order.
#[derive(Debug, Clone)]
pub(crate) enum RestoredPiece {
    /// Text, with the intervals of the runs that it was read from, in order.
    Text {
        text: String,
        sources: Vec<AtomInterval>,
    },
    /// One inline atom, with the run that it was.
    Inline {
        kind: InlineKind,
        value: CanonicalValue,
        source: OperationId,
    },
}

/// What a typed insertion needs to decide whether the next keystroke continues it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Typing {
    left: AtomRef,
    starts_with_space: bool,
    ends_with_space: bool,
}

/// One part of the range of a mark command, with what the key showed on it before the command.
/// The part is held by its first and its last atom, so that it follows text that an undo or a
/// redo inserted again.
#[derive(Debug, Clone)]
pub(crate) struct MarkPart {
    first: AtomId,
    last: AtomId,
    previous: Option<CanonicalValue>,
}

/// A mark that covered part of deleted content, in scalars from the start of that content.
#[derive(Debug, Clone)]
pub(crate) struct RestoredMark {
    key: String,
    start: usize,
    end: usize,
    value: CanonicalValue,
}

/// Where a component was attached: its target and its siblings on each side, nearest first.
#[derive(Debug, Clone)]
pub(crate) struct Position {
    target: PlacementTarget,
    left: Vec<ComponentId>,
    right: Vec<ComponentId>,
}

/// The inverse of a placement command.
#[derive(Debug, Clone)]
pub(crate) enum PlacementInverse {
    /// The command attached the component into `into` (or restored it there, when `tombstone`):
    /// detach it (or tombstone it) again.
    Remove {
        into: PlacementTarget,
        tombstone: bool,
    },
    /// The command moved the component from `from` into `into`.
    MoveBack {
        into: PlacementTarget,
        from: Position,
    },
    /// The command detached the component from `from`. A detach also detaches the attached
    /// descendants of the component (the kernel records that cascade only for a tombstone), so
    /// they are recorded here, parents first, with where each was.
    Reattach {
        from: Position,
        descendants: Vec<(ComponentId, Position)>,
    },
    /// The command tombstoned the component, which was attached at `from`. The attached
    /// descendants are recorded, parents first: the restore of the kernel attaches them again
    /// unless something placed them since, and the ones that this actor placed since are
    /// attached by the replay.
    Restore {
        from: Position,
        descendants: Vec<(ComponentId, Position)>,
    },
}

/// One field of a component, or one entry of it.
type FieldRegister = (ComponentId, String, Option<String>);

/// What a replay knows about a component after its own earlier steps.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Standing {
    Attached(PlacementTarget),
    Detached,
    Tombstoned,
}

/// The inverse of one command.
#[derive(Debug, Clone)]
pub(crate) enum Inverse {
    /// Of an insertion: delete the atoms of the run that are still visible.
    DeleteRun {
        text_id: TextId,
        run_id: OperationId,
        scalars: u32,
        typing: Option<Typing>,
    },
    /// Of a deletion: insert the content again at `anchor`.
    RestoreText {
        anchor: TextAnchor,
        pieces: Vec<RestoredPiece>,
        /// The marks that the content showed, written again when it is restored.
        marks: Vec<RestoredMark>,
        /// The last atom that the deletion removed.
        last_atom: Option<AtomId>,
    },
    /// Of a mark command: write back what the key showed on each part of the range, where the
    /// value that the command wrote still shows.
    RestoreMarks {
        text_id: TextId,
        key: String,
        /// What the command wrote: a value, or `None` for a clear.
        written: Option<CanonicalValue>,
        /// The boundary mode of the command, so that the inverse covers what the command covers.
        boundary_mode: MarkBoundaryMode,
        parts: Vec<MarkPart>,
    },
    /// Of a field write: write back what the register showed, when what the command wrote is
    /// still what it shows.
    RestoreField {
        component_id: ComponentId,
        field: String,
        key: Option<String>,
        written: MarkValue,
        previous: MarkValue,
        /// The operation that the command lowered to.
        operation: OperationId,
        /// The operation that wrote `previous`, when the register held a value.
        previous_operation: Option<OperationId>,
        /// Whether the command was an undo or a redo that wrote back a value of another actor.
        for_another: bool,
    },
    /// Of a placement command, with the operation that the command lowered to.
    Placement {
        component_id: ComponentId,
        operation: OperationId,
        inverse: PlacementInverse,
    },
    /// Of a creation: retire the component when it is attached and holds nothing of another actor
    /// (owner decision of 13-11-2026). Recorded after the step, when the identity is known.
    RetireCreated { component_id: ComponentId },
}

impl Position {
    fn remap(&self, remap: &crate::command::ChunkIdRemap) -> Self {
        Self {
            target: remap.remap_target(&self.target),
            left: self.left.iter().map(|id| remap.component(*id)).collect(),
            right: self.right.iter().map(|id| remap.component(*id)).collect(),
        }
    }
}

impl Inverse {
    /// Remaps all identifiers and operation IDs inside this inverse when a chunked transaction
    /// splits operations across consecutive actor sequences (`ADR-0029` Item 7).
    pub(crate) fn remap(&self, remap: &crate::command::ChunkIdRemap) -> Self {
        match self {
            Self::DeleteRun {
                text_id,
                run_id,
                scalars,
                typing,
            } => Self::DeleteRun {
                text_id: remap.text(*text_id),
                run_id: remap.op(*run_id),
                scalars: *scalars,
                typing: typing.map(|t| Typing {
                    left: remap.atom_ref(t.left),
                    starts_with_space: t.starts_with_space,
                    ends_with_space: t.ends_with_space,
                }),
            },
            Self::RestoreText {
                anchor,
                pieces,
                marks,
                last_atom,
            } => Self::RestoreText {
                anchor: remap.anchor(*anchor),
                pieces: pieces
                    .iter()
                    .map(|piece| match piece {
                        RestoredPiece::Text { text, sources } => RestoredPiece::Text {
                            text: text.clone(),
                            sources: sources
                                .iter()
                                .map(|iv| AtomInterval {
                                    run_id: remap.op(iv.run_id),
                                    start_scalar: iv.start_scalar,
                                    scalar_count: iv.scalar_count,
                                })
                                .collect(),
                        },
                        RestoredPiece::Inline {
                            kind,
                            value,
                            source,
                        } => RestoredPiece::Inline {
                            kind: *kind,
                            value: value.clone(),
                            source: remap.op(*source),
                        },
                    })
                    .collect(),
                marks: marks.clone(),
                last_atom: last_atom.map(|a| remap.atom(a)),
            },
            Self::RestoreMarks {
                text_id,
                key,
                written,
                boundary_mode,
                parts,
            } => Self::RestoreMarks {
                text_id: remap.text(*text_id),
                key: key.clone(),
                written: written.clone(),
                boundary_mode: *boundary_mode,
                parts: parts
                    .iter()
                    .map(|part| MarkPart {
                        first: remap.atom(part.first),
                        last: remap.atom(part.last),
                        previous: part.previous.clone(),
                    })
                    .collect(),
            },
            Self::RestoreField {
                component_id,
                field,
                key,
                written,
                previous,
                operation,
                previous_operation,
                for_another,
            } => Self::RestoreField {
                component_id: remap.component(*component_id),
                field: field.clone(),
                key: key.clone(),
                written: written.clone(),
                previous: previous.clone(),
                operation: remap.op(*operation),
                previous_operation: previous_operation.map(|operation| remap.op(operation)),
                for_another: *for_another,
            },
            Self::Placement {
                component_id,
                operation,
                inverse,
            } => Self::Placement {
                component_id: remap.component(*component_id),
                operation: remap.op(*operation),
                inverse: match inverse {
                    PlacementInverse::Remove { into, tombstone } => PlacementInverse::Remove {
                        into: remap.remap_target(into),
                        tombstone: *tombstone,
                    },
                    PlacementInverse::MoveBack { into, from } => PlacementInverse::MoveBack {
                        into: remap.remap_target(into),
                        from: from.remap(remap),
                    },
                    PlacementInverse::Reattach { from, descendants } => {
                        PlacementInverse::Reattach {
                            from: from.remap(remap),
                            descendants: descendants
                                .iter()
                                .map(|(cid, pos)| (remap.component(*cid), pos.remap(remap)))
                                .collect(),
                        }
                    }
                    PlacementInverse::Restore { from, descendants } => PlacementInverse::Restore {
                        from: from.remap(remap),
                        descendants: descendants
                            .iter()
                            .map(|(cid, pos)| (remap.component(*cid), pos.remap(remap)))
                            .collect(),
                    },
                },
            },
            Self::RetireCreated { component_id } => Self::RetireCreated {
                component_id: remap.component(*component_id),
            },
        }
    }
}

/// What the mark `key` shows on the visible range `[start, end)`: the parts of the range in
/// order, each with its value, or `None` where the key shows no value.
fn mark_parts(
    state: &ProductionTextState,
    key: &str,
    start: usize,
    end: usize,
    causal: &impl CausalContext,
) -> Vec<(usize, usize, Option<CanonicalValue>)> {
    let mut parts = Vec::new();
    let mut cursor = start;
    for (from, to, value) in state.projected_mark_ranges(key, causal) {
        let from = from.max(start);
        let to = to.min(end);
        if from >= to {
            continue;
        }
        if cursor < from {
            parts.push((cursor, from, None));
        }
        parts.push((from, to, Some(value)));
        cursor = to;
    }
    if cursor < end {
        parts.push((cursor, end, None));
    }
    parts
}

/// The atom at the visible scalar `index`.
fn atom_at(state: &ProductionTextState, index: usize) -> Option<AtomId> {
    let interval = state
        .visible_pieces(index, index + 1)
        .ok()?
        .into_iter()
        .next()?;
    Some(AtomId::new(interval.run_id, interval.start_scalar))
}

/// The inverse of a mark command that writes `written` (a value, or `None` for a clear) on
/// `[start, end)`: the parts of the range where the key shows something else, with what it shows.
#[allow(clippy::too_many_arguments)]
fn capture_mark(
    reads: MaterializedCowReads<'_>,
    text_id: TextId,
    start: usize,
    end: usize,
    key: &str,
    written: Option<CanonicalValue>,
    boundary_mode: MarkBoundaryMode,
    causal: &impl CausalContext,
) -> Vec<Inverse> {
    let Some(state) = reads.texts.get(&text_id) else {
        return Vec::new();
    };
    if start >= end || end > state.scalar_len() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    for (from, to, previous) in mark_parts(state, key, start, end, causal) {
        if previous == written {
            // The command changes nothing on this part.
            continue;
        }
        let (Some(first), Some(last)) = (atom_at(state, from), atom_at(state, to - 1)) else {
            return Vec::new();
        };
        parts.push(MarkPart {
            first,
            last,
            previous,
        });
    }
    if parts.is_empty() {
        return Vec::new();
    }
    vec![Inverse::RestoreMarks {
        text_id,
        key: key.to_owned(),
        written,
        boundary_mode,
        parts,
    }]
}

/// The position of a component that is attached at `index` of `target`.
fn position_of(
    kernel: &collab_snapshot::kernel::ComponentKernelMetadata,
    target: &PlacementTarget,
    index: u32,
) -> Position {
    let children = kernel.placement_children(target).unwrap_or(&[]);
    let index = (index as usize).min(children.len());
    Position {
        target: target.clone(),
        left: children[..index].iter().rev().copied().collect(),
        right: children.get(index + 1..).unwrap_or(&[]).to_vec(),
    }
}

/// The attached descendants of `parent`, parents first, each with where it is attached.
fn attached_descendants(
    kernel: &collab_snapshot::kernel::ComponentKernelMetadata,
    parent: ComponentId,
    out: &mut Vec<(ComponentId, Position)>,
) {
    for target in kernel.placement_slots_of(parent).unwrap_or_default() {
        let children = kernel.placement_children(&target).unwrap_or(&[]).to_vec();
        for (index, child) in children.iter().enumerate() {
            out.push((
                *child,
                position_of(kernel, &target, u32::try_from(index).unwrap_or(u32::MAX)),
            ));
            attached_descendants(kernel, *child, out);
        }
    }
}

/// The inverse of a placement command on `component_id`, read before the command runs.
/// `operation` is the operation that the command lowers to.
fn capture_placement(
    reads: MaterializedCowReads<'_>,
    component_id: ComponentId,
    command: &Command,
    operation: OperationId,
) -> Vec<Inverse> {
    let kernel = reads.component_kernel;
    let attached = match kernel.placement_lifecycle(component_id) {
        Some(ComponentLifecycleState::Attached { target, index }) => {
            Some(position_of(kernel, &target, index))
        }
        _ => None,
    };
    let inverse = match (command, attached) {
        (Command::AttachComponent { target, .. }, None) => PlacementInverse::Remove {
            into: target.clone(),
            tombstone: false,
        },
        (Command::RestoreComponent { target, .. }, None) => PlacementInverse::Remove {
            into: target.clone(),
            tombstone: true,
        },
        (Command::MoveComponent { target, .. }, Some(from)) => PlacementInverse::MoveBack {
            into: target.clone(),
            from,
        },
        (Command::DetachComponent { .. }, Some(from)) => {
            let mut descendants = Vec::new();
            attached_descendants(kernel, component_id, &mut descendants);
            PlacementInverse::Reattach { from, descendants }
        }
        (Command::TombstoneComponent { .. }, Some(from)) => {
            let mut descendants = Vec::new();
            attached_descendants(kernel, component_id, &mut descendants);
            PlacementInverse::Restore { from, descendants }
        }
        // The tombstone of a detached component has no inverse: a restore always places.
        _ => return Vec::new(),
    };
    vec![Inverse::Placement {
        component_id,
        operation,
        inverse,
    }]
}

/// The inverse of `command`, read from `reads`, the state that the command is about to change.
/// `creating` is the identity of the first operation that the command lowers to. A command that
/// has no inverse here (or that is about to be refused) yields nothing.
pub(crate) fn capture_inverse(
    command: &Command,
    reads: MaterializedCowReads<'_>,
    creating: OperationId,
    causal: &impl CausalContext,
) -> Vec<Inverse> {
    if let Command::AnchoredText(anchored) = command {
        return match resolve_anchored_command(anchored, reads) {
            Ok(resolved) => capture_inverse(&resolved, reads, creating, causal),
            Err(_) => Vec::new(),
        };
    }
    match command {
        Command::InsertText {
            text_id,
            scalar_index,
            text,
        } => {
            let Some(state) = reads.texts.get(text_id) else {
                return Vec::new();
            };
            let Ok(anchor) = state.anchor_at(*scalar_index, AnchorAssociation::AfterConcurrent)
            else {
                return Vec::new();
            };
            if text.len() > collab_types::MAX_INSERT_RUN_BYTES_V1 {
                let chunks =
                    crate::lower::split_utf8_chunks(text, collab_types::MAX_INSERT_RUN_BYTES_V1);
                let mut out = Vec::with_capacity(chunks.len());
                let base_idx = creating.operation_index;
                for (i, chunk) in chunks.iter().enumerate() {
                    let Ok(offset) = u32::try_from(i) else {
                        return Vec::new();
                    };
                    let Some(op_idx) = base_idx.checked_add(offset) else {
                        return Vec::new();
                    };
                    let Ok(run_id) =
                        OperationId::new(creating.actor_id, creating.actor_sequence, op_idx)
                    else {
                        return Vec::new();
                    };
                    let scalars = match u32::try_from(chunk.chars().count()) {
                        Ok(scalars) if scalars > 0 => scalars,
                        _ => return Vec::new(),
                    };
                    out.push(Inverse::DeleteRun {
                        text_id: *text_id,
                        run_id,
                        scalars,
                        typing: None,
                    });
                }
                return out;
            }
            let scalars = match u32::try_from(text.chars().count()) {
                Ok(scalars) if scalars > 0 => scalars,
                _ => return Vec::new(),
            };
            vec![Inverse::DeleteRun {
                text_id: *text_id,
                run_id: creating,
                scalars,
                typing: Some(Typing {
                    left: anchor.left,
                    starts_with_space: text.chars().next().is_some_and(char::is_whitespace),
                    ends_with_space: text.chars().next_back().is_some_and(char::is_whitespace),
                }),
            }]
        }
        Command::InsertInline { text_id, .. } => vec![Inverse::DeleteRun {
            text_id: *text_id,
            run_id: creating,
            scalars: 1,
            typing: None,
        }],
        Command::DeleteText {
            text_id,
            start_scalar,
            end_scalar,
        } => {
            let Some(state) = reads.texts.get(text_id) else {
                return Vec::new();
            };
            let Ok(intervals) = state.visible_pieces(*start_scalar, *end_scalar) else {
                return Vec::new();
            };
            let Ok(anchor) = state.anchor_at(*start_scalar, AnchorAssociation::AfterConcurrent)
            else {
                return Vec::new();
            };
            let mut pieces: Vec<RestoredPiece> = Vec::new();
            let mut last_atom = None;
            for interval in intervals {
                last_atom = Some(AtomId::new(
                    interval.run_id,
                    interval.start_scalar + interval.scalar_count - 1,
                ));
                if let Some((kind, value)) = state.inline_payload(interval.run_id) {
                    pieces.push(RestoredPiece::Inline {
                        kind,
                        value,
                        source: interval.run_id,
                    });
                    continue;
                }
                let Some(text) = state.interval_text(&interval) else {
                    return Vec::new();
                };
                match pieces.last_mut() {
                    // One piece is inserted as one run, so it stays within the limit of a run.
                    Some(RestoredPiece::Text {
                        text: joined,
                        sources,
                    }) if joined.len() + text.len() <= collab_types::MAX_INSERT_RUN_BYTES_V1 => {
                        joined.push_str(&text);
                        sources.push(interval);
                    }
                    _ => pieces.push(RestoredPiece::Text {
                        text,
                        sources: vec![interval],
                    }),
                }
            }
            // The marks that the deleted content shows, in scalars from its start.
            let mut marks = Vec::new();
            let keys: BTreeSet<&str> = state
                .marks()
                .iter()
                .map(|record| record.span.key.as_str())
                .collect();
            for key in keys {
                for (from, to, value) in mark_parts(state, key, *start_scalar, *end_scalar, causal)
                {
                    if let Some(value) = value {
                        marks.push(RestoredMark {
                            key: key.to_owned(),
                            start: from - *start_scalar,
                            end: to - *start_scalar,
                            value,
                        });
                    }
                }
            }
            vec![Inverse::RestoreText {
                anchor,
                pieces,
                marks,
                last_atom,
            }]
        }
        Command::SetMark {
            text_id,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        } => capture_mark(
            reads,
            *text_id,
            *start_scalar,
            *end_scalar,
            key,
            Some(value.clone()),
            *boundary_mode,
            causal,
        ),
        Command::ClearMark {
            text_id,
            start_scalar,
            end_scalar,
            key,
            boundary_mode,
        } => capture_mark(
            reads,
            *text_id,
            *start_scalar,
            *end_scalar,
            key,
            None,
            *boundary_mode,
            causal,
        ),
        Command::SetField {
            component_id,
            field,
            key,
            value,
        } => {
            let Some(component) = reads.component_kernel.generic_component(*component_id) else {
                return Vec::new();
            };
            let visible = match key {
                Some(key) => component.visible_map_value(field, key),
                None => component.visible_value(field),
            };
            let previous = visible.cloned().map_or(MarkValue::Clear, MarkValue::Set);
            if previous == *value {
                return Vec::new();
            }
            vec![Inverse::RestoreField {
                component_id: *component_id,
                field: field.clone(),
                key: key.clone(),
                written: value.clone(),
                previous,
                operation: creating,
                previous_operation: register_of(component, field, key.as_deref())
                    .map(ProfileRegister::visible_operation_id),
                for_another: false,
            }]
        }
        Command::AttachComponent { component_id, .. }
        | Command::MoveComponent { component_id, .. }
        | Command::DetachComponent { component_id }
        | Command::TombstoneComponent { component_id }
        | Command::RestoreComponent { component_id, .. } => {
            capture_placement(reads, *component_id, command, creating)
        }
        _ => Vec::new(),
    }
}

/// The register of a field, or of its entry `key`.
fn register_of<'a>(
    component: &'a GenericComponent,
    field: &str,
    key: Option<&str>,
) -> Option<&'a ProfileRegister> {
    match (component.fields().get(field)?, key) {
        (GenericFieldState::Value(register), None) => Some(register),
        (GenericFieldState::Map(entries), Some(key)) => entries.get(key),
        _ => None,
    }
}

/// The most entries that one stack keeps. The oldest entry is dropped when a stack is full.
const MAX_ENTRIES: usize = 1000;

/// The inverses of one or more transactions that are undone together.
#[derive(Debug, Clone, Default)]
struct UndoEntry {
    /// Monotonic entry identifier starting at `1` (`ADR-0029` Item 10).
    id: u64,
    /// In the order in which the commands ran.
    inverses: Vec<Inverse>,
    group: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replay {
    Undo,
    Redo,
}

/// `count` scalars of an older run from `start` on are now the scalars of `run_id` from
/// `run_start` on.
#[derive(Debug, Clone, Copy)]
struct Alias {
    start: u32,
    count: u32,
    run_id: OperationId,
    run_start: u32,
}

/// The stacks share their entries (`Arc`), so that the clone of a runtime (a prepared authoring
/// commit clones it) copies handles, not the recorded text.
#[derive(Debug, Clone)]
pub struct UndoStack {
    undo: Vec<Arc<UndoEntry>>,
    redo: Vec<Arc<UndoEntry>>,
    /// Next monotonic identifier assigned to a newly pushed undo entry (starts at `1`).
    next_id: u64,
    /// Highest monotonic identifier evicted from the bottom of `undo` due to `MAX_ENTRIES`.
    max_evicted_id: u64,
    aliases: Arc<BTreeMap<OperationId, Vec<Alias>>>,
    /// The components that this session created. Retiring one of them keeps the rule of the undo
    /// of a creation in every later undo.
    created: BTreeSet<ComponentId>,
    /// What this session authored with the actors that it had before its current one: for each
    /// actor, ranges of its sequence from after the first number through the second. Another
    /// session can use the same actor before and after, so the actor alone does not tell.
    former_work: BTreeMap<ActorId, Vec<(u64, u64)>>,
    /// The current actor is the session's own only after this sequence.
    authored_after: u64,
    /// The operations of this session that wrote back a value of another actor. They count as
    /// work of that actor.
    brought_back: BTreeSet<OperationId>,
    /// Set by `close_undo_group` and by a replay: the next recorded transaction starts a new
    /// entry.
    boundary: bool,
    /// Set while an undo or a redo commits, so that its inverses go to the other stack.
    replaying: Option<Replay>,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
            max_evicted_id: 0,
            aliases: Arc::default(),
            created: BTreeSet::new(),
            former_work: BTreeMap::new(),
            authored_after: 0,
            brought_back: BTreeSet::new(),
            boundary: false,
            replaying: None,
        }
    }
}

/// Adds `entry` to `redo` and drops the oldest entry when the stack is full.
fn push_redo_entry(stack: &mut Vec<Arc<UndoEntry>>, entry: UndoEntry) {
    stack.push(Arc::new(entry));
    if stack.len() > MAX_ENTRIES {
        stack.remove(0);
    }
}

/// Whether `next`, the inverses of one transaction, joins the entry `top`.
fn continues(top: &UndoEntry, next: &UndoEntry) -> bool {
    match (&top.group, &next.group) {
        (Some(before), Some(after)) => return before == after,
        (None, None) => {}
        _ => return false,
    }
    match (top.inverses.last(), next.inverses.as_slice()) {
        // Typing: the new run starts right after the last scalar of the previous run, and both
        // sides of the join are text or both are white space (a word is one entry).
        (
            Some(Inverse::DeleteRun {
                text_id: before_text,
                run_id,
                scalars,
                typing: Some(before),
            }),
            [Inverse::DeleteRun {
                text_id: after_text,
                typing: Some(after),
                ..
            }],
        ) => {
            before_text == after_text
                && after.left == AtomRef::Atom(AtomId::new(*run_id, scalars - 1))
                && before.ends_with_space == after.starts_with_space
        }
        // Deleting: a backspace removes the atom to the left of the previous deletion, and a
        // forward delete removes at the same position.
        (
            Some(Inverse::RestoreText { anchor: before, .. }),
            [Inverse::RestoreText {
                anchor: after,
                last_atom,
                ..
            }],
        ) => {
            before.text_id == after.text_id
                && (last_atom.map(AtomRef::Atom) == Some(before.left) || after.left == before.left)
        }
        _ => false,
    }
}

impl UndoStack {
    /// Whether `undo` has an entry to replay.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether `redo` has an entry to replay.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Number of entries currently on the undo stack (`ADR-0029` Item 10).
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// Number of entries currently on the redo stack (`ADR-0029` Item 10).
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// Closes the current undo group (so subsequent edits cannot merge into the top entry) and
    /// returns the monotonic identifier of the top undo entry, or `0` if the undo stack is empty
    /// (`ADR-0029` Item 10).
    pub fn undo_mark(&mut self) -> u64 {
        self.close_group();
        self.undo.last().map_or(0, |entry| entry.id)
    }

    /// Highest monotonic undo entry identifier evicted due to the 1,000-entry cap (`0` if none).
    pub fn max_evicted_id(&self) -> u64 {
        self.max_evicted_id
    }

    /// Ends the current undo entry so the next recorded transaction starts a new one.
    pub fn close_group(&mut self) {
        self.boundary = true;
    }

    fn push_undo_entry(&mut self, mut entry: UndoEntry) {
        entry.id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.undo.push(Arc::new(entry));
        if self.undo.len() > MAX_ENTRIES {
            let evicted = self.undo.remove(0);
            self.max_evicted_id = self.max_evicted_id.max(evicted.id);
        }
    }

    /// Records the inverses of one committed local transaction.
    pub(crate) fn record(&mut self, metadata: &TransactionMetadata, inverses: Vec<Inverse>) {
        if self.replaying.is_none() {
            // Any new local change ends what could be redone, whether or not it has an inverse.
            self.redo.clear();
            if self.undo.is_empty() {
                // Nothing is left that could name an older atom.
                self.aliases = Arc::default();
            }
        }
        for inverse in &inverses {
            match inverse {
                Inverse::RetireCreated { component_id } => {
                    self.created.insert(*component_id);
                }
                Inverse::RestoreField {
                    operation,
                    for_another: true,
                    ..
                } => {
                    self.brought_back.insert(*operation);
                }
                _ => {}
            }
        }
        if inverses.is_empty() {
            return;
        }
        let entry = UndoEntry {
            id: 0,
            inverses,
            group: metadata.undo_group.clone(),
        };
        match self.replaying {
            Some(Replay::Undo) => push_redo_entry(&mut self.redo, entry),
            Some(Replay::Redo) => self.push_undo_entry(entry),
            None => {
                if !metadata.undoable {
                    return;
                }
                let joins =
                    !self.boundary && self.undo.last().is_some_and(|top| continues(top, &entry));
                self.boundary = false;
                match self.undo.last_mut() {
                    Some(top) if joins => Arc::make_mut(top).inverses.extend(entry.inverses),
                    _ => self.push_undo_entry(entry),
                }
            }
        }
    }

    /// The intervals that stand for `interval` now: itself, and the runs that an undo or a redo
    /// inserted in place of its atoms, transitively. `staged` holds the aliases of the replay in
    /// flight, which are recorded only when it commits.
    fn targets_of(
        &self,
        interval: AtomInterval,
        staged: &[(OperationId, Alias)],
    ) -> Vec<AtomInterval> {
        let mut targets = vec![interval];
        let mut next = 0;
        while next < targets.len() {
            let run_id = targets[next].run_id;
            let start = targets[next].start_scalar;
            let end = start + targets[next].scalar_count;
            next += 1;
            let recorded = self.aliases.get(&run_id).into_iter().flatten().copied();
            let in_flight = staged
                .iter()
                .filter(|(source, _)| *source == run_id)
                .map(|(_, alias)| *alias);
            let found: Vec<Alias> = recorded.chain(in_flight).collect();
            for alias in found {
                let from = alias.start.max(start);
                let to = (alias.start + alias.count).min(end);
                if from < to {
                    targets.push(AtomInterval {
                        run_id: alias.run_id,
                        start_scalar: alias.run_start + (from - alias.start),
                        scalar_count: to - from,
                    });
                }
            }
        }
        targets
    }

    /// The atom that stands for `atom` now: the atom itself, or the atom of the run that the
    /// newest undo or redo inserted in its place, transitively. `staged` holds the aliases of the
    /// replay in flight.
    fn current_atom(&self, atom: AtomRef, staged: &[(OperationId, Alias)]) -> AtomRef {
        let AtomRef::Atom(mut id) = atom else {
            return atom;
        };
        loop {
            let recorded = self.aliases.get(&id.run_id).into_iter().flatten().copied();
            let in_flight = staged
                .iter()
                .filter(|(source, _)| *source == id.run_id)
                .map(|(_, alias)| *alias);
            let newest = recorded.chain(in_flight).rfind(|alias| {
                alias.start <= id.scalar_offset && id.scalar_offset < alias.start + alias.count
            });
            match newest {
                Some(alias) => {
                    id = AtomId::new(
                        alias.run_id,
                        alias.run_start + (id.scalar_offset - alias.start),
                    );
                }
                None => return AtomRef::Atom(id),
            }
        }
    }
}

fn deferred_chunked_to_single_commit(
    chunked: crate::command::DeferredChunkedCommitResult,
) -> DeferredCommitResult {
    let last = chunked
        .changes
        .last()
        .expect("chunked commit yields at least one change");
    DeferredCommitResult {
        change_id: last.id(),
        outbound_change: last.canonical_bytes().to_vec(),
        patches: chunked.patches,
        created: chunked.created,
    }
}

impl DocumentRuntime {
    /// Whether `undo` has an entry to replay.
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.undo.is_empty()
    }

    /// Whether `redo` has an entry to replay.
    pub fn can_redo(&self) -> bool {
        !self.undo_stack.redo.is_empty()
    }

    /// Number of entries currently on the undo stack (`ADR-0029` Item 10).
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.undo_depth()
    }

    /// Number of entries currently on the redo stack (`ADR-0029` Item 10).
    pub fn redo_depth(&self) -> usize {
        self.undo_stack.redo_depth()
    }

    /// Closes the current undo group so subsequent edits cannot merge into the entry at or below
    /// the mark, and returns the top undo entry's monotonic identifier (`0` if the undo stack is
    /// empty) (`ADR-0029` Item 10).
    pub fn undo_mark(&mut self) -> u64 {
        self.undo_stack.undo_mark()
    }

    /// Ends the current undo entry: the next local transaction starts a new one. A host calls
    /// this after a pause in typing; the runtime has no clock.
    pub fn close_undo_group(&mut self) {
        self.undo_stack.boundary = true;
    }

    /// Moves the undo and redo stacks of `previous` into this runtime, for a host that replaces
    /// the runtime of one live session: to catch up from a snapshot, or to author with another
    /// actor. What the session wrote with the actor of `previous` stays its own work. What another session writes with the same actor, before or after, is not.
    ///
    /// Returns `false`, and leaves both runtimes as they are, when this runtime does not hold
    /// every change that the session authored in `previous`. The entries would then name
    /// operations that this runtime lacks, or that a later change could reuse.
    pub fn adopt_undo_history(&mut self, previous: &mut DocumentRuntime) -> bool {
        if self.document_id != previous.document_id || self.scope_id != previous.scope_id {
            return false;
        }
        let last_of = |runtime: &DocumentRuntime, actor: ActorId| {
            runtime
                .graph
                .version()
                .actor_max
                .get(&actor)
                .copied()
                .unwrap_or(0)
        };
        let last = last_of(previous, previous.actor_id);
        // The changes of one actor are a chain, so the last one of a range stands for the range.
        let holds_every_change = previous
            .undo_stack
            .former_work
            .iter()
            .flat_map(|(actor, ranges)| ranges.iter().map(|(_, through)| (*actor, *through)))
            .chain((last > 0).then_some((previous.actor_id, last)))
            .all(|(actor, sequence)| {
                previous.graph.change_id_for_actor_clock(actor, sequence)
                    == self.graph.change_id_for_actor_clock(actor, sequence)
            });
        if !holds_every_change {
            return false;
        }
        let mut stack = std::mem::take(&mut previous.undo_stack);
        if previous.actor_id != self.actor_id {
            if last > stack.authored_after {
                stack
                    .former_work
                    .entry(previous.actor_id)
                    .or_default()
                    .push((stack.authored_after, last));
            }
            stack.authored_after = last_of(self, self.actor_id);
        }
        self.undo_stack = stack;
        true
    }

    /// Replays every undo entry strictly above `mark_id` until the top undo entry equals
    /// `mark_id` (or the undo stack is empty when `mark_id == 0`) (`ADR-0029` Item 10).
    ///
    /// Returns [`CollabError::UndoMarkEvicted`] if the mark was evicted by the 1,000-entry ring
    /// buffer cap, [`CollabError::UndoMarkStale`] if `mark_id > 0` is no longer present in the
    /// undo stack, or an empty result (0 changes) if already at `mark_id`.
    pub fn undo_to_mark(&mut self, mark_id: u64) -> Result<UndoToMarkResult> {
        let deferred = self.undo_to_mark_deferred_hash(mark_id)?;
        let state_hash = self.state_hash()?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash twin of [`Self::undo_to_mark`] (`ADR-0029` Item 10).
    pub fn undo_to_mark_deferred_hash(&mut self, mark_id: u64) -> Result<DeferredUndoToMarkResult> {
        self.undo_to_mark_gated_deferred_hash(
            mark_id,
            crate::budget::BudgetLimit::LocalReserve,
            false,
            |_| Ok::<(), std::convert::Infallible>(()),
        )
        .map_err(|err| match err {
            crate::command::StagedCommitError::Runtime(error) => error,
            crate::command::StagedCommitError::ConflictingDefinitions => {
                unreachable!("refuse_conflicting_definitions is false")
            }
            crate::command::StagedCommitError::Persist(never) => match never {},
        })
    }

    /// Persist-before-install twin of [`Self::undo_to_mark`] for relay thin sessions (`ADR-0029`
    /// Item 10). Runs all inverse replays atomically on a shadow copy, invokes `persist` once with
    /// all produced [`ChangeRecord`]s (skipping `persist` when already at `mark_id` / no-op), and
    /// installs the state only after `persist` returns `Ok(())`.
    pub fn undo_to_mark_gated<E>(
        &mut self,
        mark_id: u64,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<UndoToMarkResult, crate::command::StagedCommitError<E>> {
        let deferred = self.undo_to_mark_gated_deferred_hash(
            mark_id,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )?;
        let state_hash = self
            .state_hash()
            .map_err(crate::command::StagedCommitError::Runtime)?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash, persist-before-install twin of [`Self::undo_to_mark`] (`ADR-0029` Item 10).
    pub fn undo_to_mark_gated_deferred_hash<E>(
        &mut self,
        mark_id: u64,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredUndoToMarkResult, crate::command::StagedCommitError<E>> {
        use crate::command::StagedCommitError;
        self.clear_last_error();
        if let Err(error) = self.ensure_not_sealed() {
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        if (mark_id > 0 && mark_id <= self.undo_stack.max_evicted_id)
            || (mark_id == 0 && self.undo_stack.max_evicted_id > 0)
        {
            let error = CollabError::UndoMarkEvicted;
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        if mark_id > 0 && !self.undo_stack.undo.iter().any(|entry| entry.id == mark_id) {
            let error = CollabError::UndoMarkStale;
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        let already_at_mark = (mark_id == 0 && self.undo_stack.undo.is_empty())
            || self
                .undo_stack
                .undo
                .last()
                .is_some_and(|entry| entry.id == mark_id);
        if already_at_mark {
            return Ok(DeferredUndoToMarkResult {
                mark_id,
                change_ids: Vec::new(),
                changes: Vec::new(),
                patches: Vec::new(),
                can_undo: self.can_undo(),
                can_redo: self.can_redo(),
                undo_depth: self.undo_depth(),
                redo_depth: self.redo_depth(),
            });
        }

        let mut shadow = self.clone();
        shadow.open_transactions.clear();
        let mut all_records: Vec<Arc<ChangeRecord>> = Vec::new();
        let mut all_change_ids: Vec<ChangeId> = Vec::new();
        let mut all_changes: Vec<Vec<u8>> = Vec::new();
        let mut all_patches: Vec<Patch> = Vec::new();

        while shadow
            .undo_stack
            .undo
            .last()
            .is_some_and(|entry| entry.id > mark_id)
        {
            let Some(entry) = shadow.undo_stack.undo.pop() else {
                break;
            };
            match shadow.replay_entry_for_mark(&entry, budget_limit, refuse_conflicting_definitions)
            {
                Ok(Some((records, patches))) => {
                    for rec in records {
                        all_change_ids.push(rec.id());
                        all_changes.push(rec.canonical_bytes().to_vec());
                        all_records.push(rec);
                    }
                    all_patches.extend(patches);
                }
                Ok(None) => continue,
                Err(error) => {
                    if let StagedCommitError::Runtime(ref rt_err) = error {
                        if let Some(detail) = shadow.last_error_detail.clone() {
                            self.record_error_detail(detail);
                        } else {
                            self.ensure_error_detail(rt_err);
                        }
                    }
                    return Err(error);
                }
            }
        }

        if !all_records.is_empty() {
            let next_proj_rev = self
                .projection
                .revision
                .checked_add(all_records.len() as u64)
                .ok_or_else(|| {
                    self.ensure_error_detail(&CollabError::RevisionExhausted);
                    StagedCommitError::Runtime(CollabError::RevisionExhausted)
                })?;
            persist(&all_records).map_err(StagedCommitError::Persist)?;
            self.next_sequence = shadow.next_sequence;
            self.revision = shadow.revision;
            self.projection.revision = next_proj_rev;
            self.graph = shadow.graph;
            self.component_kernel = shadow.component_kernel;
            self.texts = shadow.texts;
            self.comments = shadow.comments;
            self.rebuild_base = shadow.rebuild_base;
            self.queued_remote_changes = shadow.queued_remote_changes;
            self.snapshot_cache = shadow.snapshot_cache;
            self.dependency_journal = shadow.dependency_journal;
            self.budget_upper = shadow.budget_upper;
            self.undo_stack = shadow.undo_stack;
        } else {
            self.undo_stack = shadow.undo_stack;
        }

        Ok(DeferredUndoToMarkResult {
            mark_id,
            change_ids: all_change_ids,
            changes: all_changes,
            patches: all_patches,
            can_undo: self.can_undo(),
            can_redo: self.can_redo(),
            undo_depth: self.undo_depth(),
            redo_depth: self.redo_depth(),
        })
    }

    fn replay_entry_for_mark<E>(
        &mut self,
        entry: &UndoEntry,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
    ) -> std::result::Result<StagedUndoRecords, crate::command::StagedCommitError<E>> {
        use crate::command::StagedCommitError;
        let handle_counter = self.next_transaction_handle;
        let handle = self
            .begin_transaction_with_budget(
                TransactionMetadata {
                    origin: "undo".into(),
                    undo_group: entry.group.clone(),
                    ..TransactionMetadata::default()
                },
                budget_limit,
            )
            .map_err(StagedCommitError::Runtime)?;
        let mut aliases: Vec<(OperationId, Alias)> = Vec::new();
        let executed = match self.replay_steps(Replay::Undo, handle, entry, &mut aliases) {
            Ok(executed) => executed,
            Err(error) => {
                let _ = self.abort(handle);
                self.next_transaction_handle = handle_counter;
                return Err(StagedCommitError::Runtime(error));
            }
        };
        if !executed {
            let _ = self.abort(handle);
            self.next_transaction_handle = handle_counter;
            return Ok(None);
        }
        self.undo_stack.replaying = Some(Replay::Undo);
        let committed = self.commit_transaction_chunked_gated_with_remap(
            handle,
            refuse_conflicting_definitions,
            |_| Ok::<(), E>(()),
        );
        self.undo_stack.replaying = None;
        match committed {
            Ok((result, remap)) => {
                if !aliases.is_empty() {
                    let recorded = Arc::make_mut(&mut self.undo_stack.aliases);
                    for (source, mut alias) in aliases {
                        if let Some(ref remap) = remap {
                            alias.run_id = remap.op(alias.run_id);
                        }
                        recorded.entry(source).or_default().push(alias);
                    }
                }
                self.undo_stack.boundary = true;
                Ok(Some((result.changes, result.patches)))
            }
            Err(error) => {
                let _ = self.abort(handle);
                self.next_transaction_handle = handle_counter;
                Err(error)
            }
        }
    }

    /// Undoes the newest entry of the undo stack as one transaction and returns its commit, or
    /// `None` when there is nothing to undo. An entry that has nothing left to revert is dropped
    /// and the entry below it is tried.
    pub fn undo(&mut self) -> Result<Option<CommitResult>> {
        match self.undo_deferred_hash()? {
            Some(deferred) => {
                let state_hash = self.state_hash()?;
                Ok(Some(deferred.with_state_hash(state_hash)))
            }
            None => Ok(None),
        }
    }

    /// Deferred-hash variant of [`Self::undo`]: commits the inverse transaction without computing
    /// a canonical `KernelStateHash` snapshot digest. Callers can query [`Self::state_hash`] on
    /// demand and obtain the exact same canonical hash as [`Self::undo`].
    pub fn undo_deferred_hash(&mut self) -> Result<Option<DeferredCommitResult>> {
        self.replay_deferred_hash(Replay::Undo)
    }

    /// Redoes the newest entry of the redo stack as one transaction and returns its commit, or
    /// `None` when there is nothing to redo.
    pub fn redo(&mut self) -> Result<Option<CommitResult>> {
        match self.redo_deferred_hash()? {
            Some(deferred) => {
                let state_hash = self.state_hash()?;
                Ok(Some(deferred.with_state_hash(state_hash)))
            }
            None => Ok(None),
        }
    }

    /// Deferred-hash variant of [`Self::redo`]: commits the redo transaction without computing
    /// a canonical `KernelStateHash` snapshot digest. Callers can query [`Self::state_hash`] on
    /// demand and obtain the exact same canonical hash as [`Self::redo`].
    pub fn redo_deferred_hash(&mut self) -> Result<Option<DeferredCommitResult>> {
        self.replay_deferred_hash(Replay::Redo)
    }

    /// Persist-before-install variant of [`Self::undo`]: stages the inverse transaction under
    /// `budget_limit`, runs `persist` before installing the staged change, and restores the
    /// popped undo entry if `persist` fails so transient provider errors never lose user undo
    /// state.
    pub fn undo_gated<E>(
        &mut self,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnMut(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<CommitResult>, crate::command::StagedCommitError<E>> {
        match self.undo_gated_deferred_hash(
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )? {
            Some(deferred) => {
                let state_hash = self
                    .state_hash()
                    .map_err(crate::command::StagedCommitError::Runtime)?;
                Ok(Some(deferred.with_state_hash(state_hash)))
            }
            None => Ok(None),
        }
    }

    pub fn undo_gated_deferred_hash<E>(
        &mut self,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnMut(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<DeferredCommitResult>, crate::command::StagedCommitError<E>>
    {
        self.replay_gated_deferred_hash(
            Replay::Undo,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )
    }

    /// Persist-before-install variant of [`Self::redo`].
    pub fn redo_gated<E>(
        &mut self,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnMut(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<CommitResult>, crate::command::StagedCommitError<E>> {
        match self.redo_gated_deferred_hash(
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )? {
            Some(deferred) => {
                let state_hash = self
                    .state_hash()
                    .map_err(crate::command::StagedCommitError::Runtime)?;
                Ok(Some(deferred.with_state_hash(state_hash)))
            }
            None => Ok(None),
        }
    }

    pub fn redo_gated_deferred_hash<E>(
        &mut self,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnMut(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<DeferredCommitResult>, crate::command::StagedCommitError<E>>
    {
        self.replay_gated_deferred_hash(
            Replay::Redo,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )
    }

    /// Undoes the newest entry of the undo stack as one logical transaction (splitting across
    /// chained chunks when the inverse exceeds single-change limits) and returns all committed
    /// changes, or `None` when there is nothing to undo (`ADR-0029` Item 7).
    pub fn undo_chunked(&mut self) -> Result<Option<crate::command::ChunkedCommitResult>> {
        match self.undo_chunked_deferred_hash()? {
            Some(deferred) => {
                let state_hash = self.state_hash()?;
                Ok(Some(deferred.with_state_hash(state_hash)))
            }
            None => Ok(None),
        }
    }

    /// Deferred-hash variant of [`Self::undo_chunked`].
    pub fn undo_chunked_deferred_hash(
        &mut self,
    ) -> Result<Option<crate::command::DeferredChunkedCommitResult>> {
        self.replay_chunked_gated_deferred_hash(
            Replay::Undo,
            crate::budget::BudgetLimit::LocalReserve,
            false,
            |_| Ok::<(), std::convert::Infallible>(()),
        )
        .map_err(|err| match err {
            crate::command::StagedCommitError::Runtime(error) => error,
            crate::command::StagedCommitError::ConflictingDefinitions => {
                unreachable!("refuse_conflicting_definitions is false")
            }
            crate::command::StagedCommitError::Persist(never) => match never {},
        })
    }

    /// Redoes the newest entry of the redo stack as one logical transaction (splitting across
    /// chained chunks when the inverse exceeds single-change limits) and returns all committed
    /// changes, or `None` when there is nothing to redo (`ADR-0029` Item 7).
    pub fn redo_chunked(&mut self) -> Result<Option<crate::command::ChunkedCommitResult>> {
        match self.redo_chunked_deferred_hash()? {
            Some(deferred) => {
                let state_hash = self.state_hash()?;
                Ok(Some(deferred.with_state_hash(state_hash)))
            }
            None => Ok(None),
        }
    }

    /// Deferred-hash variant of [`Self::redo_chunked`].
    pub fn redo_chunked_deferred_hash(
        &mut self,
    ) -> Result<Option<crate::command::DeferredChunkedCommitResult>> {
        self.replay_chunked_gated_deferred_hash(
            Replay::Redo,
            crate::budget::BudgetLimit::LocalReserve,
            false,
            |_| Ok::<(), std::convert::Infallible>(()),
        )
        .map_err(|err| match err {
            crate::command::StagedCommitError::Runtime(error) => error,
            crate::command::StagedCommitError::ConflictingDefinitions => {
                unreachable!("refuse_conflicting_definitions is false")
            }
            crate::command::StagedCommitError::Persist(never) => match never {},
        })
    }

    /// Persist-before-install chunked variant of [`Self::undo`]: commits all chunks atomically
    /// and restores the popped undo entry on any commit or persistence failure.
    pub fn undo_chunked_gated<E>(
        &mut self,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnMut(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<
        Option<crate::command::ChunkedCommitResult>,
        crate::command::StagedCommitError<E>,
    > {
        match self.undo_chunked_gated_deferred_hash(
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )? {
            Some(deferred) => {
                let state_hash = self
                    .state_hash()
                    .map_err(crate::command::StagedCommitError::Runtime)?;
                Ok(Some(deferred.with_state_hash(state_hash)))
            }
            None => Ok(None),
        }
    }

    /// Deferred-hash, persist-before-install chunked variant of [`Self::undo`].
    pub fn undo_chunked_gated_deferred_hash<E>(
        &mut self,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnMut(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<
        Option<crate::command::DeferredChunkedCommitResult>,
        crate::command::StagedCommitError<E>,
    > {
        self.replay_chunked_gated_deferred_hash(
            Replay::Undo,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )
    }

    /// Persist-before-install chunked variant of [`Self::redo`]: commits all chunks atomically
    /// and restores the popped redo entry on any commit or persistence failure.
    pub fn redo_chunked_gated<E>(
        &mut self,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnMut(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<
        Option<crate::command::ChunkedCommitResult>,
        crate::command::StagedCommitError<E>,
    > {
        match self.redo_chunked_gated_deferred_hash(
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )? {
            Some(deferred) => {
                let state_hash = self
                    .state_hash()
                    .map_err(crate::command::StagedCommitError::Runtime)?;
                Ok(Some(deferred.with_state_hash(state_hash)))
            }
            None => Ok(None),
        }
    }

    /// Deferred-hash, persist-before-install chunked variant of [`Self::redo`].
    pub fn redo_chunked_gated_deferred_hash<E>(
        &mut self,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnMut(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<
        Option<crate::command::DeferredChunkedCommitResult>,
        crate::command::StagedCommitError<E>,
    > {
        self.replay_chunked_gated_deferred_hash(
            Replay::Redo,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )
    }

    fn replay_gated_deferred_hash<E>(
        &mut self,
        mode: Replay,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        mut persist: impl FnMut(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<DeferredCommitResult>, crate::command::StagedCommitError<E>>
    {
        self.replay_chunked_gated_deferred_hash(
            mode,
            budget_limit,
            refuse_conflicting_definitions,
            |records| {
                for record in records {
                    persist(record)?;
                }
                Ok(())
            },
        )
        .map(|opt| opt.map(deferred_chunked_to_single_commit))
    }

    fn replay_deferred_hash(&mut self, mode: Replay) -> Result<Option<DeferredCommitResult>> {
        self.replay_chunked_gated_deferred_hash(
            mode,
            crate::budget::BudgetLimit::LocalReserve,
            false,
            |_| Ok::<(), std::convert::Infallible>(()),
        )
        .map(|opt| opt.map(deferred_chunked_to_single_commit))
        .map_err(|err| match err {
            crate::command::StagedCommitError::Runtime(error) => error,
            crate::command::StagedCommitError::ConflictingDefinitions => {
                unreachable!("refuse_conflicting_definitions is false")
            }
            crate::command::StagedCommitError::Persist(never) => match never {},
        })
    }

    fn replay_chunked_gated_deferred_hash<E>(
        &mut self,
        mode: Replay,
        budget_limit: crate::budget::BudgetLimit,
        refuse_conflicting_definitions: bool,
        mut persist: impl FnMut(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<
        Option<crate::command::DeferredChunkedCommitResult>,
        crate::command::StagedCommitError<E>,
    > {
        use crate::command::StagedCommitError;
        self.clear_last_error();
        if let Err(error) = self.ensure_not_sealed() {
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        let origin = match mode {
            Replay::Undo => "undo",
            Replay::Redo => "redo",
        };
        loop {
            let entry = match mode {
                Replay::Undo => self.undo_stack.undo.pop(),
                Replay::Redo => self.undo_stack.redo.pop(),
            };
            let Some(entry) = entry else {
                return Ok(None);
            };
            let handle_counter = self.next_transaction_handle;
            let handle = match self.begin_transaction_with_budget(
                TransactionMetadata {
                    origin: origin.into(),
                    undo_group: entry.group.clone(),
                    ..TransactionMetadata::default()
                },
                budget_limit,
            ) {
                Ok(handle) => handle,
                Err(error) => {
                    match mode {
                        Replay::Undo => self.undo_stack.undo.push(entry),
                        Replay::Redo => self.undo_stack.redo.push(entry),
                    }
                    self.ensure_error_detail(&error);
                    return Err(StagedCommitError::Runtime(error));
                }
            };
            let mut aliases: Vec<(OperationId, Alias)> = Vec::new();
            match self.replay_steps(mode, handle, &entry, &mut aliases) {
                Ok(true) => {}
                Ok(false) => {
                    let _ = self.abort(handle);
                    self.next_transaction_handle = handle_counter;
                    continue;
                }
                Err(error) => {
                    let _ = self.abort(handle);
                    self.next_transaction_handle = handle_counter;
                    match mode {
                        Replay::Undo => self.undo_stack.undo.push(entry),
                        Replay::Redo => self.undo_stack.redo.push(entry),
                    }
                    self.ensure_error_detail(&error);
                    return Err(StagedCommitError::Runtime(error));
                }
            }
            self.undo_stack.replaying = Some(mode);
            let committed = self.commit_transaction_chunked_gated_with_remap(
                handle,
                refuse_conflicting_definitions,
                &mut persist,
            );
            self.undo_stack.replaying = None;
            match committed {
                Ok((result, remap)) => {
                    if !aliases.is_empty() {
                        let recorded = Arc::make_mut(&mut self.undo_stack.aliases);
                        for (source, mut alias) in aliases {
                            if let Some(ref remap) = remap {
                                alias.run_id = remap.op(alias.run_id);
                            }
                            recorded.entry(source).or_default().push(alias);
                        }
                    }
                    // The next edit does not join the entry below the one that was replayed.
                    self.undo_stack.boundary = true;
                    return Ok(Some(result));
                }
                Err(error) => {
                    let _ = self.abort(handle);
                    self.next_transaction_handle = handle_counter;
                    // Never discard a popped undo/redo entry when commit fails.
                    match mode {
                        Replay::Undo => self.undo_stack.undo.push(entry),
                        Replay::Redo => self.undo_stack.redo.push(entry),
                    }
                    return Err(error);
                }
            }
        }
    }

    /// Runs the inverses of `entry`, newest first, as steps of the open transaction `handle`.
    /// Each step is computed from the text as the transaction sees it at that moment. Returns
    /// whether any step ran.
    fn replay_steps(
        &mut self,
        mode: Replay,
        handle: TransactionHandle,
        entry: &UndoEntry,
        aliases: &mut Vec<(OperationId, Alias)>,
    ) -> Result<bool> {
        let mut executed = false;
        // The components that this entry created: they are retired as a whole, so their own
        // placement and field inverses are not replayed one by one.
        let retiring: BTreeSet<ComponentId> = entry
            .inverses
            .iter()
            .filter_map(|inverse| match inverse {
                Inverse::RetireCreated { component_id } => Some(*component_id),
                _ => None,
            })
            .collect();
        // The registers where this entry wrote over a value of another actor.
        let overwritten: BTreeSet<FieldRegister> = entry
            .inverses
            .iter()
            .filter_map(|inverse| match inverse {
                Inverse::RestoreField {
                    component_id,
                    field,
                    key,
                    previous_operation: Some(operation),
                    ..
                } if !self.is_own_operation(*operation) => {
                    Some((*component_id, field.clone(), key.clone()))
                }
                _ => None,
            })
            .collect();
        // What the steps of this replay did so far, which the committed state does not show yet.
        let mut moved: BTreeMap<ComponentId, Standing> = BTreeMap::new();
        // The value that each step wrote back, and whether it is a value of another actor.
        let mut written: BTreeMap<FieldRegister, (MarkValue, bool)> = BTreeMap::new();
        // The children of each target that a step of this replay placed into or took from.
        let mut lists: BTreeMap<PlacementTarget, Vec<ComponentId>> = BTreeMap::new();
        for inverse in entry.inverses.iter().rev() {
            match inverse {
                Inverse::DeleteRun {
                    text_id,
                    run_id,
                    scalars,
                    ..
                } => {
                    if self.text_owner_is_tombstoned(*text_id, &moved) {
                        continue;
                    }
                    let targets = self.undo_stack.targets_of(
                        AtomInterval {
                            run_id: *run_id,
                            start_scalar: 0,
                            scalar_count: *scalars,
                        },
                        aliases,
                    );
                    let mut ranges: Vec<(usize, usize)> =
                        match self.text_in_transaction(handle, *text_id) {
                            Some(state) => targets
                                .iter()
                                .flat_map(|target| state.visible_ranges_of_interval(target))
                                .collect(),
                            None => Vec::new(),
                        };
                    // From the end of the text to its start, so that a deletion does not move the
                    // ranges that are still to delete.
                    ranges.sort_unstable_by(|left, right| right.cmp(left));
                    for (start, count) in ranges {
                        self.execute(
                            handle,
                            Command::DeleteText {
                                text_id: *text_id,
                                start_scalar: start,
                                end_scalar: start + count,
                            },
                        )?;
                        executed = true;
                    }
                }
                Inverse::RestoreText {
                    anchor,
                    pieces,
                    marks,
                    ..
                } => {
                    if self.text_owner_is_tombstoned(anchor.text_id, &moved) {
                        continue;
                    }
                    // The content goes back right after the atom that stood before it, or after
                    // the atom that stands for that one now. The atom that followed it is not
                    // used: text that an undo or a redo inserted again sits in front of the old
                    // atoms, so counting up to an old atom counts too much.
                    let position = TextAnchor {
                        text_id: anchor.text_id,
                        left: self.undo_stack.current_atom(anchor.left, aliases),
                        right: anchor.right,
                        association: AnchorAssociation::BeforeConcurrent,
                    };
                    let mut index = match self.text_in_transaction(handle, anchor.text_id) {
                        Some(state) => match state.resolve_anchor_scalar(&position) {
                            Ok(index) => index,
                            Err(_) => continue,
                        },
                        None => continue,
                    };
                    let first = index;
                    for piece in pieces {
                        match piece {
                            RestoredPiece::Text { text, sources } => {
                                let before_inverses = self
                                    .open_transactions
                                    .get(&handle)
                                    .map_or(0, |tx| tx.inverses.len());
                                self.execute(
                                    handle,
                                    Command::InsertText {
                                        text_id: anchor.text_id,
                                        scalar_index: index,
                                        text: text.clone(),
                                    },
                                )?;
                                let inserted_runs =
                                    self.inserted_runs_since(handle, before_inverses)?;
                                let mut run_idx = 0usize;
                                let mut run_offset = 0u32;
                                let mut total_scalars = 0usize;
                                for source in sources {
                                    let mut src_offset = source.start_scalar;
                                    let mut remaining = source.scalar_count;
                                    while remaining > 0 {
                                        let &(run_id, run_scalars) = inserted_runs
                                            .get(run_idx)
                                            .ok_or(CollabError::UnsupportedUndo(
                                                "restored text scalars exceeded inserted runs",
                                            ))?;
                                        let avail = run_scalars - run_offset;
                                        let take = remaining.min(avail);
                                        aliases.push((
                                            source.run_id,
                                            Alias {
                                                start: src_offset,
                                                count: take,
                                                run_id,
                                                run_start: run_offset,
                                            },
                                        ));
                                        src_offset += take;
                                        remaining -= take;
                                        run_offset += take;
                                        total_scalars += take as usize;
                                        if run_offset == run_scalars {
                                            run_idx += 1;
                                            run_offset = 0;
                                        }
                                    }
                                }
                                index += total_scalars;
                            }
                            RestoredPiece::Inline {
                                kind,
                                value,
                                source,
                            } => {
                                self.execute(
                                    handle,
                                    Command::InsertInline {
                                        text_id: anchor.text_id,
                                        scalar_index: index,
                                        kind: *kind,
                                        value: value.clone(),
                                    },
                                )?;
                                let run_id = self.last_inserted_run(handle)?;
                                aliases.push((
                                    *source,
                                    Alias {
                                        start: 0,
                                        count: 1,
                                        run_id,
                                        run_start: 0,
                                    },
                                ));
                                index += 1;
                            }
                        }
                        executed = true;
                    }
                    // The restored content shows exactly the marks that it showed when it was
                    // deleted. A span that reaches over the place also covers the new atoms, so
                    // what the content shows now is compared, key by key, with what was
                    // recorded: a mark that is missing is written and a mark that was not there
                    // is cleared.
                    let fixes: Vec<Command> = {
                        let causal = AuthoringCausalContext::new(
                            &self.graph,
                            self.actor_id,
                            self.next_sequence,
                        );
                        match self.text_in_transaction(handle, anchor.text_id) {
                            Some(state) if first < index => {
                                let mut keys: BTreeSet<String> = state
                                    .marks()
                                    .iter()
                                    .map(|record| record.span.key.clone())
                                    .collect();
                                keys.extend(marks.iter().map(|mark| mark.key.clone()));
                                let mut fixes = Vec::new();
                                for key in keys {
                                    let shown = mark_parts(state, &key, first, index, &causal);
                                    let mut cuts: BTreeSet<usize> = shown
                                        .iter()
                                        .flat_map(|(from, to, _)| [*from, *to])
                                        .collect();
                                    for mark in marks.iter().filter(|mark| mark.key == key) {
                                        cuts.insert((first + mark.start).min(index));
                                        cuts.insert((first + mark.end).min(index));
                                    }
                                    let cuts: Vec<usize> = cuts.into_iter().collect();
                                    for pair in cuts.windows(2) {
                                        let (from, to) = (pair[0], pair[1]);
                                        let current = shown
                                            .iter()
                                            .find(|(start, end, _)| *start <= from && to <= *end)
                                            .and_then(|(_, _, value)| value.clone());
                                        let wanted = marks
                                            .iter()
                                            .find(|mark| {
                                                mark.key == key
                                                    && first + mark.start <= from
                                                    && to <= first + mark.end
                                            })
                                            .map(|mark| mark.value.clone());
                                        if current == wanted {
                                            continue;
                                        }
                                        fixes.push(match wanted {
                                            Some(value) => Command::SetMark {
                                                text_id: anchor.text_id,
                                                start_scalar: from,
                                                end_scalar: to,
                                                key: key.clone(),
                                                value,
                                                boundary_mode: MarkBoundaryMode::Fixed,
                                            },
                                            None => Command::ClearMark {
                                                text_id: anchor.text_id,
                                                start_scalar: from,
                                                end_scalar: to,
                                                key: key.clone(),
                                                boundary_mode: MarkBoundaryMode::Fixed,
                                            },
                                        });
                                    }
                                }
                                fixes
                            }
                            _ => Vec::new(),
                        }
                    };
                    for command in fixes {
                        self.execute(handle, command)?;
                    }
                }
                Inverse::RestoreMarks {
                    text_id,
                    key,
                    written,
                    boundary_mode,
                    parts,
                } => {
                    if self.text_owner_is_tombstoned(*text_id, &moved) {
                        continue;
                    }
                    // An explicit boundary needs associations that the inverse does not hold.
                    let mode = match boundary_mode {
                        MarkBoundaryMode::Explicit => MarkBoundaryMode::Fixed,
                        other => *other,
                    };
                    for part in parts {
                        // The range of the part now, and the pieces of it where the value that the
                        // command wrote still shows: what another actor wrote over it stays.
                        let pieces: Vec<(usize, usize)> = {
                            let causal = AuthoringCausalContext::new(
                                &self.graph,
                                self.actor_id,
                                self.next_sequence,
                            );
                            // The part runs from its first atom to its last, or to the atoms
                            // that stand for them now.
                            let first = self
                                .undo_stack
                                .current_atom(AtomRef::Atom(part.first), aliases);
                            let last = self
                                .undo_stack
                                .current_atom(AtomRef::Atom(part.last), aliases);
                            match self.text_in_transaction(handle, *text_id) {
                                Some(state) => {
                                    let start = state.resolve_anchor_scalar(&TextAnchor {
                                        text_id: *text_id,
                                        left: AtomRef::Start,
                                        right: first,
                                        association: AnchorAssociation::AfterConcurrent,
                                    });
                                    let end = state.resolve_anchor_scalar(&TextAnchor {
                                        text_id: *text_id,
                                        left: last,
                                        right: AtomRef::End,
                                        association: AnchorAssociation::BeforeConcurrent,
                                    });
                                    match (start, end) {
                                        (Ok(start), Ok(end)) if start < end => {
                                            mark_parts(state, key, start, end, &causal)
                                                .into_iter()
                                                .filter(|(_, _, value)| value == written)
                                                .map(|(from, to, _)| (from, to))
                                                .collect()
                                        }
                                        _ => Vec::new(),
                                    }
                                }
                                None => Vec::new(),
                            }
                        };
                        for (start, end) in pieces {
                            let command = match &part.previous {
                                Some(value) => Command::SetMark {
                                    text_id: *text_id,
                                    start_scalar: start,
                                    end_scalar: end,
                                    key: key.clone(),
                                    value: value.clone(),
                                    boundary_mode: mode,
                                },
                                None => Command::ClearMark {
                                    text_id: *text_id,
                                    start_scalar: start,
                                    end_scalar: end,
                                    key: key.clone(),
                                    boundary_mode: mode,
                                },
                            };
                            self.execute(handle, command)?;
                            executed = true;
                        }
                    }
                }
                Inverse::RestoreField {
                    component_id,
                    field,
                    key,
                    written: mine,
                    previous,
                    operation,
                    previous_operation,
                    ..
                } => {
                    let register = (*component_id, field.clone(), key.clone());
                    if (retiring.contains(component_id) && !overwritten.contains(&register))
                        || self.standing(*component_id, &moved) == Some(Standing::Tombstoned)
                    {
                        continue;
                    }
                    // What another actor wrote over the author's value stays, also when it is the
                    // same value.
                    let (current, of_another) = match written.get(&register) {
                        Some(shown) => shown.clone(),
                        None => {
                            let Some(component) =
                                self.component_kernel.generic_component(*component_id)
                            else {
                                continue;
                            };
                            let visible = match key {
                                Some(key) => component.visible_map_value(field, key),
                                None => component.visible_value(field),
                            };
                            (
                                visible.cloned().map_or(MarkValue::Clear, MarkValue::Set),
                                self.written_by_another(
                                    component,
                                    field,
                                    key.as_deref(),
                                    mine,
                                    *operation,
                                ),
                            )
                        }
                    };
                    if current != *mine || of_another {
                        continue;
                    }
                    self.execute(
                        handle,
                        Command::SetField {
                            component_id: *component_id,
                            field: field.clone(),
                            key: key.clone(),
                            value: previous.clone(),
                        },
                    )?;
                    let brings_back = previous_operation
                        .is_some_and(|operation| !self.is_own_operation(operation));
                    if brings_back {
                        if let Some(Inverse::RestoreField { for_another, .. }) = self
                            .open_transactions
                            .get_mut(&handle)
                            .and_then(|transaction| transaction.inverses.last_mut())
                        {
                            *for_another = true;
                        }
                    }
                    written.insert(register, (previous.clone(), brings_back));
                    executed = true;
                }
                Inverse::Placement {
                    component_id,
                    operation,
                    inverse,
                } => {
                    let standing = self.standing(*component_id, &moved);
                    // A placement of another actor after the author's, or concurrent with it,
                    // stays.
                    if self.placed_by_another_since(*component_id, *operation) {
                        continue;
                    }
                    match inverse {
                        PlacementInverse::Remove { into, tombstone } => {
                            if retiring.contains(component_id)
                                || standing != Some(Standing::Attached(into.clone()))
                            {
                                continue;
                            }
                            let (command, next) = if *tombstone {
                                // Retiring a component that this session created keeps the rule
                                // of the undo of a creation. The redo of a tombstone that the
                                // author asked for does not.
                                if mode == Replay::Undo
                                    && self.undo_stack.created.contains(component_id)
                                    && self.holds_foreign_content(
                                        *component_id,
                                        &retiring,
                                        &overwritten,
                                        &mut lists,
                                    )
                                {
                                    continue;
                                }
                                (
                                    Command::TombstoneComponent {
                                        component_id: *component_id,
                                    },
                                    Standing::Tombstoned,
                                )
                            } else {
                                (
                                    Command::DetachComponent {
                                        component_id: *component_id,
                                    },
                                    Standing::Detached,
                                )
                            };
                            self.execute(handle, command)?;
                            self.note_placement(*component_id, &standing, None, &mut lists);
                            moved.insert(*component_id, next);
                            executed = true;
                        }
                        PlacementInverse::MoveBack { into, from } => {
                            if standing != Some(Standing::Attached(into.clone())) {
                                continue;
                            }
                            let (before, after, index) =
                                self.neighbours(from, *component_id, &mut lists);
                            self.execute(
                                handle,
                                Command::MoveComponent {
                                    component_id: *component_id,
                                    target: from.target.clone(),
                                    before,
                                    after,
                                },
                            )?;
                            self.note_placement(
                                *component_id,
                                &standing,
                                Some((&from.target, index)),
                                &mut lists,
                            );
                            moved.insert(*component_id, Standing::Attached(from.target.clone()));
                            executed = true;
                        }
                        PlacementInverse::Reattach { from, descendants } => {
                            if standing != Some(Standing::Detached) {
                                continue;
                            }
                            let (before, after, index) =
                                self.neighbours(from, *component_id, &mut lists);
                            self.execute(
                                handle,
                                Command::AttachComponent {
                                    component_id: *component_id,
                                    target: from.target.clone(),
                                    before,
                                    after,
                                },
                            )?;
                            self.note_placement(
                                *component_id,
                                &standing,
                                Some((&from.target, index)),
                                &mut lists,
                            );
                            moved.insert(*component_id, Standing::Attached(from.target.clone()));
                            executed = true;
                            // The detach detached the attached descendants too: each goes back
                            // to its slot, parents first, unless something placed it since.
                            for (descendant, position) in descendants {
                                let standing = self.standing(*descendant, &moved);
                                if standing != Some(Standing::Detached) {
                                    continue;
                                }
                                let (before, after, index) =
                                    self.neighbours(position, *descendant, &mut lists);
                                self.execute(
                                    handle,
                                    Command::AttachComponent {
                                        component_id: *descendant,
                                        target: position.target.clone(),
                                        before,
                                        after,
                                    },
                                )?;
                                self.note_placement(
                                    *descendant,
                                    &standing,
                                    Some((&position.target, index)),
                                    &mut lists,
                                );
                                moved.insert(
                                    *descendant,
                                    Standing::Attached(position.target.clone()),
                                );
                            }
                        }
                        PlacementInverse::Restore { from, descendants } => {
                            if standing != Some(Standing::Tombstoned) {
                                continue;
                            }
                            let (before, after, index) =
                                self.neighbours(from, *component_id, &mut lists);
                            self.execute(
                                handle,
                                Command::RestoreComponent {
                                    component_id: *component_id,
                                    target: from.target.clone(),
                                    before,
                                    after,
                                },
                            )?;
                            self.note_placement(
                                *component_id,
                                &standing,
                                Some((&from.target, index)),
                                &mut lists,
                            );
                            moved.insert(*component_id, Standing::Attached(from.target.clone()));
                            executed = true;
                            // The restore of the kernel attaches again the descendants that
                            // nothing placed since the tombstone (ADR-0022 decision 8.3), and
                            // skips the others. A descendant that this actor placed since, and
                            // that is detached again now, goes back to its slot here, and so do
                            // the descendants below it, which the kernel left detached with it.
                            // The kernel reads the cascade of the latest tombstone, which is
                            // not always the one that this inverse was recorded for (a redo
                            // tombstones the component again).
                            let since = self
                                .latest_own_tombstone(*component_id)
                                .unwrap_or(*operation);
                            let mut attached_here: BTreeSet<ComponentId> = BTreeSet::new();
                            for (descendant, position) in descendants {
                                let standing = self.standing(*descendant, &moved);
                                let below_one = matches!(
                                    &position.target,
                                    PlacementTarget::ComponentSlot { parent, .. }
                                        if attached_here.contains(parent)
                                );
                                if standing != Some(Standing::Detached)
                                    || !(below_one || self.placed_by_self_after(*descendant, since))
                                {
                                    continue;
                                }
                                let (before, after, index) =
                                    self.neighbours(position, *descendant, &mut lists);
                                self.execute(
                                    handle,
                                    Command::AttachComponent {
                                        component_id: *descendant,
                                        target: position.target.clone(),
                                        before,
                                        after,
                                    },
                                )?;
                                self.note_placement(
                                    *descendant,
                                    &standing,
                                    Some((&position.target, index)),
                                    &mut lists,
                                );
                                moved.insert(
                                    *descendant,
                                    Standing::Attached(position.target.clone()),
                                );
                                attached_here.insert(*descendant);
                            }
                        }
                    }
                }
                Inverse::RetireCreated { component_id } => {
                    // A component that is not attached is not visible: it is left as it is.
                    if !matches!(
                        self.standing(*component_id, &moved),
                        Some(Standing::Attached(_))
                    ) || self.holds_foreign_content(
                        *component_id,
                        &retiring,
                        &overwritten,
                        &mut lists,
                    ) {
                        continue;
                    }
                    self.execute(
                        handle,
                        Command::TombstoneComponent {
                            component_id: *component_id,
                        },
                    )?;
                    let standing = self.standing(*component_id, &moved);
                    self.note_placement(*component_id, &standing, None, &mut lists);
                    moved.insert(*component_id, Standing::Tombstoned);
                    executed = true;
                }
            }
        }
        Ok(executed)
    }

    /// Where `component_id` stands for the replay in flight: what an earlier step of the replay
    /// did to it, or its lifecycle in the committed state.
    fn standing(
        &self,
        component_id: ComponentId,
        moved: &BTreeMap<ComponentId, Standing>,
    ) -> Option<Standing> {
        if let Some(standing) = moved.get(&component_id) {
            return Some(standing.clone());
        }
        match self.component_kernel.placement_lifecycle(component_id)? {
            ComponentLifecycleState::Attached { target, .. } => Some(Standing::Attached(target)),
            ComponentLifecycleState::Detached => Some(Standing::Detached),
            ComponentLifecycleState::Tombstoned => Some(Standing::Tombstoned),
        }
    }

    /// The children of `target` for the replay in flight: as the steps of the replay left them,
    /// or as the committed state holds them.
    fn children_in_replay<'a>(
        &self,
        target: &PlacementTarget,
        lists: &'a mut BTreeMap<PlacementTarget, Vec<ComponentId>>,
    ) -> &'a mut Vec<ComponentId> {
        lists.entry(target.clone()).or_insert_with(|| {
            self.component_kernel
                .placement_children(target)
                .unwrap_or(&[])
                .to_vec()
        })
    }

    /// The neighbours to place `component_id` between, back at `position`, and its index among
    /// the other children: after its nearest earlier sibling that is still a child of the
    /// target, or, when none of those is left, before its nearest later sibling that is still
    /// there. Both neighbours come from the children of the target as the replay sees them, so
    /// they are adjacent.
    fn neighbours(
        &self,
        position: &Position,
        component_id: ComponentId,
        lists: &mut BTreeMap<PlacementTarget, Vec<ComponentId>>,
    ) -> (BlockRef, BlockRef, usize) {
        let children: Vec<ComponentId> = self
            .children_in_replay(&position.target, lists)
            .iter()
            .copied()
            .filter(|child| *child != component_id)
            .collect();
        let after_index = position
            .left
            .iter()
            .find_map(|left| children.iter().position(|child| child == left))
            .map(|index| index + 1)
            .or_else(|| {
                position
                    .right
                    .iter()
                    .find_map(|right| children.iter().position(|child| child == right))
            })
            .unwrap_or(if position.left.is_empty() {
                0
            } else {
                children.len()
            });
        let before = match after_index.checked_sub(1) {
            Some(index) => BlockRef::Component(children[index]),
            None => BlockRef::Start,
        };
        let after = children
            .get(after_index)
            .map_or(BlockRef::End, |child| BlockRef::Component(*child));
        (before, after, after_index)
    }

    /// Notes what a step of the replay did to the children lists: the component left the target
    /// it stood in, and, when `placed` names one, entered that target at that index.
    fn note_placement(
        &self,
        component_id: ComponentId,
        stood: &Option<Standing>,
        placed: Option<(&PlacementTarget, usize)>,
        lists: &mut BTreeMap<PlacementTarget, Vec<ComponentId>>,
    ) {
        if let Some(Standing::Attached(target)) = stood {
            self.children_in_replay(target, lists)
                .retain(|child| *child != component_id);
        }
        if let Some((target, index)) = placed {
            let children = self.children_in_replay(target, lists);
            children.retain(|child| *child != component_id);
            let index = index.min(children.len());
            children.insert(index, component_id);
        }
    }

    /// Whether another actor placed the component after the operation `since`, or concurrently
    /// with it.
    fn placed_by_another_since(&self, component_id: ComponentId, since: OperationId) -> bool {
        let causal = crate::causal::GraphCausalContext::new(&self.graph);
        self.component_kernel
            .explicit_placement_log()
            .values()
            .any(|entry| {
                entry.component_id == component_id
                    && !self.is_own_operation(entry.operation_id)
                    && !causal.operation_happens_before(entry.operation_id, since)
            })
    }

    /// Whether this session placed the component after its own operation `since`.
    fn placed_by_self_after(&self, component_id: ComponentId, since: OperationId) -> bool {
        let causal = crate::causal::GraphCausalContext::new(&self.graph);
        self.component_kernel
            .explicit_placement_log()
            .values()
            .any(|entry| {
                entry.component_id == component_id
                    && self.is_own_operation(entry.operation_id)
                    && causal.operation_happens_before(since, entry.operation_id)
            })
    }

    /// The latest tombstone of the component by this session: the one that the restore of the
    /// kernel takes its cascade from, when no other actor tombstoned the component later.
    fn latest_own_tombstone(&self, component_id: ComponentId) -> Option<OperationId> {
        // One session writes one change after another, so its operations are totally ordered.
        let causal = crate::causal::GraphCausalContext::new(&self.graph);
        self.component_kernel
            .explicit_placement_log()
            .values()
            .filter(|entry| {
                entry.component_id == component_id
                    && self.is_own_operation(entry.operation_id)
                    && matches!(entry.action, PlacementAction::Tombstone)
            })
            .map(|entry| entry.operation_id)
            .reduce(|latest, operation| {
                if causal.operation_happens_before(latest, operation) {
                    operation
                } else {
                    latest
                }
            })
    }

    /// Whether the operation is this session's own work, authored with its current actor or with
    /// an earlier one.
    fn is_own_operation(&self, operation: OperationId) -> bool {
        let stack = &self.undo_stack;
        let authored = (operation.actor_id == self.actor_id
            && operation.actor_sequence > stack.authored_after)
            || stack
                .former_work
                .get(&operation.actor_id)
                .is_some_and(|ranges| {
                    ranges.iter().any(|(after, through)| {
                        (*after < operation.actor_sequence)
                            && (operation.actor_sequence <= *through)
                    })
                });
        authored && !stack.brought_back.contains(&operation)
    }

    /// Whether a surviving write of another actor, other than `operation`, holds `value` in the
    /// field, or in its entry `key`.
    fn written_by_another(
        &self,
        component: &GenericComponent,
        field: &str,
        key: Option<&str>,
        value: &MarkValue,
        operation: OperationId,
    ) -> bool {
        register_of(component, field, key).is_some_and(|register| {
            register.candidates().iter().any(|candidate| {
                candidate.value() == value
                    && candidate.operation_id() != operation
                    && !self.is_own_operation(candidate.operation_id())
            })
        })
    }

    /// Whether retiring the component would hide something that an undo must not hide: a child
    /// that this replay does not retire, or work of another actor in the component or in anything
    /// below it. A block that stays because of such work keeps every container above it.
    fn holds_foreign_content(
        &self,
        component_id: ComponentId,
        retiring: &BTreeSet<ComponentId>,
        overwritten: &BTreeSet<FieldRegister>,
        lists: &mut BTreeMap<PlacementTarget, Vec<ComponentId>>,
    ) -> bool {
        let mut pending = vec![component_id];
        while let Some(current) = pending.pop() {
            if self.has_work_of_another(current)
                || overwritten.iter().any(|(owner, _, _)| *owner == current)
            {
                return true;
            }
            // The slots that hold a child now, and those that got one back in this replay.
            let mut targets: BTreeSet<PlacementTarget> = self
                .component_kernel
                .placement_slots_of(current)
                .unwrap_or_default()
                .into_iter()
                .collect();
            targets.extend(
                lists
                    .keys()
                    .filter(|target| {
                        matches!(
                            target,
                            PlacementTarget::ComponentSlot { parent, .. } if *parent == current
                        )
                    })
                    .cloned(),
            );
            for target in targets {
                for child in self.children_in_replay(&target, lists).iter() {
                    if !retiring.contains(child) {
                        return true;
                    }
                    pending.push(*child);
                }
            }
        }
        false
    }

    /// Whether the component itself holds a field value of another actor, text or a mark of
    /// another actor in one of its texts, or a comment on one of its texts.
    fn has_work_of_another(&self, component_id: ComponentId) -> bool {
        let Some(component) = self.component_kernel.generic_component(component_id) else {
            return false;
        };
        let foreign = |register: &ProfileRegister| {
            register
                .candidates()
                .iter()
                .any(|candidate| !self.is_own_operation(candidate.operation_id()))
        };
        let foreign_field = component.fields().values().any(|state| match state {
            GenericFieldState::Value(register) => foreign(register),
            GenericFieldState::Map(entries) => entries.values().any(foreign),
        });
        foreign_field
            || component.owned_resources().values().any(|text_id| {
                let foreign_text = self.texts.as_map().get(text_id).is_some_and(|state| {
                    state
                        .operation_ids()
                        .any(|operation| !self.is_own_operation(operation))
                });
                let commented = self
                    .comments
                    .as_map()
                    .values()
                    .any(|thread| thread.anchor().start.text_id == *text_id);
                foreign_text || commented
            })
    }

    /// All runs that the last step of the open transaction inserted (starting from `before_len` in
    /// `transaction.inverses`), each paired with its scalar count. When `Command::InsertText`
    /// splits a payload exceeding `MAX_INSERT_RUN_BYTES_V1` across `K >= 2` `TextInsertRun` ops,
    /// every chunk run is returned in insertion order.
    fn inserted_runs_since(
        &self,
        handle: TransactionHandle,
        before_len: usize,
    ) -> Result<Vec<(OperationId, u32)>> {
        let Some(slice) = self
            .open_transactions
            .get(&handle)
            .and_then(|transaction| transaction.inverses.get(before_len..))
        else {
            return Err(CollabError::UnsupportedUndo(
                "a restored insertion reported no run",
            ));
        };
        if slice.is_empty() {
            return Err(CollabError::UnsupportedUndo(
                "a restored insertion reported no run",
            ));
        }
        let mut runs = Vec::with_capacity(slice.len());
        for inverse in slice {
            match inverse {
                Inverse::DeleteRun {
                    run_id, scalars, ..
                } if *scalars > 0 => runs.push((*run_id, *scalars)),
                _ => {
                    return Err(CollabError::UnsupportedUndo(
                        "a restored insertion reported a non-run inverse",
                    ));
                }
            }
        }
        Ok(runs)
    }

    /// The run that the last step of the open transaction inserted: the step recorded it as the
    /// run that its own inverse deletes.
    fn last_inserted_run(&self, handle: TransactionHandle) -> Result<OperationId> {
        match self
            .open_transactions
            .get(&handle)
            .and_then(|transaction| transaction.inverses.last())
        {
            Some(Inverse::DeleteRun { run_id, .. }) => Ok(*run_id),
            _ => Err(CollabError::UnsupportedUndo(
                "a restored insertion reported no run",
            )),
        }
    }

    /// The text as the open transaction `handle` sees it: the staged entry when a step of the
    /// transaction wrote the text, the live one otherwise.
    fn text_in_transaction(
        &self,
        handle: TransactionHandle,
        text_id: TextId,
    ) -> Option<&ProductionTextState> {
        self.open_transactions
            .get(&handle)
            .and_then(|transaction| transaction.stage.texts.entries.get(&text_id))
            .or_else(|| self.texts.as_map().get(&text_id))
            .map(|entry| &**entry)
    }

    /// A text of a tombstoned component takes no write (ADR-0018 section 2), and nothing of it is
    /// visible, so an inverse on it has nothing to revert. `moved` holds what the replay in
    /// flight did to components so far.
    fn text_owner_is_tombstoned(
        &self,
        text_id: TextId,
        moved: &BTreeMap<ComponentId, Standing>,
    ) -> bool {
        self.component_kernel
            .owned_text_owner(text_id)
            .and_then(|owner| self.standing(owner, moved))
            == Some(Standing::Tombstoned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_types::ActorId;

    fn test_runtime() -> DocumentRuntime {
        DocumentRuntime::new(
            DocumentId::from_bytes([0x11; 16]),
            ScopeId::from_bytes([0x22; 16]),
            ActorId::from_bytes([0x33; 16]),
        )
    }

    fn seed_edits(runtime: &mut DocumentRuntime) -> TextId {
        let create = runtime
            .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
            .expect("create root text");
        let text_id = create
            .created
            .iter()
            .find_map(|item| match item {
                CreatedIdentity::RootText(id) => Some(*id),
                _ => None,
            })
            .expect("root text id");
        runtime.close_undo_group();
        runtime
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "Hello ArcaNine".to_owned(),
                }],
            )
            .expect("insert text");
        runtime.close_undo_group();
        runtime
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::SetMark {
                    text_id,
                    start_scalar: 0,
                    end_scalar: 5,
                    key: "core.bold".to_owned(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Expanding,
                }],
            )
            .expect("set mark");
        runtime.close_undo_group();
        runtime
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::DeleteText {
                    text_id,
                    start_scalar: 6,
                    end_scalar: 14,
                }],
            )
            .expect("delete text");
        text_id
    }

    #[test]
    fn undo_and_redo_deferred_hash_skip_hashing_and_match_eager_byte_for_byte() {
        let mut eager = test_runtime();
        let mut deferred = test_runtime();

        // Empty stacks return None without hashing.
        crate::counters::reset();
        assert!(deferred.undo_deferred_hash().expect("empty undo").is_none());
        assert!(deferred.redo_deferred_hash().expect("empty redo").is_none());
        let empty_counts = crate::counters::read();
        assert_eq!(empty_counts.state_hashes, 0);
        assert_eq!(empty_counts.snapshot_encodes, 0);

        let text_id = seed_edits(&mut eager);
        let deferred_text_id = seed_edits(&mut deferred);
        assert_eq!(text_id, deferred_text_id);

        // Step through 3 undos (delete, mark, insert) and verify 0 hashes + byte-identical results.
        for step in 0..3 {
            let eager_undo = eager
                .undo()
                .expect("eager undo")
                .expect("eager undo commit");

            crate::counters::reset();
            let deferred_undo = deferred
                .undo_deferred_hash()
                .expect("deferred undo")
                .expect("deferred undo commit");
            let counts = crate::counters::read();
            assert_eq!(
                counts.state_hashes, 0,
                "undo_deferred_hash step {step} must not compute state_hash"
            );
            assert_eq!(
                counts.snapshot_encodes, 0,
                "undo_deferred_hash step {step} must not encode a snapshot"
            );
            assert!(!deferred.has_cached_snapshot());

            assert_eq!(deferred_undo.change_id, eager_undo.change_id);
            assert_eq!(deferred_undo.outbound_change, eager_undo.outbound_change);
            assert_eq!(deferred_undo.patches, eager_undo.patches);
            assert_eq!(deferred_undo.created, eager_undo.created);
            assert_eq!(deferred.visible_text(text_id), eager.visible_text(text_id));
            assert_eq!(
                deferred.state_hash().expect("deferred hash"),
                eager_undo.state_hash,
            );
        }

        // Step through 3 redos and verify 0 hashes + byte-identical results.
        for step in 0..3 {
            let eager_redo = eager
                .redo()
                .expect("eager redo")
                .expect("eager redo commit");

            crate::counters::reset();
            let deferred_redo = deferred
                .redo_deferred_hash()
                .expect("deferred redo")
                .expect("deferred redo commit");
            let counts = crate::counters::read();
            assert_eq!(
                counts.state_hashes, 0,
                "redo_deferred_hash step {step} must not compute state_hash"
            );
            assert_eq!(
                counts.snapshot_encodes, 0,
                "redo_deferred_hash step {step} must not encode a snapshot"
            );
            assert!(!deferred.has_cached_snapshot());

            assert_eq!(deferred_redo.change_id, eager_redo.change_id);
            assert_eq!(deferred_redo.outbound_change, eager_redo.outbound_change);
            assert_eq!(deferred_redo.patches, eager_redo.patches);
            assert_eq!(deferred_redo.created, eager_redo.created);
            assert_eq!(deferred.visible_text(text_id), eager.visible_text(text_id));
            assert_eq!(
                deferred.state_hash().expect("deferred hash"),
                eager_redo.state_hash,
            );
        }
    }

    #[test]
    fn m1a_restored_piece_over_256kib_aliases_all_split_runs_with_zero_orphans() {
        let mut rt = test_runtime();
        let created = rt
            .transact(TransactionMetadata::default(), &[Command::CreateRootText])
            .expect("create root text");
        let text_id = match created.created.as_slice() {
            [CreatedIdentity::RootText(id)] => *id,
            other => panic!("unexpected created: {other:?}"),
        };

        // Insert 400 KiB via single InsertText (splits into 256 KiB + 144 KiB runs).
        let payload: String = (0..409_600)
            .map(|i| if i < 262_144 { 'a' } else { 'b' })
            .collect();
        rt.transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: payload.clone(),
            }],
        )
        .expect("insert 400 KiB");
        rt.close_undo_group();
        assert_eq!(rt.visible_text(text_id).len(), 409_600);

        // Delete all 400 KiB; capture the original intervals and combine them into one
        // RestoredPiece::Text > 256 KiB to exercise the multi-run split path inside replay_steps.
        rt.transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id,
                start_scalar: 0,
                end_scalar: 409_600,
            }],
        )
        .expect("delete 400 KiB");
        assert_eq!(rt.visible_text(text_id), "");

        // Coalesce the top RestoreText's pieces into one 400 KiB RestoredPiece::Text so
        // replay_steps must split Command::InsertText across K=2 TextInsertRun ops and alias
        // every source slice onto its exact chunk op_j and chunk-local offset.
        {
            let top = Arc::make_mut(rt.undo_stack.undo.last_mut().expect("delete entry"));
            for inv in &mut top.inverses {
                if let Inverse::RestoreText { pieces, .. } = inv {
                    let mut combined_text = String::new();
                    let mut combined_sources = Vec::new();
                    for piece in pieces.drain(..) {
                        if let RestoredPiece::Text { text, sources } = piece {
                            combined_text.push_str(&text);
                            combined_sources.extend(sources);
                        }
                    }
                    assert!(combined_text.len() > collab_types::MAX_INSERT_RUN_BYTES_V1);
                    pieces.push(RestoredPiece::Text {
                        text: combined_text,
                        sources: combined_sources,
                    });
                }
            }
        }

        // First undo restores all 400 KiB (splitting into K=2 runs).
        rt.undo().expect("undo delete").expect("undo delete commit");
        assert_eq!(rt.visible_text(text_id), payload);

        // Second undo must delete ALL 400 KiB (both runs) leaving 0 orphaned scalars.
        rt.undo().expect("undo insert").expect("undo insert commit");
        assert_eq!(
            rt.visible_text(text_id).len(),
            0,
            "second undo must remove all 400 KiB with 0 orphaned scalars"
        );
    }
}
