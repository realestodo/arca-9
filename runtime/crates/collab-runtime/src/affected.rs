//! Affected-entry capture for command and remote-apply diffs (RM4.2 item 1 split; RM4.5 R3).
//!
//! A diff compares values captured before an apply with the state after it. The text and comment
//! layer captures exactly the entries that the operations name. The component layer captures the
//! generic components that operations 129 and 130 touch, the visible cells of the dataset rows
//! that operations 130 write, the registry hashes before an operation 131, and whether an
//! operation 128 is present (the placement states are derived by the caller from the change
//! graph, because they are the output of the placement reducer).

use super::*;
use crate::overlay::MaterializedRefs;
use crate::patches::cell_row;
use crate::views::{row_cells, RowCells};
use collab_snapshot::kernel::{ComponentKernelMetadata, GenericComponent};

/// Growth fingerprint of a text state: operations only ever add runs, deletion
/// coverage (which strictly reduces the visible scalar count), marks, and inline atoms, so
/// the tuple changes iff the state changed. Used by the scoped diff to detect
/// a mark-only (non-visible) change without cloning the state for `Eq`.
pub(crate) type TextFingerprint = (usize, usize, usize, usize);

pub(crate) fn text_fingerprint(state: &ProductionTextState) -> TextFingerprint {
    (
        state.runs_len(),
        state.scalar_len(),
        state.marks().len(),
        state.inline_count(),
    )
}

pub(crate) struct BeforeText {
    pub(crate) visible: String,
    pub(crate) fingerprint: TextFingerprint,
    /// The handle of the entry before the apply, which the marks diff reads as the state before.
    /// The stores hold `Arc` entries and a staged write clones the entry it touches, so holding the
    /// handle copies nothing.
    pub(crate) entry: TextEntry,
}

/// The definition hashes of the registry of `kernel`.
pub(crate) fn registry_hashes(kernel: &ComponentKernelMetadata) -> BTreeSet<[u8; 32]> {
    kernel
        .registry()
        .entries()
        .map(|entry| entry.definition().hash())
        .collect()
}

/// The component-layer values captured before an apply (ADR-0022 decision 9). The keys of each map
/// are the entries that the diff visits, so a component that no operation touched is never read.
#[derive(Default)]
pub(crate) struct ComponentBefore {
    /// The components that the apply created (operation 129).
    pub(crate) created: BTreeSet<ComponentId>,
    /// The visible cells of each dataset row that an operation 130 writes, before the apply. A
    /// dataset is never cloned: only the rows that are written are captured.
    pub(crate) rows: BTreeMap<(ComponentId, String), RowCells>,
    /// The generic components that operations 129 and 130 touch, before the apply. `None` for a
    /// component that did not exist.
    pub(crate) generic: BTreeMap<ComponentId, Option<GenericComponent>>,
    /// The definition hashes of the registry before the first operation 131 of the apply.
    pub(crate) registry: Option<BTreeSet<[u8; 32]>>,
    /// Whether an operation 128 is present. The caller then derives the placement states.
    pub(crate) placement: bool,
    /// The components that operations 128 name. A reorder is attributed to them first when the
    /// state difference alone cannot say which sibling moved.
    pub(crate) placed: BTreeSet<ComponentId>,
}

impl ComponentBefore {
    /// Captures what `operations` can change, against `kernel` as it is right before they apply.
    /// `first_index` is the operation index of the first operation, so a creating operation 129 is
    /// named by its OperationId (ADR-0022 decision 2.1).
    pub(crate) fn capture_operations(
        &mut self,
        kernel: &ComponentKernelMetadata,
        actor_id: collab_types::ActorId,
        actor_sequence: u64,
        first_index: u32,
        operations: &[Operation],
    ) {
        for (offset, operation) in operations.iter().enumerate() {
            match operation {
                Operation::MergeBarrier
                | Operation::RootTextCreate
                | Operation::TextInsertRun(_)
                | Operation::TextInsertInline(_)
                | Operation::TextDeleteAtoms(_)
                | Operation::TextMarkSpan(_)
                | Operation::CommentCreate(_)
                | Operation::CommentAppendMessage(_)
                | Operation::CommentSetStatus(_) => {}
                Operation::ComponentPlacement(op) => {
                    self.placement = true;
                    self.placed.insert(op.component_id);
                }
                // A created component has no visible state before creation.
                Operation::ComponentCreate(_) => {
                    let creating = u32::try_from(offset)
                        .ok()
                        .and_then(|offset| first_index.checked_add(offset))
                        .and_then(|index| OperationId::new(actor_id, actor_sequence, index).ok());
                    if let Some(component_id) =
                        creating.and_then(|id| collab_history::component_id_for_create(id).ok())
                    {
                        self.created.insert(component_id);
                        self.generic.entry(component_id).or_insert(None);
                    }
                }
                Operation::ComponentSetField(op) => {
                    let row = cell_row(&op.field, op.key.as_deref());
                    if kernel.dataset(op.component_id).is_some() {
                        // A dataset cell write captures its row only; a dataset is never cloned.
                        if let Some(row) = row {
                            self.rows
                                .entry((op.component_id, row.clone()))
                                .or_insert_with(|| row_cells(kernel, op.component_id, &row));
                        }
                    } else {
                        self.generic
                            .entry(op.component_id)
                            .or_insert_with(|| kernel.generic_component(op.component_id).cloned());
                        // The dataset may be created earlier in the same change: its row had no
                        // visible cell before the change.
                        if let Some(row) = row {
                            self.rows.entry((op.component_id, row)).or_default();
                        }
                    }
                }
                Operation::RegistryAppend(_) => {
                    if self.registry.is_none() {
                        self.registry = Some(registry_hashes(kernel));
                    }
                }
                Operation::ScopePolicySet(_) => {
                    self.placement = true;
                }
            }
        }
    }
}

/// Pre-apply values of exactly the entries the promoted records can mutate,
/// captured against the live materialized state right before each record
/// applies. Texts capture the visible string (what the diff actually compares)
/// plus a growth fingerprint instead of a full state clone; the component layer
/// is [`ComponentBefore`]; comments are small records that are cloned for direct `Eq`.
#[derive(Default)]
pub(crate) struct AffectedBefore {
    pub(crate) texts: BTreeMap<TextId, Option<BeforeText>>,
    pub(crate) comments: BTreeMap<CommentId, Option<CommentThread>>,
    pub(crate) component: ComponentBefore,
}

/// The OperationId of the operation at `index` of `record`.
pub(crate) fn operation_id_at(record: &ChangeRecord, index: usize) -> Option<OperationId> {
    let body = record.body();
    OperationId::new(
        body.actor_id(),
        body.actor_sequence(),
        u32::try_from(index).ok()?,
    )
    .ok()
}

/// The CommentId of the operation 80 at `index` of `record`, derived from its OperationId.
pub(crate) fn created_comment_id(record: &ChangeRecord, index: usize) -> Option<CommentId> {
    collab_history::comment_id_for_create(operation_id_at(record, index)?).ok()
}

impl AffectedBefore {
    pub(crate) fn capture_record(&mut self, record: &ChangeRecord, refs: MaterializedRefs<'_>) {
        for (index, operation) in record.body().operations().iter().enumerate() {
            match operation {
                Operation::TextInsertRun(op) => self.capture_text(op.text_id, &refs),
                Operation::TextInsertInline(op) => self.capture_text(op.text_id, &refs),
                Operation::TextDeleteAtoms(op) => self.capture_text(op.text_id, &refs),
                Operation::TextMarkSpan(op) => self.capture_text(op.text_id, &refs),
                Operation::CommentCreate(_) => {
                    if let Some(comment_id) = created_comment_id(record, index) {
                        self.capture_comment(comment_id, &refs);
                    }
                }
                Operation::CommentAppendMessage(op) => self.capture_comment(op.comment_id, &refs),
                Operation::CommentSetStatus(op) => self.capture_comment(op.comment_id, &refs),
                _ => {}
            }
        }
        let body = record.body();
        self.component.capture_operations(
            refs.component_kernel,
            body.actor_id(),
            body.actor_sequence(),
            0,
            body.operations(),
        );
    }

    /// Captures the thread `comment_id` as it is before the record applies (once per record set).
    fn capture_comment(&mut self, comment_id: CommentId, refs: &MaterializedRefs<'_>) {
        self.comments.entry(comment_id).or_insert_with(|| {
            refs.comments
                .get(&comment_id)
                .map(|thread| (**thread).clone())
        });
    }

    pub(crate) fn capture_text(&mut self, text_id: TextId, refs: &MaterializedRefs<'_>) {
        self.texts.entry(text_id).or_insert_with(|| {
            refs.texts.get(&text_id).map(|state| BeforeText {
                visible: state.visible_text(),
                fingerprint: text_fingerprint(state),
                entry: std::sync::Arc::clone(state),
            })
        });
    }
}

/// The text and comment entries that the promoted records name. The component layer needs no key
/// set: [`ComponentBefore`] holds exactly the components that operations touched.
#[derive(Default)]
pub(crate) struct AffectedKeys {
    pub(crate) texts: BTreeSet<TextId>,
    pub(crate) comments: BTreeSet<CommentId>,
    /// Whether a promoted record holds an operation 128: the placement states are then derived
    /// before and after the apply.
    pub(crate) placement: bool,
}

/// Collect the text and comment entries that the promoted records can change, from their
/// operation targets. Used to scope the patch diff to edit size. Over-approximation is safe:
/// unaffected entries diff to no change, so a superset yields the same patches as the full diff.
pub(crate) fn affected_keys_from_records(
    graph: &ChangeGraph,
    promoted: &[ChangeId],
) -> AffectedKeys {
    let mut affected = AffectedKeys::default();
    for id in promoted {
        let Some(record) = graph.record(id) else {
            continue;
        };
        affected.add_record(record);
    }
    affected
}

impl AffectedKeys {
    /// Adds the entries that `record` can change, from its operation targets.
    pub(crate) fn add_record(&mut self, record: &ChangeRecord) {
        for (index, operation) in record.body().operations().iter().enumerate() {
            match operation {
                Operation::TextInsertRun(op) => {
                    self.texts.insert(op.text_id);
                }
                Operation::TextInsertInline(op) => {
                    self.texts.insert(op.text_id);
                }
                Operation::TextDeleteAtoms(op) => {
                    self.texts.insert(op.text_id);
                }
                Operation::TextMarkSpan(op) => {
                    self.texts.insert(op.text_id);
                }
                Operation::CommentCreate(_) => {
                    if let Some(comment_id) = created_comment_id(record, index) {
                        self.comments.insert(comment_id);
                    }
                }
                Operation::CommentAppendMessage(op) => {
                    self.comments.insert(op.comment_id);
                }
                Operation::CommentSetStatus(op) => {
                    self.comments.insert(op.comment_id);
                }
                Operation::ComponentPlacement(_) | Operation::ScopePolicySet(_) => {
                    self.placement = true
                }
                Operation::MergeBarrier
                | Operation::RootTextCreate
                | Operation::ComponentCreate(_)
                | Operation::ComponentSetField(_)
                | Operation::RegistryAppend(_) => {}
            }
        }
    }
}
