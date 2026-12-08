//! Staged changes and their incremental validation (RM4.6 P3, BK5).
//!
//! Commit, undo, and remote apply stage a change before they install it: the texts and comments in
//! an overlay of `Arc` entries (`overlay.rs`), the kernel stores in the layers of the kernel, and the
//! placement reducer in place with the entries it received recorded, so a failed change is undone by
//! dropping the overlays and removing those entries through the reducer, newest first. There is no
//! whole-runtime clone and no rollback capture.
//!
//! The validation is incremental. The admission rules of each operation run when it applies; what
//! the full validation of a snapshot would prove for the entries the change touched runs here, over
//! those entries only; and every global invariant holds by construction:
//!
//! * the frontier, the actor clock, the dependency topology, and the quarantine are the change
//!   graph's own, which admits a record only when its dependencies are accepted;
//! * the placement reduction is the reducer's, which P2 proved equal to the batch reduction for
//!   every delivery order, and which maintains it entry by entry;
//! * rules O1 and O1a are checked per operation at apply (`require_creation_before` and
//!   `require_text_creation_before`);
//! * the ownership partition of the texts (every text is a root text or an owned text, once) holds
//!   because an operation 36 and an operation 129 write their texts in the step that creates them;
//! * no budget is checked here (ADR-0022 decision 8.5, rule B-1): a valid, causally ready change is
//!   never refused because a count, the values, or the bytes of the state reached a budget. The
//!   budgets bind local authoring (rule B-2, `budget.rs`), the relay (rule B-3), and the admission
//!   of a snapshot (rule B-4).

use super::*;
use crate::overlay::CowRead;
use collab_snapshot::kernel::ComponentKernelMetadata;

/// The entries a change touched: what the incremental validation visits, derived from the operations
/// of the change alone.
#[derive(Debug, Default, Clone)]
pub(crate) struct Touched {
    pub(crate) texts: BTreeSet<TextId>,
    pub(crate) comments: BTreeSet<CommentId>,
    pub(crate) components: BTreeSet<ComponentId>,
    /// The marks the change added: the text and the two anchors of each.
    pub(crate) marks: Vec<(TextId, TextAnchor, TextAnchor)>,
}

impl Touched {
    /// The entries touched by `operations`, the operations of the change `actor_id` /
    /// `actor_sequence` starting at operation index `first_index`.
    pub(crate) fn add_operations(
        &mut self,
        actor_id: collab_types::ActorId,
        actor_sequence: u64,
        first_index: u32,
        operations: &[Operation],
    ) {
        for (offset, operation) in operations.iter().enumerate() {
            let operation_id = u32::try_from(offset)
                .ok()
                .and_then(|offset| first_index.checked_add(offset))
                .and_then(|index| OperationId::new(actor_id, actor_sequence, index).ok());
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
                    self.marks.push((op.text_id, op.start, op.end));
                }
                Operation::RootTextCreate => {
                    if let Some(text_id) =
                        operation_id.and_then(|id| collab_history::root_text_id_for_create(id).ok())
                    {
                        self.texts.insert(text_id);
                    }
                }
                Operation::CommentCreate(_) => {
                    if let Some(comment_id) =
                        operation_id.and_then(|id| collab_history::comment_id_for_create(id).ok())
                    {
                        self.comments.insert(comment_id);
                    }
                }
                Operation::CommentAppendMessage(append) => {
                    self.comments.insert(append.comment_id);
                }
                Operation::CommentSetStatus(set) => {
                    self.comments.insert(set.comment_id);
                }
                Operation::ComponentCreate(_) => {
                    if let Some(component_id) =
                        operation_id.and_then(|id| collab_history::component_id_for_create(id).ok())
                    {
                        self.components.insert(component_id);
                    }
                }
                Operation::ComponentSetField(op) => {
                    self.components.insert(op.component_id);
                }
                // A placement writes the reducer, whose reduction is maintained and proven equal to
                // the batch reduction; a registry append is admitted whole by its own rules; a
                // barrier writes nothing.
                Operation::ComponentPlacement(_)
                | Operation::RegistryAppend(_)
                | Operation::ScopePolicySet(_)
                | Operation::MergeBarrier => {}
            }
        }
    }

    /// The entries touched by the accepted record `record`.
    pub(crate) fn add_record(&mut self, record: &ChangeRecord) {
        let body = record.body();
        self.add_operations(body.actor_id(), body.actor_sequence(), 0, body.operations());
    }
}

fn invalid_anchor() -> CollabError {
    CollabError::InvalidSnapshot {
        invariant: collab_types::SnapshotInvariant::Anchor,
    }
}

/// Checks the entries a staged change touched. `kernel` is the staged view of the kernel stores,
/// and `texts` and `comments` are the staged views of the materialized stores. The checks run in the
/// order that the full validation proves them: the components, the ownership
/// of the texts, the identity of the texts, and then the anchors of the comments and of the marks.
pub(crate) fn validate_staged_change(
    kernel: &ComponentKernelMetadata,
    texts: CowRead<'_, TextId, ProductionTextState>,
    comments: CowRead<'_, CommentId, CommentThread>,
    scope: ScopeId,
    touched: &Touched,
    causal: &impl CausalContext,
) -> Result<()> {
    for component_id in &touched.components {
        #[cfg(test)]
        crate::counters::count_entry_validation();
        kernel.validate_component_entry(
            *component_id,
            scope,
            &|text_id| texts.contains_key(&text_id),
            causal,
        )?;
    }
    for text_id in &touched.texts {
        #[cfg(test)]
        crate::counters::count_entry_validation();
        // A text that exists is a root text or an owned text, once (ADR-0022 decision 2.3).
        if texts.contains_key(text_id) && kernel.text_creation(*text_id).is_none() {
            return Err(CollabError::ComponentKernel(
                ComponentKernelError::OwnershipConflict,
            ));
        }
    }
    for text_id in &touched.texts {
        if let Some(text) = texts.get(text_id) {
            if text.text_id() != *text_id {
                return Err(CollabError::InvalidSnapshot {
                    invariant: collab_types::SnapshotInvariant::ComponentKey,
                });
            }
        }
    }
    for comment_id in &touched.comments {
        #[cfg(test)]
        crate::counters::count_entry_validation();
        let Some(comment) = comments.get(comment_id) else {
            continue;
        };
        if comment.comment_id() != *comment_id {
            return Err(CollabError::InvalidSnapshot {
                invariant: collab_types::SnapshotInvariant::ComponentKey,
            });
        }
        if comment.anchor().start.text_id != comment.anchor().end.text_id {
            return Err(invalid_anchor());
        }
        let text = texts
            .get(&comment.anchor().start.text_id)
            .ok_or_else(invalid_anchor)?;
        text.validate_anchor(&comment.anchor().start)
            .map_err(|_| invalid_anchor())?;
        text.validate_anchor(&comment.anchor().end)
            .map_err(|_| invalid_anchor())?;
        text.resolve_range_scalars(&comment.anchor().start, &comment.anchor().end)
            .map_err(|_| invalid_anchor())?;
    }
    for (text_id, start, end) in &touched.marks {
        let Some(text) = texts.get(text_id) else {
            continue;
        };
        text.validate_anchor(start).map_err(|_| invalid_anchor())?;
        text.validate_anchor(end).map_err(|_| invalid_anchor())?;
        text.resolve_range_scalars(start, end)
            .map_err(|_| invalid_anchor())?;
    }
    Ok(())
}

impl DocumentRuntime {
    /// Opens the staged change that a commit, an undo, or a remote apply makes over the live stores
    /// (see the module documentation). The snapshot cache is released first, so the stores have one
    /// owner and the install writes them in place.
    pub(crate) fn begin_stage(&mut self) -> crate::overlay::Stage {
        self.snapshot_cache = std::sync::OnceLock::new();
        self.component_kernel.begin_window();
        crate::overlay::Stage::default()
    }

    /// Installs the staged change: the touched entries move into the stores and the kernel keeps its
    /// layers.
    pub(crate) fn commit_stage(&mut self, stage: crate::overlay::Stage) {
        stage.install(&mut self.texts, &mut self.comments);
        self.component_kernel.commit_window();
    }
}
