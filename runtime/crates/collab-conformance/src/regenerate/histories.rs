//! Explicit change histories of the block-kernel goldens (RM4.5 R2b, planner ruling K1).
//!
//! Derived identities (ADR-0022 decision 2.1) forbid fabricated component and text identities, so
//! every block-kernel golden case is described here as an explicit, deterministic change history
//! and executed through the reference runtime: fixed ActorIds per case, an explicit sequence and
//! explicit dependencies for every step, and generic operations (131, 129, 130, 128, and the text
//! operations) for the content that is generic. Datasets are generic components too (RM4.5 R2c): a
//! dataset step creates `core.dataset@1` by operation 129 and a cell step writes the `cells` register
//! by operation 130, and later steps name the dataset by its label, whose derived identity is read
//! from the commit result.
//!
//! A step is authored by one actor. Before it is authored, that actor applies the changes of the
//! steps it `observes`; its dependencies are then whatever the reference runtime records. The
//! step also declares the sequence and the dependencies it expects, and the executor refuses a
//! history whose produced change disagrees, so the description cannot drift from the bytes.
//!
//! Nothing here reads a golden file or a pin. The regeneration command builds every state from
//! these descriptions.

use std::collections::{BTreeMap, BTreeSet};

use collab_runtime::DocumentRuntime;
use collab_snapshot::kernel::{ComponentDefinition, ComponentDefinitionKey, ComponentRegistry};
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    ActorId, BlockRef, CanonicalValue, ChangeId, Command, ComponentId, CreatedIdentity,
    DatasetCellValue, DatasetField, DatasetFieldType, DocumentId, MarkBoundaryMode, MarkValue,
    PinnedDefinitionKey, PlacementTarget, ScopeId, TextId, TransactionMetadata,
};

/// The name of a step or of a created component inside one history.
pub type Label = &'static str;

/// Where a placement puts a component.
#[derive(Clone, Copy, Debug)]
pub enum Where {
    Root,
    /// A slot of another component of the history, by label.
    Slot(Label, &'static str),
    /// A member of a slot family of another component (ADR-0023 decision 2): the family prefix and
    /// the label of the key component, whose derived identity names the slot `<prefix>:<hex>`.
    Family(Label, &'static str, Label),
}

/// A neighbour reference of a placement (ADR-0018: `before` is the predecessor, `after` the
/// successor).
#[derive(Clone, Copy, Debug)]
pub enum Beside {
    Start,
    End,
    Component(Label),
}

/// The definition that an operation 129 names.
#[derive(Clone, Debug)]
pub enum Definition {
    /// An entry of the official set O, by key.
    Official(&'static str, u32),
    /// A definition that an earlier operation 131 of the same history introduced.
    Custom(CanonicalValue),
}

/// One command of a step.
#[derive(Clone, Debug)]
pub enum Act {
    /// Operation 131 carrying these manifests.
    Append(Vec<CanonicalValue>),
    /// Operation 129. `label` names the created component (and its owned texts) for later acts.
    Create {
        label: Label,
        definition: Definition,
        fields: Vec<(&'static str, i128)>,
    },
    /// Operation 130: an integer `profile_state` write.
    SetInt {
        component: Label,
        field: &'static str,
        value: i128,
    },
    /// Operation 128 Attach.
    Attach {
        component: Label,
        to: Where,
        before: Beside,
        after: Beside,
    },
    /// Operation 128 Move.
    Move {
        component: Label,
        to: Where,
        before: Beside,
        after: Beside,
    },
    /// Operation 128 Detach.
    Detach(Label),
    /// Operation 128 Tombstone.
    Tombstone(Label),
    /// Operation 128 Restore.
    Restore {
        component: Label,
        to: Where,
        before: Beside,
        after: Beside,
    },
    /// A root Attach that the local authoring rules refuse (the component is not root placeable),
    /// appended to the step's change as a remote peer could author it: the reducer skips it and
    /// records SlotConstraintViolation (ADR-0022 decision 8.2, row 1). It must be the last act of
    /// the last step of its actor, because the author's own runtime does not hold the operation.
    ForgeRootAttach(Label),
    /// Operation 32 into the first owned text of a created component, or into a root text that a
    /// `RootText` act labeled.
    Insert {
        component: Label,
        scalar_index: usize,
        text: &'static str,
    },
    /// Operation 36: a root text. `label` names it for later acts, as a component names its first
    /// owned text.
    RootText { label: Label },
    /// Operation 35 (ADR-0024 decision 1): one inline atom at a visible gap of the text that
    /// `component` names.
    InsertInline {
        component: Label,
        scalar_index: usize,
        kind: InlineKind,
        value: CanonicalValue,
    },
    /// Creates a comment thread on the scalars `start..end` of a text (operation 80).
    Comment {
        label: Label,
        text: Label,
        start: usize,
        end: usize,
        body: &'static str,
    },
    /// Appends a reply to a comment thread created by an earlier act (operation 81).
    Reply { comment: Label, body: &'static str },
    /// Writes the status of a comment thread created by an earlier act (operation 82).
    Status {
        comment: Label,
        status: collab_types::CommentStatus,
    },
    /// Operation 33: the visible range `start..end` of the text that `component` names.
    Delete {
        component: Label,
        start: usize,
        end: usize,
    },
    /// Operation 34 (ADR-0024 decision 4) over the visible scalars `start..end` of the text that
    /// `component` names: a Set of `value`, or a Clear when `value` is `None`.
    Mark {
        component: Label,
        start: usize,
        end: usize,
        key: &'static str,
        value: Option<CanonicalValue>,
        mode: MarkBoundaryMode,
    },
    /// The creation of the official dataset `core.dataset@1` through the typed dataset command,
    /// which lowers to operation 129. `label` names the created dataset for later acts.
    Dataset {
        label: Label,
        fields: Vec<(&'static str, DatasetFieldType)>,
    },
    /// Operation 129 of a dataset-profile definition that an earlier 131 introduced (an alias of
    /// `core.dataset@1`), through the generic command. `label` names the created dataset.
    DatasetOf {
        label: Label,
        definition: Definition,
        fields: Vec<(&'static str, DatasetFieldType)>,
    },
    /// An integer cell write through the typed dataset command, which lowers to operation 130.
    Cell {
        dataset: Label,
        row: &'static str,
        field: &'static str,
        value: i64,
    },
    /// Operation 129 with arbitrary `CanonicalValue` initial fields and same-scope references.
    CreateGeneric {
        label: Label,
        definition: Definition,
        fields: Vec<(&'static str, CanonicalValue)>,
        references: Vec<(&'static str, Label)>,
    },
    /// Operation 130: an arbitrary `profile_state` or `profile_map` write (Set or Clear).
    SetField {
        component: Label,
        field: &'static str,
        key: Option<String>,
        value: MarkValue,
    },
    /// Operation 130: a `profile_map` write whose key is the 32-char lowercase hex ComponentId of
    /// `key_component` (used for `core.table-row@1` `cell_attributes`).
    SetMapKeyByComponent {
        component: Label,
        field: &'static str,
        key_component: Label,
        value: MarkValue,
    },
    /// A typed dataset cell write (text or int) through `sugar::set_dataset_cell_command`.
    CellValue {
        dataset: Label,
        row: &'static str,
        field: &'static str,
        value: DatasetCellValue,
    },
    /// Session-scoped authoring privilege switch for subsequent commands in this step (ADR-0027).
    /// Emits no wire operation; configures `DocumentRuntime::set_authoring_privileges`.
    SetAuthoringPrivileges(collab_types::AuthoringPrivileges),
    /// Operation 132: genesis scope policy (ADR-0027).
    SetScopePolicy(collab_types::ScopePolicyV1),
}

/// One change of a history.
#[derive(Clone, Debug)]
pub struct Step {
    pub label: Label,
    pub actor: [u8; 16],
    /// Steps of other actors whose changes this actor has applied before it authors the step.
    pub observes: Vec<Label>,
    /// The actor sequence the step must receive.
    pub sequence: u64,
    /// The steps whose changes the produced change must list as its dependencies.
    pub depends_on: Vec<Label>,
    pub acts: Vec<Act>,
}

/// A case: the document and scope identities and the steps in authoring order.
#[derive(Clone, Debug)]
pub struct History {
    pub case: &'static str,
    pub document: [u8; 16],
    pub scope: [u8; 16],
    pub steps: Vec<Step>,
}

/// The change that a step produced, with the identities it created.
#[derive(Clone, Debug)]
pub struct StepResult {
    pub label: Label,
    pub actor: [u8; 16],
    pub sequence: u64,
    pub change: Vec<u8>,
    pub change_id: ChangeId,
    pub created: Vec<CreatedIdentity>,
}

/// The executed history: every change, and the identities created under each label.
#[derive(Clone, Debug, Default)]
pub struct Executed {
    pub steps: Vec<StepResult>,
    components: BTreeMap<Label, ComponentId>,
    texts: BTreeMap<Label, Vec<TextId>>,
    comments: BTreeMap<Label, collab_types::CommentId>,
}

impl Executed {
    pub fn change(&self, label: &str) -> Result<&[u8], String> {
        self.steps
            .iter()
            .find(|step| step.label == label)
            .map(|step| step.change.as_slice())
            .ok_or_else(|| format!("no step {label}"))
    }

    pub fn change_id(&self, label: &str) -> Result<ChangeId, String> {
        self.steps
            .iter()
            .find(|step| step.label == label)
            .map(|step| step.change_id)
            .ok_or_else(|| format!("no step {label}"))
    }

    pub fn component(&self, label: &str) -> Result<ComponentId, String> {
        self.components
            .get(label)
            .copied()
            .ok_or_else(|| format!("no created component {label}"))
    }

    /// The first owned text of a created component.
    pub fn text(&self, label: &str) -> Result<TextId, String> {
        self.texts
            .get(label)
            .and_then(|texts| texts.first())
            .copied()
            .ok_or_else(|| format!("no owned text of {label}"))
    }

    /// The comment thread created under `label`.
    pub fn comment(&self, label: &str) -> Result<collab_types::CommentId, String> {
        self.comments
            .get(label)
            .copied()
            .ok_or_else(|| format!("no created comment {label}"))
    }
}

fn runtime_for(history: &History, actor: [u8; 16]) -> DocumentRuntime {
    DocumentRuntime::new(
        DocumentId::from_bytes(history.document),
        ScopeId::from_bytes(history.scope),
        ActorId::from_bytes(actor),
    )
}

/// The pinned key of an official definition.
pub fn official_key(type_id: &str, schema_version: u32) -> Result<PinnedDefinitionKey, String> {
    let registry = ComponentRegistry::official();
    let definition = registry
        .definition(&ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version,
        })
        .map_err(|error| format!("official {type_id}@{schema_version}: {error:?}"))?;
    Ok(PinnedDefinitionKey {
        type_id: type_id.into(),
        schema_version,
        definition_hash: definition.hash(),
    })
}

/// The pinned key of a custom definition, from its manifest.
pub fn custom_key(manifest: &CanonicalValue) -> Result<PinnedDefinitionKey, String> {
    let definition = ComponentDefinition::from_manifest(manifest.clone())
        .map_err(|error| format!("custom definition: {error:?}"))?;
    let key = definition.key();
    Ok(PinnedDefinitionKey {
        type_id: key.type_id.clone(),
        schema_version: key.schema_version,
        definition_hash: definition.hash(),
    })
}

fn place(executed: &Executed, to: Where) -> Result<PlacementTarget, String> {
    Ok(match to {
        Where::Root => PlacementTarget::ScopeRoot,
        Where::Slot(parent, slot) => PlacementTarget::ComponentSlot {
            parent: executed.component(parent)?,
            slot: slot.to_owned(),
        },
        Where::Family(parent, prefix, key) => PlacementTarget::ComponentSlot {
            parent: executed.component(parent)?,
            slot: format!("{prefix}:{}", executed.component(key)?.to_hex()),
        },
    })
}

fn beside(executed: &Executed, neighbour: Beside) -> Result<BlockRef, String> {
    Ok(match neighbour {
        Beside::Start => BlockRef::Start,
        Beside::End => BlockRef::End,
        Beside::Component(label) => BlockRef::Component(executed.component(label)?),
    })
}

fn command_of(act: &Act, executed: &Executed, scope: ScopeId) -> Result<Command, String> {
    Ok(match act {
        Act::Append(definitions) => Command::AppendRegistryDefinitions {
            definitions: definitions.clone(),
        },
        Act::Create {
            definition, fields, ..
        } => Command::CreateComponent {
            definition: match definition {
                Definition::Official(type_id, version) => official_key(type_id, *version)?,
                Definition::Custom(manifest) => custom_key(manifest)?,
            },
            initial_fields: fields
                .iter()
                .map(|(name, value)| ((*name).to_owned(), CanonicalValue::Int(*value)))
                .collect(),
            references: BTreeMap::new(),
        },
        Act::SetInt {
            component,
            field,
            value,
        } => Command::SetField {
            component_id: executed.component(component)?,
            field: (*field).to_owned(),
            key: None,
            value: MarkValue::Set(CanonicalValue::Int(*value)),
        },
        Act::Attach {
            component,
            to,
            before,
            after,
        } => Command::AttachComponent {
            component_id: executed.component(component)?,
            target: place(executed, *to)?,
            before: beside(executed, *before)?,
            after: beside(executed, *after)?,
        },
        Act::Move {
            component,
            to,
            before,
            after,
        } => Command::MoveComponent {
            component_id: executed.component(component)?,
            target: place(executed, *to)?,
            before: beside(executed, *before)?,
            after: beside(executed, *after)?,
        },
        Act::Detach(component) => Command::DetachComponent {
            component_id: executed.component(component)?,
        },
        Act::Tombstone(component) => Command::TombstoneComponent {
            component_id: executed.component(component)?,
        },
        Act::Restore {
            component,
            to,
            before,
            after,
        } => Command::RestoreComponent {
            component_id: executed.component(component)?,
            target: place(executed, *to)?,
            before: beside(executed, *before)?,
            after: beside(executed, *after)?,
        },
        Act::ForgeRootAttach(_) => {
            return Err("a forged act has no command".into());
        }
        Act::Insert {
            component,
            scalar_index,
            text,
        } => Command::InsertText {
            text_id: executed.text(component)?,
            scalar_index: *scalar_index,
            text: (*text).to_owned(),
        },
        Act::RootText { .. } => Command::CreateRootText,
        Act::InsertInline {
            component,
            scalar_index,
            kind,
            value,
        } => Command::InsertInline {
            text_id: executed.text(component)?,
            scalar_index: *scalar_index,
            kind: *kind,
            value: value.clone(),
        },
        Act::Comment {
            text,
            start,
            end,
            body,
            ..
        } => Command::CreateTextComment {
            text_id: executed.text(text)?,
            start_scalar: *start,
            end_scalar: *end,
            body: (*body).to_owned(),
            created_by: collab_types::MetadataValue::Text("reviewer".into()),
            quoted_context: None,
        },
        Act::Reply { comment, body } => Command::AppendComment {
            comment_id: executed.comment(comment)?,
            body: (*body).to_owned(),
            author: collab_types::MetadataValue::Text("reviewer".into()),
        },
        Act::Status { comment, status } => Command::SetCommentStatus {
            comment_id: executed.comment(comment)?,
            status: *status,
        },
        Act::Delete {
            component,
            start,
            end,
        } => Command::DeleteText {
            text_id: executed.text(component)?,
            start_scalar: *start,
            end_scalar: *end,
        },
        Act::Mark {
            component,
            start,
            end,
            key,
            value,
            mode,
        } => match value {
            Some(value) => Command::SetMark {
                text_id: executed.text(component)?,
                start_scalar: *start,
                end_scalar: *end,
                key: (*key).to_owned(),
                value: value.clone(),
                boundary_mode: *mode,
            },
            None => Command::ClearMark {
                text_id: executed.text(component)?,
                start_scalar: *start,
                end_scalar: *end,
                key: (*key).to_owned(),
                boundary_mode: *mode,
            },
        },
        Act::Dataset { fields, .. } => Command::CreateComponent {
            definition: official_key("core.dataset", 1)?,
            initial_fields: BTreeMap::from([(
                "columns".to_owned(),
                collab_runtime::sugar::columns_value(
                    &fields
                        .iter()
                        .map(|(field_id, field_type)| DatasetField {
                            field_id: (*field_id).to_owned(),
                            field_type: *field_type,
                        })
                        .collect::<Vec<_>>(),
                ),
            )]),
            references: BTreeMap::new(),
        },
        Act::DatasetOf {
            definition, fields, ..
        } => Command::CreateComponent {
            definition: match definition {
                Definition::Official(type_id, version) => official_key(type_id, *version)?,
                Definition::Custom(manifest) => custom_key(manifest)?,
            },
            initial_fields: BTreeMap::from([(
                "columns".to_owned(),
                CanonicalValue::Array(
                    fields
                        .iter()
                        .map(|(field_id, field_type)| {
                            CanonicalValue::Map(vec![
                                (
                                    CanonicalValue::Text("field_id".into()),
                                    CanonicalValue::Text((*field_id).to_owned()),
                                ),
                                (
                                    CanonicalValue::Text("type".into()),
                                    CanonicalValue::Text(
                                        match field_type {
                                            DatasetFieldType::Text => "text",
                                            DatasetFieldType::Int => "int",
                                        }
                                        .into(),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
            )]),
            references: BTreeMap::new(),
        },
        Act::Cell {
            dataset,
            row,
            field,
            value,
        } => collab_runtime::sugar::set_dataset_cell_command(
            executed.component(dataset)?,
            row,
            field,
            &DatasetCellValue::Int(*value),
        )
        .map_err(|error| format!("{error:?}"))?,
        Act::CreateGeneric {
            definition,
            fields,
            references,
            ..
        } => {
            let mut refs = BTreeMap::new();
            for (name, target_label) in references {
                refs.insert(
                    (*name).to_owned(),
                    collab_types::ComponentReference {
                        target_scope: scope,
                        target_component: executed.component(target_label)?,
                    },
                );
            }
            Command::CreateComponent {
                definition: match definition {
                    Definition::Official(type_id, version) => official_key(type_id, *version)?,
                    Definition::Custom(manifest) => custom_key(manifest)?,
                },
                initial_fields: fields
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), value.clone()))
                    .collect(),
                references: refs,
            }
        }
        Act::SetField {
            component,
            field,
            key,
            value,
        } => Command::SetField {
            component_id: executed.component(component)?,
            field: (*field).to_owned(),
            key: key.clone(),
            value: value.clone(),
        },
        Act::SetMapKeyByComponent {
            component,
            field,
            key_component,
            value,
        } => Command::SetField {
            component_id: executed.component(component)?,
            field: (*field).to_owned(),
            key: Some(executed.component(key_component)?.to_hex()),
            value: value.clone(),
        },
        Act::CellValue {
            dataset,
            row,
            field,
            value,
        } => collab_runtime::sugar::set_dataset_cell_command(
            executed.component(dataset)?,
            row,
            field,
            value,
        )
        .map_err(|error| format!("{error:?}"))?,
        Act::SetAuthoringPrivileges(_) => {
            return Err("SetAuthoringPrivileges is a runtime directive, not a command".into());
        }
        Act::SetScopePolicy(policy) => Command::SetScopePolicy(policy.clone()),
    })
}

/// The change of `bytes` with one more operation, a root Attach of `component` that the local
/// authoring rules would refuse. The operation index is the next one of the change, so the
/// component's own creation precedes it (rule O1). Returns the forged change and its identity.
fn forge_root_attach(bytes: &[u8], component: ComponentId) -> Result<(Vec<u8>, ChangeId), String> {
    let decoded = collab_history::ValidatedChange::decode(bytes)
        .map_err(|error| format!("forge decode: {error:?}"))?;
    let body = decoded.body();
    let mut operations = body.operations().to_vec();
    operations.push(collab_types::Operation::ComponentPlacement(
        collab_types::ComponentPlacementOp {
            component_id: component,
            action: collab_types::PlacementAction::Attach {
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        },
    ));
    let forged = collab_history::ChangeBody::new(collab_history::ChangeBodyInit {
        document_id: body.document_id(),
        scope_id: body.scope_id(),
        actor_id: body.actor_id(),
        actor_sequence: body.actor_sequence(),
        dependencies: body.dependencies().to_vec(),
        transaction_id: body.transaction_id(),
        metadata: body.metadata().clone(),
        operations,
    })
    .map_err(|error| format!("forge body: {error:?}"))?;
    let canonical = forged
        .canonical_bytes()
        .map_err(|error| format!("forge bytes: {error:?}"))?;
    let id = forged
        .change_id()
        .map_err(|error| format!("forge id: {error:?}"))?;
    Ok((canonical, id))
}

/// Executes a history through the reference runtime, one runtime per actor.
pub fn execute(history: &History) -> Result<Executed, String> {
    let mut runtimes: BTreeMap<[u8; 16], DocumentRuntime> = BTreeMap::new();
    let mut executed = Executed::default();
    for step in &history.steps {
        let mut runtime = match runtimes.remove(&step.actor) {
            Some(runtime) => runtime,
            None => runtime_for(history, step.actor),
        };
        for observed in &step.observes {
            runtime
                .apply_change(executed.change(observed)?)
                .map_err(|error| {
                    format!(
                        "{}: {} observes {observed}: {error:?}",
                        history.case, step.label
                    )
                })?;
        }
        let fail = |what: &str, error: collab_types::CollabError| {
            format!("{}: step {} {what}: {error:?}", history.case, step.label)
        };
        let handle = runtime
            .begin_transaction(TransactionMetadata::default())
            .map_err(|error| fail("begin", error))?;
        for act in &step.acts {
            if matches!(act, Act::ForgeRootAttach(_)) {
                continue;
            }
            if let Act::SetAuthoringPrivileges(privileges) = act {
                runtime.set_authoring_privileges(*privileges);
                continue;
            }
            let command = command_of(act, &executed, ScopeId::from_bytes(history.scope))?;
            let result = runtime
                .execute(handle, command)
                .map_err(|error| fail(&format!("{act:?}"), error))?;
            if let Act::RootText { label } = act {
                let text = result
                    .created
                    .iter()
                    .find_map(|identity| match identity {
                        CreatedIdentity::RootText(id) => Some(*id),
                        _ => None,
                    })
                    .ok_or_else(|| format!("{}: {label} created no root text", history.case))?;
                executed.texts.insert(*label, vec![text]);
            }
            if let Act::Comment { label, .. } = act {
                let comment = result
                    .created
                    .iter()
                    .find_map(|identity| match identity {
                        CreatedIdentity::Comment(id) => Some(*id),
                        _ => None,
                    })
                    .ok_or_else(|| format!("{}: {label} created no comment", history.case))?;
                executed.comments.insert(*label, comment);
            }
            if let Act::Create { label, .. }
            | Act::CreateGeneric { label, .. }
            | Act::Dataset { label, .. }
            | Act::DatasetOf { label, .. } = act
            {
                let mut components = result.created.iter().filter_map(|identity| match identity {
                    CreatedIdentity::Component(id) => Some(*id),
                    CreatedIdentity::Text(_)
                    | CreatedIdentity::Comment(_)
                    | CreatedIdentity::RootText(_) => None,
                });
                let component = components
                    .next()
                    .ok_or_else(|| format!("{}: {label} created no component", history.case))?;
                executed.components.insert(*label, component);
                executed.texts.insert(
                    *label,
                    result
                        .created
                        .iter()
                        .filter_map(|identity| match identity {
                            CreatedIdentity::Text(id) => Some(*id),
                            CreatedIdentity::Component(_)
                            | CreatedIdentity::Comment(_)
                            | CreatedIdentity::RootText(_) => None,
                        })
                        .collect(),
                );
            }
        }
        let commit = runtime
            .commit(handle)
            .map_err(|error| fail("commit", error))?;
        // The description states the sequence and the dependencies; the runtime must agree.
        let decoded = collab_history::ValidatedChange::decode(&commit.outbound_change)
            .map_err(|error| fail("decode", error))?;
        let body = decoded.body();
        if body.actor_sequence() != step.sequence {
            return Err(format!(
                "{}: step {} carries sequence {}, the description says {}",
                history.case,
                step.label,
                body.actor_sequence(),
                step.sequence
            ));
        }
        let expected: BTreeSet<ChangeId> = step
            .depends_on
            .iter()
            .map(|label| executed.change_id(label))
            .collect::<Result<_, _>>()?;
        let produced: BTreeSet<ChangeId> = body.dependencies().iter().copied().collect();
        if expected != produced {
            return Err(format!(
                "{}: step {} depends on {produced:?}, the description says {:?}",
                history.case, step.label, step.depends_on
            ));
        }
        let (change, change_id) = match step.acts.last() {
            Some(Act::ForgeRootAttach(label)) => {
                forge_root_attach(&commit.outbound_change, executed.component(label)?)?
            }
            _ => (commit.outbound_change, commit.change_id),
        };
        executed.steps.push(StepResult {
            label: step.label,
            actor: step.actor,
            sequence: step.sequence,
            change,
            change_id,
            created: commit.created,
        });
        runtimes.insert(step.actor, runtime);
    }
    Ok(executed)
}

/// A replica of `observer` that applies the named changes in the given delivery order.
pub fn replica(
    history: &History,
    executed: &Executed,
    observer: [u8; 16],
    order: &[Label],
) -> Result<DocumentRuntime, String> {
    let mut runtime = runtime_for(history, observer);
    for label in order {
        runtime
            .apply_change(executed.change(label)?)
            .map_err(|error| format!("{}: replica applies {label}: {error:?}", history.case))?;
    }
    Ok(runtime)
}

fn permutations(items: &[Label]) -> Vec<Vec<Label>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut out = Vec::new();
    for index in 0..items.len() {
        let mut rest = items.to_vec();
        let head = rest.remove(index);
        for mut tail in permutations(&rest) {
            tail.insert(0, head);
            out.push(tail);
        }
    }
    out
}

/// The merged replica of every change of the history, after a check that every delivery order of
/// the changes reaches the same canonical state (the relay starts only after two in-process
/// replicas converge under every permutation).
pub fn merged(
    history: &History,
    executed: &Executed,
    observer: [u8; 16],
) -> Result<DocumentRuntime, String> {
    merged_after_prefix(history, executed, observer, &[]).map(|(runtime, _)| runtime)
}

/// Like `merged`, for a history whose steps are too many to permute freely (eight steps are 40,320
/// orders): the steps named in `prefix` are delivered first and in the given order (they must precede
/// every other step causally, so they are not concurrent with anything), and every permutation of the
/// remaining steps is delivered after them and must reach the same canonical state. Returns the first
/// replica and the number of delivery orders that ran.
pub fn merged_after_prefix(
    history: &History,
    executed: &Executed,
    observer: [u8; 16],
    prefix: &[Label],
) -> Result<(DocumentRuntime, usize), String> {
    let labels: Vec<Label> = history
        .steps
        .iter()
        .map(|step| step.label)
        .filter(|label| !prefix.contains(label))
        .collect();
    if labels.len() + prefix.len() != history.steps.len() {
        return Err(format!(
            "{}: the prefix {prefix:?} names a step that the history does not hold",
            history.case
        ));
    }
    // A prefix step may be delivered first only if it is causally before every other step.
    for label in prefix {
        for step in history.steps.iter().filter(|step| step.label != *label) {
            if prefix.contains(&step.label) {
                continue;
            }
            let before = history.steps.iter().any(|candidate| {
                candidate.label == *label && causally_before(history, candidate, step)
            });
            if !before {
                return Err(format!(
                    "{}: the prefix step {label} is not causally before {}",
                    history.case, step.label
                ));
            }
        }
    }
    let mut canonical: Option<Vec<u8>> = None;
    let mut first = None;
    let mut orders = 0usize;
    for tail in permutations(&labels) {
        let mut order: Vec<Label> = prefix.to_vec();
        order.extend(tail);
        orders += 1;
        let runtime = replica(history, executed, observer, &order)?;
        let state = runtime
            .current_snapshot()
            .canonical_state_bytes()
            .map_err(|error| format!("{}: state: {error:?}", history.case))?;
        match &canonical {
            None => {
                canonical = Some(state);
                first = Some(runtime);
            }
            Some(expected) if *expected == state => {}
            Some(_) => {
                return Err(format!(
                    "{}: delivery order {order:?} reaches a different canonical state",
                    history.case
                ))
            }
        }
    }
    let first = first.ok_or_else(|| format!("{}: history has no steps", history.case))?;
    Ok((first, orders))
}

/// True when the change of `earlier` is in the causal past of `later` through the declared
/// dependencies of the history description (`depends_on`, closed transitively).
pub fn causally_before(history: &History, earlier: &Step, later: &Step) -> bool {
    let mut pending: Vec<Label> = later.depends_on.clone();
    let mut seen: BTreeSet<Label> = BTreeSet::new();
    while let Some(label) = pending.pop() {
        if label == earlier.label {
            return true;
        }
        if !seen.insert(label) {
            continue;
        }
        if let Some(step) = history.steps.iter().find(|step| step.label == label) {
            pending.extend(step.depends_on.iter().copied());
        }
    }
    false
}

fn slot(allowed: &[(&str, u32)], max: Option<i128>) -> CanonicalValue {
    let allowed_definitions = allowed
        .iter()
        .map(|(type_id, schema_version)| {
            CanonicalValue::Map(vec![
                (
                    CanonicalValue::Text("schema_version".into()),
                    CanonicalValue::Int((*schema_version).into()),
                ),
                (
                    CanonicalValue::Text("type_id".into()),
                    CanonicalValue::Text((*type_id).into()),
                ),
            ])
        })
        .collect();
    CanonicalValue::Map(vec![
        (
            CanonicalValue::Text("allowed_definitions".into()),
            CanonicalValue::Array(allowed_definitions),
        ),
        (
            CanonicalValue::Text("max".into()),
            max.map_or(CanonicalValue::Null, CanonicalValue::Int),
        ),
        (CanonicalValue::Text("min".into()), CanonicalValue::Int(0)),
    ])
}

/// The type identifier of the example container.
pub const CONTAINER: &str = "example.container";

/// The example container: the official `core.paragraph@1` manifest retyped, with the `children`
/// and `aside` slots that the removed heading slots carried (ADR-0022 decision 5, ruling J1).
pub fn container_definition() -> Result<CanonicalValue, String> {
    let mut manifest = super::derived_definition(("core.paragraph", 1), CONTAINER, 1, None)?;
    let CanonicalValue::Map(entries) = &mut manifest else {
        return Err("container manifest must be a map".into());
    };
    for (key, value) in entries.iter_mut() {
        if key == &CanonicalValue::Text("slots".into()) {
            *value = CanonicalValue::Map(vec![
                (
                    CanonicalValue::Text("aside".into()),
                    slot(
                        &[
                            ("core.chart-view", 1),
                            ("core.paragraph", 1),
                            ("core.table-view", 1),
                        ],
                        Some(1),
                    ),
                ),
                (
                    CanonicalValue::Text("children".into()),
                    slot(
                        &[
                            ("core.chart-view", 1),
                            ("core.dataset", 1),
                            ("core.heading", 1),
                            ("core.paragraph", 1),
                            ("core.table-view", 1),
                            (CONTAINER, 1),
                        ],
                        None,
                    ),
                ),
            ]);
        }
    }
    Ok(manifest)
}

/// `populated-conflict-v4`: concurrent edits by two actors with a real conflict. Actor 0x01 creates
/// a score dataset; actors 0x02 and 0xff, each having applied only that change, write the same cell
/// concurrently, so the cell register holds two candidates (ADR-0013). The generic conflict is the
/// case `generic-conflict-v4`.
pub fn populated_conflict() -> History {
    let dataset = "dataset";
    History {
        case: "populated-conflict-v4",
        document: [0x11; 16],
        scope: [0x22; 16],
        steps: vec![
            Step {
                label: "author",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![Act::Dataset {
                    label: dataset,
                    fields: vec![("score", DatasetFieldType::Int)],
                }],
            },
            Step {
                label: "low",
                actor: [0x02; 16],
                observes: vec!["author"],
                sequence: 1,
                depends_on: vec!["author"],
                acts: vec![Act::Cell {
                    dataset,
                    row: "row",
                    field: "score",
                    value: 2,
                }],
            },
            Step {
                label: "high",
                actor: [0xff; 16],
                observes: vec!["author"],
                sequence: 1,
                depends_on: vec!["author"],
                acts: vec![Act::Cell {
                    dataset,
                    row: "row",
                    field: "score",
                    value: 9,
                }],
            },
        ],
    }
}

/// `generic-conflict-v4`: concurrent edits of generic components (RM4.5 R2b, ADR-0022 decision 4).
/// Actor 0x05 creates a paragraph and a heading (level 1) and places them at the scope root.
/// Actors 0x06 and 0xfe, each having applied only that change, write the heading level
/// concurrently (2 and 5) and insert different text at the start of the paragraph's owned text, so
/// the level register holds two candidates (the greater OperationId, actor 0xfe, is visible) and
/// the paragraph text holds two concurrent runs.
pub fn generic_conflict() -> History {
    let edit = |label, actor, level, text| Step {
        label,
        actor,
        observes: vec!["author"],
        sequence: 1,
        depends_on: vec!["author"],
        acts: vec![
            Act::SetInt {
                component: "heading",
                field: "level",
                value: level,
            },
            Act::Insert {
                component: "paragraph",
                scalar_index: 0,
                text,
            },
        ],
    };
    History {
        case: "generic-conflict-v4",
        document: [0x77; 16],
        scope: [0x88; 16],
        steps: vec![
            Step {
                label: "author",
                actor: [0x05; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    Act::Create {
                        label: "paragraph",
                        definition: Definition::Official("core.paragraph", 1),
                        fields: vec![],
                    },
                    Act::Create {
                        label: "heading",
                        definition: Definition::Official("core.heading", 1),
                        fields: vec![("level", 1)],
                    },
                    Act::Attach {
                        component: "heading",
                        to: Where::Root,
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Attach {
                        component: "paragraph",
                        to: Where::Root,
                        before: Beside::Component("heading"),
                        after: Beside::End,
                    },
                ],
            },
            edit("low", [0x06; 16], 2, "low"),
            edit("high", [0xfe; 16], 5, "high"),
        ],
    }
}

/// `inline-atoms-v4` (RM4.7 T2, ADR-0024 decision 1): inline atoms in a root text. Actor 0x07
/// creates the root text and types "ab" and a literal U+FFFC and "cd" (the typed scalar is ordinary
/// text and has no `inlines` entry), then inserts a mention at the gap after "ab" and a date after
/// the mention, then deletes the date (a deleted atom keeps its entry). Actor 0x08, having applied
/// only the first change, concurrently inserts an inline equation at the same gap as the mention,
/// so two atoms of different identities sit at one gap and the placement rule decides their order.
pub fn inline_atoms() -> History {
    let text = "text";
    let entry = |key: &str, value: &str| {
        CanonicalValue::Map(vec![(
            CanonicalValue::Text(key.into()),
            CanonicalValue::Text(value.into()),
        )])
    };
    History {
        case: "inline-atoms-v4",
        document: [0x99; 16],
        scope: [0xaa; 16],
        steps: vec![
            Step {
                label: "author",
                actor: [0x07; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    Act::RootText { label: text },
                    Act::Insert {
                        component: text,
                        scalar_index: 0,
                        text: "ab\u{FFFC}cd",
                    },
                ],
            },
            Step {
                label: "inlines",
                actor: [0x07; 16],
                observes: vec![],
                sequence: 2,
                depends_on: vec!["author"],
                acts: vec![
                    Act::InsertInline {
                        component: text,
                        scalar_index: 2,
                        kind: InlineKind::Mention,
                        value: CanonicalValue::Map(vec![
                            (
                                CanonicalValue::Text("ref".into()),
                                CanonicalValue::Text("user:1".into()),
                            ),
                            (
                                CanonicalValue::Text("label".into()),
                                CanonicalValue::Text("Ada".into()),
                            ),
                        ]),
                    },
                    Act::InsertInline {
                        component: text,
                        scalar_index: 3,
                        kind: InlineKind::Date,
                        value: entry("value", "2026-11-13"),
                    },
                ],
            },
            Step {
                label: "prune",
                actor: [0x07; 16],
                observes: vec![],
                sequence: 3,
                depends_on: vec!["inlines"],
                acts: vec![Act::Delete {
                    component: text,
                    start: 3,
                    end: 4,
                }],
            },
            Step {
                label: "equation",
                actor: [0x08; 16],
                observes: vec!["author"],
                sequence: 1,
                depends_on: vec!["author"],
                acts: vec![Act::InsertInline {
                    component: text,
                    scalar_index: 2,
                    kind: InlineKind::InlineEquation,
                    value: entry("tex", "E = mc^2"),
                }],
            },
        ],
    }
}

/// `comments-v4` (RM4.8, ADR-0024 decision 5): one comment thread with replies and concurrent
/// status writes. Actor 0x07 creates a root text, types "review me", and creates a thread on its
/// first six scalars. Actor 0x08, having applied that change, replies and resolves the thread.
/// Actor 0x09, having applied only the first change, concurrently reopens the thread and replies.
/// The two status writes are concurrent, so both are candidates and the greater OperationId (actor
/// 0x09, open) is visible. Actor 0x0a, having applied nothing, concurrently creates a second root
/// text: its change is concurrent with the thread, which the rejections of the comment rules use.
pub fn comments() -> History {
    let text = "text";
    let thread = "thread";
    History {
        case: "comments-v4",
        document: [0x99; 16],
        scope: [0xaa; 16],
        steps: vec![
            Step {
                label: "author",
                actor: [0x07; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    Act::RootText { label: text },
                    Act::Insert {
                        component: text,
                        scalar_index: 0,
                        text: "review me",
                    },
                    Act::Comment {
                        label: thread,
                        text,
                        start: 0,
                        end: 6,
                        body: "first",
                    },
                ],
            },
            Step {
                label: "resolve",
                actor: [0x08; 16],
                observes: vec!["author"],
                sequence: 1,
                depends_on: vec!["author"],
                acts: vec![
                    Act::Reply {
                        comment: thread,
                        body: "second",
                    },
                    Act::Status {
                        comment: thread,
                        status: collab_types::CommentStatus::Resolved,
                    },
                ],
            },
            Step {
                label: "reopen",
                actor: [0x09; 16],
                observes: vec!["author"],
                sequence: 1,
                depends_on: vec!["author"],
                acts: vec![
                    Act::Status {
                        comment: thread,
                        status: collab_types::CommentStatus::Open,
                    },
                    Act::Reply {
                        comment: thread,
                        body: "third",
                    },
                ],
            },
            Step {
                label: "elsewhere",
                actor: [0x0a; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![Act::RootText { label: "other" }],
            },
        ],
    }
}

/// `rtext-order-v4` (RM4.7 T3a, SPEC-005 sections 8, 10, 11, and 13, ADR-0024 decisions 1 and 4): two
/// root texts that give the oracle an RText reference to verify. Eight steps, one actor each; the
/// first (`base`) precedes every other step, so the check of the delivery orders delivers it first
/// and permutes the other seven (5,040 orders, `merged_after_prefix`).
///
/// Text `order` ("abcdef"): actors 0xf0, 0x0c, and 0x21 concurrently insert "LONG" (a multi-scalar
/// run), "Y", and "Z" at the one gap between "c" and "d"; actor 0x0e concurrently deletes "cde", so
/// the three inserts sit inside the deleted range and survive (section 10.1); actor 0x20, having
/// applied the insert of 0xf0, inserts "!" into the interior of "LONG" and so splits that run.
///
/// Text `marks` ("\u{e9}\u{1F44B}bcdefgh", a two-byte scalar and a non-BMP scalar before every mark,
/// so scalar, UTF-8, and UTF-16 indexes all differ) ends with two inline atoms, a mention and a date
/// that the same change deletes. Colors give the CO2 shape (ADR-0024 decision 4): actor 0xf0 sets red
/// over 0..6; actor 0x20, having applied that, sets blue over 2..9, so red is causally dominated there
/// although its OperationId is the greatest; actor 0x21 concurrently sets green over 1..5. Actor 0x20
/// also clears the bold that actor 0xf0 set (a Clear that follows the Set wins although its
/// OperationId is smaller). Actor 0x0c sets a Fixed underline and an Expanding italic over 2..4, and
/// actor 0x0e, concurrently, inserts "XX" and "YY" at the two gaps where those spans begin and end.
///
/// SPEC-005 section 8.2 with different right origins (RM4.7 T3b): "Y" and "Z" are left children of "d"
/// ordered by AtomId, so the order at the gap is Y, Z, d. Actor 0x32, having applied only the insert of
/// Y, inserts "V" after Y (left origin Y, right origin d); actor 0x31, having applied the inserts of Y
/// and of Z, inserts "W" between Y and Z (left origin Y, right origin Z). Neither has a right child of Y
/// in its prepare version, so V and W are concurrent right children of Y whose right origins differ.
/// The right origin d occurs after Z, so V is traversed first although the AtomId of V is the greater:
/// the visible text of `order` is "abYVWZLO!NGf" (a rule that ordered right siblings by AtomId alone
/// would give "abYWVZLO!NGf").
pub fn rtext_order() -> History {
    let order = "order";
    let marks = "marks";
    let flag = || Some(CanonicalValue::Bool(true));
    let color = |name: &str| Some(CanonicalValue::Text(name.into()));
    let mark = |start, end, key, value, mode| Act::Mark {
        component: marks,
        start,
        end,
        key,
        value,
        mode,
    };
    let entry = |key: &str, value: &str| {
        CanonicalValue::Map(vec![(
            CanonicalValue::Text(key.into()),
            CanonicalValue::Text(value.into()),
        )])
    };
    let concurrent = |label, actor, acts| Step {
        label,
        actor,
        observes: vec!["base"],
        sequence: 1,
        depends_on: vec!["base"],
        acts,
    };
    History {
        case: "rtext-order-v4",
        document: [0xbb; 16],
        scope: [0xcc; 16],
        steps: vec![
            Step {
                label: "base",
                actor: [0x0a; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    Act::RootText { label: order },
                    Act::RootText { label: marks },
                    Act::Insert {
                        component: order,
                        scalar_index: 0,
                        text: "abcdef",
                    },
                    Act::Insert {
                        component: marks,
                        scalar_index: 0,
                        text: "\u{e9}\u{1F44B}bcdefgh",
                    },
                    Act::InsertInline {
                        component: marks,
                        scalar_index: 9,
                        kind: InlineKind::Mention,
                        value: CanonicalValue::Map(vec![
                            (
                                CanonicalValue::Text("ref".into()),
                                CanonicalValue::Text("user:2".into()),
                            ),
                            (
                                CanonicalValue::Text("label".into()),
                                CanonicalValue::Text("Bo".into()),
                            ),
                        ]),
                    },
                    Act::InsertInline {
                        component: marks,
                        scalar_index: 10,
                        kind: InlineKind::Date,
                        value: entry("value", "2026-11-14"),
                    },
                    Act::Delete {
                        component: marks,
                        start: 10,
                        end: 11,
                    },
                ],
            },
            concurrent(
                "long",
                [0xf0; 16],
                vec![
                    Act::Insert {
                        component: order,
                        scalar_index: 3,
                        text: "LONG",
                    },
                    mark(0, 6, "core.color", color("red"), MarkBoundaryMode::Fixed),
                    mark(0, 10, "core.bold", flag(), MarkBoundaryMode::Fixed),
                ],
            ),
            concurrent(
                "why",
                [0x0c; 16],
                vec![
                    Act::Insert {
                        component: order,
                        scalar_index: 3,
                        text: "Y",
                    },
                    mark(2, 4, "core.underline", flag(), MarkBoundaryMode::Fixed),
                    mark(2, 4, "core.italic", flag(), MarkBoundaryMode::Expanding),
                ],
            ),
            concurrent(
                "zed",
                [0x21; 16],
                vec![
                    Act::Insert {
                        component: order,
                        scalar_index: 3,
                        text: "Z",
                    },
                    mark(1, 5, "core.color", color("green"), MarkBoundaryMode::Fixed),
                ],
            ),
            concurrent(
                "cut",
                [0x0e; 16],
                vec![
                    Act::Delete {
                        component: order,
                        start: 2,
                        end: 5,
                    },
                    Act::Insert {
                        component: marks,
                        scalar_index: 2,
                        text: "XX",
                    },
                    Act::Insert {
                        component: marks,
                        scalar_index: 6,
                        text: "YY",
                    },
                ],
            ),
            Step {
                label: "split",
                actor: [0x20; 16],
                observes: vec!["base", "long"],
                sequence: 1,
                depends_on: vec!["long"],
                acts: vec![
                    Act::Insert {
                        component: order,
                        scalar_index: 5,
                        text: "!",
                    },
                    mark(
                        2,
                        9,
                        "core.color",
                        color("blue"),
                        MarkBoundaryMode::Expanding,
                    ),
                    mark(2, 4, "core.bold", None, MarkBoundaryMode::Fixed),
                ],
            },
            Step {
                label: "after",
                actor: [0x32; 16],
                observes: vec!["base", "why"],
                sequence: 1,
                depends_on: vec!["why"],
                acts: vec![Act::Insert {
                    component: order,
                    scalar_index: 4,
                    text: "V",
                }],
            },
            Step {
                label: "between",
                actor: [0x31; 16],
                observes: vec!["base", "why", "zed"],
                sequence: 1,
                depends_on: vec!["why", "zed"],
                acts: vec![Act::Insert {
                    component: order,
                    scalar_index: 4,
                    text: "W",
                }],
            },
        ],
    }
}

/// The actor of the history `rtext-order-h1-v4`: the numbers of H1 as the last four bytes, big endian,
/// so that the order of the numbers is the order of the actor identities.
const fn h1_actor(number: u32) -> [u8; 16] {
    let bytes = number.to_be_bytes();
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, bytes[0], bytes[1], bytes[2], bytes[3],
    ]
}

/// `rtext-order-h1-v4` (RM4.7 review fix, X2, SPEC-005 sections 7 and 8.2): the history H1 of the RM4.7
/// review, eight steps by eight actors (the numbers are the actor identities, in ascending order), in
/// which a replica restored from a snapshot ordered the text differently from a replica that applied
/// the same changes live, with equal state hashes. Every origin is honest in the view of its author:
/// each step is one typed insert at a gap of the text that its actor sees.
///
/// E (10) creates the root text "E". Z (11) and W (12), concurrently, insert before E. Q (1), having
/// applied E, Z, and W, inserts between Z and W. P0 (2) inserts "0", and P (3) inserts "P", each
/// having applied E and Z, concurrently, between Z and E. X (20), having applied E, Z, P0, and P,
/// inserts between P0 and P; Y (21), having applied E, Z, W, P0, and Q, inserts between P0 and Q. The
/// steps are named by their letters; every step inserts its own letter, except P0.
///
/// The text by SPEC-005 is `Z0YXPQWE`, derived by hand. Z and W are left children of E (E is the
/// right origin and START already has the right child E), ordered by AtomId: Z, W. Q, P0, and P are
/// right children of Z, with the right origins W, E, and E: the later right origin first (E follows
/// W), P0 before P by AtomId, then Q. X and Y are right children of P0, with the right origins P and
/// Q: P precedes Q, so Q is the later origin and Y comes first, then X, although the AtomId of X is
/// the lower. In order: Z, then P0 with its right children Y and X, then P, then Q, then W, then E.
/// An order that ranked right origins by AtomId instead of by their places in the text gives
/// `Z0XYPQWE`, which is what a snapshot decode gave before the fix.
pub fn rtext_order_h1() -> History {
    let text = "text";
    let step = |label,
                number,
                observes: Vec<Label>,
                depends_on: Vec<Label>,
                scalar_index,
                text_to_insert| Step {
        label,
        actor: h1_actor(number),
        observes,
        sequence: 1,
        depends_on,
        acts: vec![Act::Insert {
            component: text,
            scalar_index,
            text: text_to_insert,
        }],
    };
    History {
        case: "rtext-order-h1-v4",
        document: [0xb1; 16],
        scope: [0xc1; 16],
        steps: vec![
            Step {
                label: "e",
                actor: h1_actor(10),
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    Act::RootText { label: text },
                    Act::Insert {
                        component: text,
                        scalar_index: 0,
                        text: "E",
                    },
                ],
            },
            step("z", 11, vec!["e"], vec!["e"], 0, "Z"),
            step("w", 12, vec!["e"], vec!["e"], 0, "W"),
            step("q", 1, vec!["e", "z", "w"], vec!["z", "w"], 1, "Q"),
            step("p0", 2, vec!["e", "z"], vec!["z"], 1, "0"),
            step("p", 3, vec!["e", "z"], vec!["z"], 1, "P"),
            step("x", 20, vec!["e", "z", "p0", "p"], vec!["p0", "p"], 2, "X"),
            step(
                "y",
                21,
                vec!["e", "z", "w", "p0", "q"],
                vec!["p0", "q"],
                2,
                "Y",
            ),
        ],
    }
}

/// `rtext-order-h0-v4` (RM4.7 review fix, X2 addition of the planner, SPEC-005 sections 7 and 8.2): the
/// smallest honest history that an AtomId-ranked rebuild orders differently from a live replica, H0,
/// seven typed inserts by seven actors (the numbers v 4, w 5, u 2, p 3, q 1, x 6, y 7 are the actor
/// identities, in ascending order), after a step by actor 100 that creates the empty root text.
///
/// v and w, having seen only the creation, insert into the empty text concurrently. u and p, each having
/// applied v, insert after v. q, having applied v and w, inserts between them. x, having applied v, u,
/// and p, inserts between u and p; y, having applied v, w, u, and q, inserts between u and q. Every step
/// inserts its own letter.
///
/// The text by SPEC-005 is `vuyxpqw`, derived by hand. v and w are right children of START with the same
/// right origin END, so v (4) comes before w (5). u, p, and q are right children of v with the right
/// origins END, END, and w: the later right origin first (END follows w), u before p by AtomId, then q. x
/// and y are right children of u with the right origins p and q: p precedes q, so q is the later origin
/// and y comes first, then x, although the AtomId of x is the lower. In order: v, then u with its right
/// children y and x, then p, then q, then w. An AtomId-ranked rebuild gives `vuxypqw`. Seven inserts is
/// the minimum for such an inversion: it needs a parent (u) with two right children (x and y) whose
/// right origins (p and q) differ, the common ancestor (v) of those two origins, different from START
/// and from u, and a right origin (w) of one of the children of v that lies outside the subtree of v.
pub fn rtext_order_h0() -> History {
    let text = "text";
    let step = |label,
                number,
                observes: Vec<Label>,
                depends_on: Vec<Label>,
                scalar_index,
                text_to_insert| Step {
        label,
        actor: h1_actor(number),
        observes,
        sequence: 1,
        depends_on,
        acts: vec![Act::Insert {
            component: text,
            scalar_index,
            text: text_to_insert,
        }],
    };
    History {
        case: "rtext-order-h0-v4",
        document: [0xb2; 16],
        scope: [0xc2; 16],
        steps: vec![
            Step {
                label: "base",
                actor: h1_actor(100),
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![Act::RootText { label: text }],
            },
            step("v", 4, vec!["base"], vec!["base"], 0, "v"),
            step("w", 5, vec!["base"], vec!["base"], 0, "w"),
            step("u", 2, vec!["base", "v"], vec!["v"], 1, "u"),
            step("p", 3, vec!["base", "v"], vec!["v"], 1, "p"),
            step("q", 1, vec!["base", "v", "w"], vec!["v", "w"], 1, "q"),
            step("x", 6, vec!["base", "v", "u", "p"], vec!["u", "p"], 2, "x"),
            step(
                "y",
                7,
                vec!["base", "v", "w", "u", "q"],
                vec!["u", "q"],
                2,
                "y",
            ),
        ],
    }
}

/// `snapshot-tail-v4`: a snapshot plus a tail. Actors 0x03 and 0x04 author the snapshot prefix (a
/// dataset and one cell write); actor 0xfa, having applied only the dataset, writes the same cell
/// concurrently, and that change is the tail applied to the restored snapshot.
pub fn snapshot_tail() -> History {
    let dataset = "dataset";
    History {
        case: "snapshot-tail-v4",
        document: [0x33; 16],
        scope: [0x66; 16],
        steps: vec![
            Step {
                label: "author",
                actor: [0x03; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![Act::Dataset {
                    label: dataset,
                    fields: vec![("score", DatasetFieldType::Int)],
                }],
            },
            Step {
                label: "base",
                actor: [0x04; 16],
                observes: vec!["author"],
                sequence: 1,
                depends_on: vec!["author"],
                acts: vec![Act::Cell {
                    dataset,
                    row: "row",
                    field: "score",
                    value: 4,
                }],
            },
            Step {
                label: "tail",
                actor: [0xfa; 16],
                observes: vec!["author"],
                sequence: 1,
                depends_on: vec!["author"],
                acts: vec![Act::Cell {
                    dataset,
                    row: "row",
                    field: "score",
                    value: 10,
                }],
            },
        ],
    }
}

/// `placed-hierarchy-and-lifecycle-v4`: a container hierarchy with attach, move, detach,
/// tombstone, and restore. Actor 0x01 introduces the example container (131), creates three
/// containers and three paragraphs (129), places them, moves a paragraph into a container,
/// detaches one paragraph, and tombstones a container that holds a paragraph (the cascade records
/// it). Its second change moves one container into another and restores the tombstoned container
/// (the restore re-attaches the cascaded paragraph). Actor 0x02 concurrently moves the second
/// container into the first (a placement cycle), attaches the detached paragraph into the aside
/// slot, and creates and places a heading.
///
/// The heading is created by the last actor. The shape dates from RM4.5 R2c, when a generic
/// register whose creating operation a clock mutation uncovers was refused as an envelope error
/// before the placement class could be reported. RM4.5 review fix F1 moved the register checks
/// after the wrapper validation, so the shape no longer matters to the pins of
/// `malformed_clock_error_classes_match_head_for_every_golden_mutation`; it is kept so that the
/// golden bytes stay what they were.
pub fn placed_hierarchy() -> Result<History, String> {
    let container = Definition::Custom(container_definition()?);
    let create_container = |label| Act::Create {
        label,
        definition: container.clone(),
        fields: vec![],
    };
    let create_paragraph = |label| Act::Create {
        label,
        definition: Definition::Official("core.paragraph", 1),
        fields: vec![],
    };
    let root = |component, before| Act::Attach {
        component,
        to: Where::Root,
        before,
        after: Beside::End,
    };
    Ok(History {
        case: "placed-hierarchy-and-lifecycle-v4",
        document: [0x11; 16],
        scope: [0x22; 16],
        steps: vec![
            Step {
                label: "setup",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    Act::Append(vec![container_definition()?]),
                    create_container("A"),
                    create_container("B"),
                    create_container("C"),
                    create_paragraph("P1"),
                    create_paragraph("P2"),
                    create_paragraph("P3"),
                    root("A", Beside::Start),
                    root("B", Beside::Component("A")),
                    root("C", Beside::Component("B")),
                    root("P1", Beside::Component("C")),
                    root("P2", Beside::Component("P1")),
                    Act::Attach {
                        component: "P3",
                        to: Where::Slot("C", "children"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Move {
                        component: "P1",
                        to: Where::Slot("A", "children"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Detach("P2"),
                    Act::Tombstone("C"),
                ],
            },
            Step {
                label: "restructure",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 2,
                depends_on: vec!["setup"],
                acts: vec![
                    Act::Move {
                        component: "A",
                        to: Where::Slot("B", "children"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Restore {
                        component: "C",
                        to: Where::Root,
                        before: Beside::Component("B"),
                        after: Beside::End,
                    },
                ],
            },
            Step {
                label: "concurrent",
                actor: [0x02; 16],
                observes: vec!["setup"],
                sequence: 1,
                depends_on: vec!["setup"],
                acts: vec![
                    Act::Move {
                        component: "B",
                        to: Where::Slot("A", "children"),
                        before: Beside::Component("P1"),
                        after: Beside::End,
                    },
                    Act::Attach {
                        component: "P2",
                        to: Where::Slot("A", "aside"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Create {
                        label: "H",
                        definition: Definition::Official("core.heading", 1),
                        fields: vec![("level", 1)],
                    },
                    Act::Attach {
                        component: "H",
                        to: Where::Root,
                        before: Beside::Start,
                        after: Beside::End,
                    },
                ],
            },
        ],
    })
}

/// A manifest with the shape of the official `core.paragraph@1`, retyped as `type_id`, with the given
/// slots and the optional `root_placeable` flag (ADR-0022 decision 6).
fn shaped_definition(
    type_id: &str,
    slots: Vec<(&str, CanonicalValue)>,
    root_placeable: Option<bool>,
) -> Result<CanonicalValue, String> {
    let mut manifest = super::derived_definition(("core.paragraph", 1), type_id, 1, None)?;
    let CanonicalValue::Map(entries) = &mut manifest else {
        return Err("manifest must be a map".into());
    };
    entries.retain(|(key, _)| {
        key != &CanonicalValue::Text("slots".into())
            && key != &CanonicalValue::Text("root_placeable".into())
    });
    entries.push((
        CanonicalValue::Text("slots".into()),
        CanonicalValue::Map(
            slots
                .into_iter()
                .map(|(name, spec)| (CanonicalValue::Text(name.into()), spec))
                .collect(),
        ),
    ));
    if let Some(flag) = root_placeable {
        entries.push((
            CanonicalValue::Text("root_placeable".into()),
            CanonicalValue::Bool(flag),
        ));
    }
    Ok(manifest)
}

/// The type identifiers of the table case.
pub const TABLE: &str = "example.table";
pub const COLUMN: &str = "example.column";
pub const ROW: &str = "example.row";

/// `example.table` with a `columns` and a `rows` slot.
pub fn table_definition() -> Result<CanonicalValue, String> {
    shaped_definition(
        TABLE,
        vec![
            ("columns", slot(&[(COLUMN, 1)], None)),
            ("rows", slot(&[(ROW, 1)], None)),
        ],
        None,
    )
}

/// `example.column`: meaningful only inside a table, so it is not root placeable.
pub fn column_definition() -> Result<CanonicalValue, String> {
    shaped_definition(COLUMN, vec![], Some(false))
}

/// `example.row`: not root placeable, with the slot family `cell` keyed by a column that is
/// attached in the `columns` slot of the row's table (ADR-0023 decision 2).
pub fn row_definition() -> Result<CanonicalValue, String> {
    let mut cell = slot(&[("core.paragraph", 1)], None);
    let CanonicalValue::Map(entries) = &mut cell else {
        return Err("slot must be a map".into());
    };
    entries.push((
        CanonicalValue::Text("slot_family".into()),
        CanonicalValue::Map(vec![
            (
                CanonicalValue::Text("key_definition".into()),
                CanonicalValue::Map(vec![
                    (
                        CanonicalValue::Text("schema_version".into()),
                        CanonicalValue::Int(1),
                    ),
                    (
                        CanonicalValue::Text("type_id".into()),
                        CanonicalValue::Text(COLUMN.into()),
                    ),
                ]),
            ),
            (
                CanonicalValue::Text("key_slot".into()),
                CanonicalValue::Text("columns".into()),
            ),
            (
                CanonicalValue::Text("prefix".into()),
                CanonicalValue::Text("cell".into()),
            ),
        ]),
    ));
    shaped_definition(ROW, vec![("cell", cell)], Some(false))
}

fn paragraph(label: Label) -> Act {
    Act::Create {
        label,
        definition: Definition::Official("core.paragraph", 1),
        fields: vec![],
    }
}

fn at_root(component: Label, before: Beside, after: Beside) -> Act {
    Act::Attach {
        component,
        to: Where::Root,
        before,
        after,
    }
}

/// `placed-inverted-anchors-v4`: BK2 (owner decision 1). Actor 0x01 places three paragraphs at the
/// root in order and then moves the first with its anchors inverted (before is the last sibling and
/// after is the second), which lands it immediately after `before`. Actor 0x02 concurrently moves
/// the last paragraph to the front.
pub fn placed_inverted_anchors() -> Result<History, String> {
    Ok(History {
        case: "placed-inverted-anchors-v4",
        document: [0x31; 16],
        scope: [0x32; 16],
        steps: vec![
            Step {
                label: "setup",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    paragraph("A"),
                    paragraph("B"),
                    paragraph("C"),
                    at_root("A", Beside::Start, Beside::End),
                    at_root("B", Beside::Component("A"), Beside::End),
                    at_root("C", Beside::Component("B"), Beside::End),
                ],
            },
            Step {
                label: "invert",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 2,
                depends_on: vec!["setup"],
                acts: vec![Act::Move {
                    component: "A",
                    to: Where::Root,
                    before: Beside::Component("C"),
                    after: Beside::Component("B"),
                }],
            },
            Step {
                label: "concurrent",
                actor: [0x02; 16],
                observes: vec!["setup"],
                sequence: 1,
                depends_on: vec!["setup"],
                acts: vec![Act::Move {
                    component: "C",
                    to: Where::Root,
                    before: Beside::Start,
                    after: Beside::Component("A"),
                }],
            },
        ],
    })
}

/// `placed-restore-cascade-families-v4`: BK6 and ADR-0023 rules F2 to F4. Actor 0x01 builds a table
/// with two columns, a row, and a paragraph in each cell (the slot family `cell`), then tombstones
/// the row (the cascade reaches the family children) and restores it (the cascade returns them in
/// their prior families). Actor 0x02 concurrently tombstones the second column and detaches the
/// first cell.
pub fn placed_restore_cascade_families() -> Result<History, String> {
    let custom = |manifest: Result<CanonicalValue, String>| manifest.map(Definition::Custom);
    Ok(History {
        case: "placed-restore-cascade-families-v4",
        document: [0x33; 16],
        scope: [0x34; 16],
        steps: vec![
            Step {
                label: "setup",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    Act::Append(vec![
                        table_definition()?,
                        column_definition()?,
                        row_definition()?,
                    ]),
                    Act::Create {
                        label: "T",
                        definition: custom(table_definition())?,
                        fields: vec![],
                    },
                    Act::Create {
                        label: "C1",
                        definition: custom(column_definition())?,
                        fields: vec![],
                    },
                    Act::Create {
                        label: "C2",
                        definition: custom(column_definition())?,
                        fields: vec![],
                    },
                    Act::Create {
                        label: "R",
                        definition: custom(row_definition())?,
                        fields: vec![],
                    },
                    paragraph("P1"),
                    paragraph("P2"),
                    at_root("T", Beside::Start, Beside::End),
                    Act::Attach {
                        component: "C1",
                        to: Where::Slot("T", "columns"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Attach {
                        component: "C2",
                        to: Where::Slot("T", "columns"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Attach {
                        component: "R",
                        to: Where::Slot("T", "rows"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Attach {
                        component: "P1",
                        to: Where::Family("R", "cell", "C1"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                    Act::Attach {
                        component: "P2",
                        to: Where::Family("R", "cell", "C2"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                ],
            },
            Step {
                label: "cycle",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 2,
                depends_on: vec!["setup"],
                acts: vec![
                    Act::Tombstone("R"),
                    Act::Restore {
                        component: "R",
                        to: Where::Slot("T", "rows"),
                        before: Beside::Start,
                        after: Beside::End,
                    },
                ],
            },
            Step {
                label: "concurrent",
                actor: [0x02; 16],
                observes: vec!["setup"],
                sequence: 1,
                depends_on: vec!["setup"],
                acts: vec![Act::Tombstone("C2"), Act::Detach("P1")],
            },
        ],
    })
}

/// `placed-root-placeable-refusal-v4`: ADR-0022 decision 8.2, row 1. Actor 0x01 introduces the
/// column definition (not root placeable), creates a column, and appends a root Attach of it that
/// the local rules refuse and a remote peer may author. The reducer skips the placement and records
/// SlotConstraintViolation; the column stays Detached.
pub fn placed_root_placeable_refusal() -> Result<History, String> {
    Ok(History {
        case: "placed-root-placeable-refusal-v4",
        document: [0x35; 16],
        scope: [0x36; 16],
        steps: vec![Step {
            label: "setup",
            actor: [0x01; 16],
            observes: vec![],
            sequence: 1,
            depends_on: vec![],
            acts: vec![
                Act::Append(vec![column_definition()?]),
                Act::Create {
                    label: "K",
                    definition: Definition::Custom(column_definition()?),
                    fields: vec![],
                },
                Act::ForgeRootAttach("K"),
            ],
        }],
    })
}

/// `placed-concurrent-undo-redo-v4`: the incremental reducer places a late concurrent entry before
/// entries applied earlier, which undoes and redoes a suffix. Actor 0x01 places four paragraphs;
/// actors 0x02 and 0x03 concurrently move the first one to two positions, and actor 0x04
/// concurrently tombstones the third. Every delivery order of the four changes reaches one state.
pub fn placed_concurrent_undo_redo() -> Result<History, String> {
    let observer = |label, actor, act| Step {
        label,
        actor: [actor; 16],
        observes: vec!["setup"],
        sequence: 1,
        depends_on: vec!["setup"],
        acts: vec![act],
    };
    Ok(History {
        case: "placed-concurrent-undo-redo-v4",
        document: [0x37; 16],
        scope: [0x38; 16],
        steps: vec![
            Step {
                label: "setup",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    paragraph("A"),
                    paragraph("B"),
                    paragraph("C"),
                    paragraph("D"),
                    at_root("A", Beside::Start, Beside::End),
                    at_root("B", Beside::Component("A"), Beside::End),
                    at_root("C", Beside::Component("B"), Beside::End),
                    at_root("D", Beside::Component("C"), Beside::End),
                ],
            },
            observer(
                "move-late",
                0x03,
                Act::Move {
                    component: "A",
                    to: Where::Root,
                    before: Beside::Component("C"),
                    after: Beside::Component("D"),
                },
            ),
            observer(
                "move-early",
                0x02,
                Act::Move {
                    component: "A",
                    to: Where::Root,
                    before: Beside::Start,
                    after: Beside::Component("B"),
                },
            ),
            observer("tombstone", 0x04, Act::Tombstone("C")),
        ],
    })
}

/// `supported-profile-aliases-v4`: aliases appended by operation 131 with components created by
/// operation 129. Three actors each append their share of the seven re-expressed definitions; the
/// third has applied the first two changes, so its change depends on both, and after its own 131 it
/// creates a heading under one of the appended alias keys (rule R-h: the introducing 131 is earlier
/// in the same change) and a dataset under the alias `example.dataset@1` that the first change
/// introduced (rule R-h: that 131 is in its causal past).
pub fn supported_profile_aliases() -> Result<History, String> {
    let mut definitions = Vec::new();
    for ((alias_type, alias_version), _) in super::ALIAS_TEMPLATES {
        definitions.push(super::alias_definition(alias_type, alias_version)?);
    }
    let heading = super::alias_definition("example.heading", 2)?;
    let dataset = super::alias_definition("example.dataset", 1)?;
    Ok(History {
        case: "supported-profile-aliases-v4",
        document: [0; 16],
        scope: [0; 16],
        steps: vec![
            Step {
                label: "alias-a",
                actor: super::ALIAS_ACTORS[0],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![Act::Append(definitions[0..2].to_vec())],
            },
            Step {
                label: "alias-b",
                actor: super::ALIAS_ACTORS[1],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![Act::Append(definitions[2..5].to_vec())],
            },
            Step {
                label: "alias-c",
                actor: super::ALIAS_ACTORS[2],
                observes: vec!["alias-a", "alias-b"],
                sequence: 1,
                depends_on: vec!["alias-a", "alias-b"],
                acts: vec![
                    Act::Append(definitions[5..7].to_vec()),
                    Act::Create {
                        label: "heading",
                        definition: Definition::Custom(heading),
                        fields: vec![("level", 2)],
                    },
                    // The dataset alias comes from the first change, which this one observes
                    // (rule R-h). A table view over it is refused with InvalidComponentReference,
                    // because the official source field targets `core.dataset@1` only.
                    Act::DatasetOf {
                        label: "dataset",
                        definition: Definition::Custom(dataset),
                        fields: vec![
                            ("name", DatasetFieldType::Text),
                            ("score", DatasetFieldType::Int),
                        ],
                    },
                ],
            },
        ],
    })
}

/// `multi-head-v4`: two heads. Two actors each append one alias definition concurrently; a third
/// actor applies both changes and authors none, so its snapshot has two heads.
pub fn multi_head() -> Result<History, String> {
    Ok(History {
        case: "multi-head-v4",
        document: [0; 16],
        scope: [0; 16],
        steps: vec![
            Step {
                label: "chart",
                actor: [0x31; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![Act::Append(vec![super::alias_definition(
                    "example.chart-view",
                    1,
                )?])],
            },
            Step {
                label: "dataset",
                actor: [0x32; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![Act::Append(vec![super::alias_definition(
                    "example.dataset",
                    1,
                )?])],
            },
        ],
    })
}

/// The placement and creation changes of `block-kernel-v4-goldens.json`: a chain of
/// single-operation changes of one actor, after a setup change that introduces the example
/// container, creates a container, and places it. The paragraph and heading creations are the
/// generic `core.paragraph@1` and `core.heading@1` operations 129 (heading level 2). Attach, move,
/// detach, tombstone, and restore each carry one operation 128 at index zero.
pub fn placement_vectors() -> Result<History, String> {
    let single = |label, sequence, previous, act| Step {
        label,
        actor: [0x01; 16],
        observes: vec![],
        sequence,
        depends_on: vec![previous],
        acts: vec![act],
    };
    Ok(History {
        case: "placement-changes",
        document: [0x01; 16],
        scope: [0x02; 16],
        steps: vec![
            Step {
                label: "setup",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    Act::Append(vec![container_definition()?]),
                    Act::Create {
                        label: "parent",
                        definition: Definition::Custom(container_definition()?),
                        fields: vec![],
                    },
                    Act::Attach {
                        component: "parent",
                        to: Where::Root,
                        before: Beside::Start,
                        after: Beside::End,
                    },
                ],
            },
            single(
                "create-paragraph",
                2,
                "setup",
                Act::Create {
                    label: "child",
                    definition: Definition::Official("core.paragraph", 1),
                    fields: vec![],
                },
            ),
            single(
                "create-heading",
                3,
                "create-paragraph",
                Act::Create {
                    label: "heading",
                    definition: Definition::Official("core.heading", 1),
                    fields: vec![("level", 2)],
                },
            ),
            single(
                "attach",
                4,
                "create-heading",
                Act::Attach {
                    component: "child",
                    to: Where::Root,
                    before: Beside::Start,
                    after: Beside::End,
                },
            ),
            single(
                "move",
                5,
                "attach",
                Act::Move {
                    component: "child",
                    to: Where::Slot("parent", "children"),
                    before: Beside::Start,
                    after: Beside::End,
                },
            ),
            single("detach", 6, "move", Act::Detach("child")),
            single("tombstone", 7, "detach", Act::Tombstone("child")),
            single(
                "restore",
                8,
                "tombstone",
                Act::Restore {
                    component: "child",
                    to: Where::Root,
                    before: Beside::Start,
                    after: Beside::End,
                },
            ),
        ],
    })
}

#[cfg(test)]
mod tests {
    //! Failure modes of the history executor (RM4.5 R2b, ruling K1), written before the checks they
    //! guard were relied on: the description must not drift from the bytes it produces.
    //!
    //! 1. A declared sequence that the runtime does not assign is refused.
    //! 2. A declared dependency set that differs from the produced change is refused, in both
    //!    directions (a missing dependency and an extra one).
    //! 3. A step that observes a step authored later, or that names a label no step created, is
    //!    refused.
    //! 4. The same description executes to the same bytes (the histories are deterministic).
    //! 5. Every case reaches one canonical state under every delivery order of its changes.

    use super::*;

    fn refusal(history: &History) -> String {
        execute(history).expect_err("the description must be refused")
    }

    #[test]
    fn a_declared_sequence_the_runtime_does_not_assign_is_refused() {
        let mut history = populated_conflict();
        history.steps[1].sequence = 2;
        assert!(refusal(&history).contains("carries sequence 1"));
    }

    #[test]
    fn declared_dependencies_must_equal_the_produced_ones() {
        let mut missing = populated_conflict();
        missing.steps[1].depends_on = vec![];
        assert!(refusal(&missing).contains("depends on"));
        let mut extra = populated_conflict();
        extra.steps[1].depends_on = vec!["author", "high"];
        assert!(
            refusal(&extra).contains("no step high"),
            "a dependency on a later step cannot be resolved"
        );
        let mut wrong = populated_conflict();
        wrong.steps[2].depends_on = vec![];
        assert!(refusal(&wrong).contains("depends on"));
    }

    #[test]
    fn observing_a_later_step_or_an_unknown_label_is_refused() {
        let mut later = populated_conflict();
        later.steps[1].observes = vec!["author", "high"];
        assert!(refusal(&later).contains("no step high"));
        let mut unknown = placed_hierarchy().unwrap();
        unknown.steps[2].acts.push(Act::Detach("missing"));
        assert!(refusal(&unknown).contains("no created component missing"));
    }

    #[test]
    fn a_description_executes_to_the_same_bytes_every_time() {
        for history in [
            populated_conflict(),
            snapshot_tail(),
            generic_conflict(),
            placed_hierarchy().unwrap(),
            supported_profile_aliases().unwrap(),
            multi_head().unwrap(),
            placement_vectors().unwrap(),
        ] {
            let first = execute(&history).unwrap();
            let second = execute(&history).unwrap();
            assert_eq!(first.steps.len(), second.steps.len(), "{}", history.case);
            for (left, right) in first.steps.iter().zip(&second.steps) {
                assert_eq!(left.change, right.change, "{} {}", history.case, left.label);
                assert_eq!(
                    left.created, right.created,
                    "{} {}",
                    history.case, left.label
                );
            }
        }
    }

    #[test]
    fn every_case_converges_under_every_delivery_order() {
        for history in [
            populated_conflict(),
            snapshot_tail(),
            generic_conflict(),
            placed_hierarchy().unwrap(),
            supported_profile_aliases().unwrap(),
            multi_head().unwrap(),
        ] {
            let executed = execute(&history).unwrap();
            // `merged` returns an error when two delivery orders reach different canonical states.
            merged(&history, &executed, [0xee; 16]).unwrap_or_else(|error| panic!("{error}"));
        }
    }
}
