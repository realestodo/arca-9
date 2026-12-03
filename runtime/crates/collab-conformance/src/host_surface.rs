//! The generic write surface of a binding, driven through the 29 conformance vectors (RM4.5 R4).
//!
//! A binding (the Rust runtime here, the C ABI in collab-ffi, the WASM binding in collab-wasm)
//! implements [`HostSurface`]: its write calls take canonical CBOR host commands (the closed
//! `host-command` grammar of schemas/wire-protocol.cddl) and report the created identities, and
//! its read calls are the reads of the binding. [`run_generic_conformance_suite`] then drives every
//! vector of the F1 suite through that surface only, so the digest list that it returns must equal
//! the Rust reference run and the frozen pin by value.
//!
//! The component commands of the vectors (a block, a dataset, a cell, a view) are
//! [`VectorCommand`]s. The driver expresses each one as generic commands, the way a connector
//! builds them: CreateComponent of the official definition (a paragraph, a heading, a dataset, a
//! table view, a chart view), AttachComponent for the placement of a block, and SetField on the
//! `cells` map for a dataset cell. A step that creates a component reports its identity, and the
//! next step of the same transaction names it (ADR-0022 rule I4). The change bytes, the change
//! identifiers, and the state hashes are the goldens that the Rust reference run checks as well.

use crate::regenerate::official_pinned_key;
use crate::vector_command::VectorCommand;
use crate::{
    abstract_text_vectors, actor, anchor_vector_golden, command_for_golden_id,
    command_vectors_golden, connector_apply_text_patches, connector_permutations,
    scalar_boundaries, snapshot_golden, transaction_lifecycle_golden, undo_vector_golden,
    AbstractTextVectorCommand, ConnectorVectorDigest,
};
use collab_history::{encode_host_step, encode_host_transaction};
use collab_runtime::sugar::TextBlockKind;
use collab_snapshot::kernel::dataset_cell_key;
use collab_types::{
    ActorId, AnchorAssociation, BlockRef, CanonicalValue, Command, ComponentId, ComponentReference,
    CreatedIdentity, DatasetCellValue, DatasetFieldType, MarkBoundaryMode, MarkValue,
    MetadataValue, Patch, PlacementTarget, ScopeId, TextId,
};
use std::collections::BTreeMap;

/// A failure of a surface call, named by the error code that the binding reports (the
/// `CollabError` code of the Rust and WASM surfaces, the status name of the C ABI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceError(pub String);

impl SurfaceError {
    fn named(code: &str) -> Self {
        Self(code.to_owned())
    }
}

/// What a commit reports: the change, the state, the patches, and the created identities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceCommit {
    pub change_id_hex: String,
    pub outbound_change: Vec<u8>,
    pub patches_cbor: Vec<u8>,
    pub state_hash_hex: String,
    pub created: Vec<CreatedIdentity>,
}

/// What one step of an open transaction reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceStep {
    pub patches_cbor: Vec<u8>,
    pub created: Vec<CreatedIdentity>,
}

/// What applying a remote change reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceApply {
    pub accepted_changes: usize,
    pub pending_changes: usize,
    pub patches_cbor: Vec<u8>,
    pub state_hash_hex: String,
}

/// The calls of a binding that the conformance suite uses. Writes take host command bytes.
pub trait HostSurface {
    type Runtime;

    fn new_runtime(&mut self, actor: ActorId) -> Self::Runtime;
    fn restore_runtime(&mut self, snapshot: &[u8], actor: ActorId) -> Self::Runtime;
    fn dispose(&mut self, runtime: Self::Runtime);

    /// Runs one host command (a step or a batch) as one atomic transaction.
    fn transact(
        &mut self,
        runtime: &mut Self::Runtime,
        undoable: bool,
        host_command: &[u8],
    ) -> Result<SurfaceCommit, SurfaceError>;
    fn begin(&mut self, runtime: &mut Self::Runtime, undoable: bool) -> Result<u64, SurfaceError>;
    fn execute(
        &mut self,
        runtime: &mut Self::Runtime,
        transaction: u64,
        host_command: &[u8],
    ) -> Result<SurfaceStep, SurfaceError>;
    fn commit(
        &mut self,
        runtime: &mut Self::Runtime,
        transaction: u64,
    ) -> Result<SurfaceCommit, SurfaceError>;
    fn abort(&mut self, runtime: &mut Self::Runtime, transaction: u64);
    fn apply_change(
        &mut self,
        runtime: &mut Self::Runtime,
        change: &[u8],
    ) -> Result<SurfaceApply, SurfaceError>;
    fn undo_change(
        &mut self,
        runtime: &mut Self::Runtime,
        change_id_hex: &str,
    ) -> Result<SurfaceCommit, SurfaceError>;

    fn visible_text(&mut self, runtime: &mut Self::Runtime, text_id: TextId) -> String;
    fn state_hash_hex(&mut self, runtime: &mut Self::Runtime) -> String;
    fn snapshot_blob(&mut self, runtime: &mut Self::Runtime) -> Vec<u8>;
    /// The canonical `registry-keys` list of the effective registry.
    fn registry_keys(&mut self, runtime: &mut Self::Runtime) -> Vec<u8>;
    fn anchor_at(
        &mut self,
        runtime: &mut Self::Runtime,
        text_id: TextId,
        scalar_index: usize,
        association: AnchorAssociation,
    ) -> Vec<u8>;
    fn resolve_anchor(&mut self, runtime: &mut Self::Runtime, anchor: &[u8]) -> usize;
    fn text_block_order(&mut self, runtime: &mut Self::Runtime) -> Vec<ComponentId>;
}

fn step_bytes(command: &Command) -> Vec<u8> {
    encode_host_step(command).expect("a host command encodes")
}

fn merge_steps(first: SurfaceStep, second: SurfaceStep) -> SurfaceStep {
    let mut patches = Patch::decode_list_v1(&first.patches_cbor).expect("step patches decode");
    patches.extend(Patch::decode_list_v1(&second.patches_cbor).expect("step patches decode"));
    let mut created = first.created;
    created.extend(second.created);
    SurfaceStep {
        patches_cbor: Patch::encode_list_v1(&patches).expect("step patches encode"),
        created,
    }
}

fn created_component(step: &SurfaceStep) -> ComponentId {
    match step.created.first() {
        Some(CreatedIdentity::Component(id)) => *id,
        other => panic!("a creating command reports its component first, got {other:?}"),
    }
}

fn columns_value(fields: &[collab_types::DatasetField]) -> CanonicalValue {
    CanonicalValue::Array(
        fields
            .iter()
            .map(|field| {
                CanonicalValue::Map(vec![
                    (
                        CanonicalValue::Text("field_id".into()),
                        CanonicalValue::Text(field.field_id.clone()),
                    ),
                    (
                        CanonicalValue::Text("type".into()),
                        CanonicalValue::Text(
                            match field.field_type {
                                DatasetFieldType::Text => "text",
                                DatasetFieldType::Int => "int",
                            }
                            .into(),
                        ),
                    ),
                ])
            })
            .collect(),
    )
}

fn create_component(
    type_id: &str,
    fields: &[(&str, CanonicalValue)],
    source: Option<ComponentId>,
) -> Command {
    Command::CreateComponent {
        definition: official_pinned_key(type_id).expect("official definition"),
        initial_fields: fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect(),
        references: source
            .map(|dataset| {
                BTreeMap::from([(
                    "source".to_owned(),
                    ComponentReference {
                        target_scope: ScopeId::default(),
                        target_component: dataset,
                    },
                )])
            })
            .unwrap_or_default(),
    }
}

/// Executes one command of a vector as generic host commands within the open transaction. A host
/// command is one step; a component command is the steps that a connector builds. The block order
/// that a text block placement reads is the committed order, which is the whole order for every
/// vector (a block is the first placement of its transaction).
fn execute_generic<S: HostSurface>(
    surface: &mut S,
    runtime: &mut S::Runtime,
    transaction: u64,
    command: &VectorCommand,
) -> Result<SurfaceStep, SurfaceError> {
    match command {
        VectorCommand::Host(command) => surface.execute(runtime, transaction, &step_bytes(command)),
        VectorCommand::TextBlock { kind, block_index } => {
            let (type_id, fields): (&str, Vec<(&str, CanonicalValue)>) = match kind {
                TextBlockKind::Paragraph => ("core.paragraph", Vec::new()),
                TextBlockKind::Heading { level } => (
                    "core.heading",
                    vec![("level", CanonicalValue::Int(i128::from(*level)))],
                ),
            };
            let ordered = surface.text_block_order(runtime);
            if *block_index > ordered.len() {
                return Err(SurfaceError::named("InvalidRange"));
            }
            let created = surface.execute(
                runtime,
                transaction,
                &step_bytes(&create_component(type_id, &fields, None)),
            )?;
            let component = created_component(&created);
            let before = match block_index.checked_sub(1) {
                None => BlockRef::Start,
                Some(previous) => BlockRef::Component(ordered[previous]),
            };
            let after = ordered
                .get(*block_index)
                .copied()
                .map_or(BlockRef::End, BlockRef::Component);
            let placed = surface.execute(
                runtime,
                transaction,
                &step_bytes(&Command::AttachComponent {
                    component_id: component,
                    target: PlacementTarget::ScopeRoot,
                    before,
                    after,
                }),
            )?;
            Ok(merge_steps(created, placed))
        }
        VectorCommand::Dataset { fields } => surface.execute(
            runtime,
            transaction,
            &step_bytes(&create_component(
                "core.dataset",
                &[("columns", columns_value(fields))],
                None,
            )),
        ),
        VectorCommand::DatasetCell {
            dataset_id,
            row_id,
            field_id,
            value,
        } => surface.execute(
            runtime,
            transaction,
            &step_bytes(&Command::SetField {
                component_id: *dataset_id,
                field: "cells".into(),
                key: Some(dataset_cell_key(row_id, field_id).expect("dataset cell key")),
                value: MarkValue::Set(match value {
                    DatasetCellValue::Text(text) => CanonicalValue::Text(text.clone()),
                    DatasetCellValue::Int(number) => CanonicalValue::Int(i128::from(*number)),
                }),
            }),
        ),
        VectorCommand::TableView { dataset_id } => surface.execute(
            runtime,
            transaction,
            &step_bytes(&create_component("core.table-view", &[], Some(*dataset_id))),
        ),
        VectorCommand::ChartView {
            dataset_id,
            label_field_id,
            value_field_id,
        } => surface.execute(
            runtime,
            transaction,
            &step_bytes(&create_component(
                "core.chart-view",
                &[
                    ("label_field", CanonicalValue::Text(label_field_id.clone())),
                    ("value_field", CanonicalValue::Text(value_field_id.clone())),
                ],
                Some(*dataset_id),
            )),
        ),
    }
}

/// Commits host `commands` as one change through the generic surface: a single command goes through
/// the one-shot entry as a step, several as a batch.
fn transact_generic<S: HostSurface>(
    surface: &mut S,
    runtime: &mut S::Runtime,
    commands: &[Command],
) -> Result<SurfaceCommit, SurfaceError> {
    let bytes = match commands {
        [single] => step_bytes(single),
        many => encode_host_transaction(many).expect("a host batch encodes"),
    };
    surface.transact(runtime, true, &bytes)
}

/// Commits `commands` as one change through the generic surface. A list of host commands goes
/// through the one-shot entry; a list that holds a component command is stepped inside one
/// transaction, and a failing step aborts it.
fn transact_vector_generic<S: HostSurface>(
    surface: &mut S,
    runtime: &mut S::Runtime,
    commands: &[VectorCommand],
) -> Result<SurfaceCommit, SurfaceError> {
    let host: Option<Vec<Command>> = commands
        .iter()
        .map(|command| match command {
            VectorCommand::Host(command) => Some(command.clone()),
            _ => None,
        })
        .collect();
    if let Some(host) = host {
        return transact_generic(surface, runtime, &host);
    }
    let transaction = surface.begin(runtime, true)?;
    for command in commands {
        if let Err(error) = execute_generic(surface, runtime, transaction, command) {
            surface.abort(runtime, transaction);
            return Err(error);
        }
    }
    surface.commit(runtime, transaction)
}

fn text_commands(vector: &[AbstractTextVectorCommand], text_id: TextId) -> Vec<Command> {
    vector
        .iter()
        .map(|command| match command {
            AbstractTextVectorCommand::Insert { scalar_index, text } => Command::InsertText {
                text_id,
                scalar_index: *scalar_index,
                text: text.clone(),
            },
            AbstractTextVectorCommand::Delete {
                start_scalar,
                end_scalar,
            } => Command::DeleteText {
                text_id,
                start_scalar: *start_scalar,
                end_scalar: *end_scalar,
            },
        })
        .collect()
}

/// Creates one root text through `surface` and fills it with `initial` (nothing when it is empty),
/// in ONE change, stepping the transaction the way every binding does: the operation 36 is stepped
/// first, its derived identity is read from the created list of that step, and the insert names it
/// (ADR-0022 decision 2.3 and rule I4).
fn create_text_with<S: HostSurface>(
    surface: &mut S,
    runtime: &mut S::Runtime,
    initial: &str,
) -> (TextId, SurfaceCommit) {
    let transaction = surface
        .begin(runtime, true)
        .expect("the root text transaction opens");
    let created = surface
        .execute(runtime, transaction, &step_bytes(&Command::CreateRootText))
        .expect("the root text creation steps");
    let text_id = match created.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text creation reports one root text, got {other:?}"),
    };
    if !initial.is_empty() {
        surface
            .execute(
                runtime,
                transaction,
                &step_bytes(&Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: initial.into(),
                }),
            )
            .expect("the first text steps");
    }
    let commit = surface
        .commit(runtime, transaction)
        .expect("the root text transaction commits");
    (text_id, commit)
}

fn insert(text_id: TextId, scalar_index: usize, text: &str) -> Vec<Command> {
    vec![Command::InsertText {
        text_id,
        scalar_index,
        text: text.into(),
    }]
}

fn association(name: &str) -> AnchorAssociation {
    match name {
        "BeforeConcurrent" => AnchorAssociation::BeforeConcurrent,
        "AfterConcurrent" => AnchorAssociation::AfterConcurrent,
        other => panic!("unsupported anchor association {other}"),
    }
}

fn digest(
    id: &str,
    kind: &str,
    visible_text: String,
    state_hash_hex: String,
) -> ConnectorVectorDigest {
    ConnectorVectorDigest {
        id: id.to_owned(),
        kind: kind.to_owned(),
        visible_text,
        state_hash_hex,
    }
}

/// The populated golden document, authored through the generic surface (the counterpart of
/// `build_populated_golden_document`): one transaction stepped command by command, then two more
/// changes.
fn build_populated_generic<S: HostSurface>(surface: &mut S) -> (S::Runtime, TextId) {
    let mut runtime = surface.new_runtime(actor("00000000000000000000000000000001"));
    let transaction = surface
        .begin(&mut runtime, true)
        .expect("populated transaction");
    let run = |surface: &mut S, runtime: &mut S::Runtime, command: VectorCommand| {
        execute_generic(surface, runtime, transaction, &command).expect("populated step")
    };
    run(
        surface,
        &mut runtime,
        VectorCommand::TextBlock {
            kind: TextBlockKind::Paragraph,
            block_index: 0,
        },
    );
    // The text is one root text that the transaction creates; its identity is read from the step.
    let created = run(surface, &mut runtime, Command::CreateRootText.into());
    let text_id = match created.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text creation reports one root text, got {other:?}"),
    };
    run(
        surface,
        &mut runtime,
        Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "abcd".into(),
        }
        .into(),
    );
    run(
        surface,
        &mut runtime,
        Command::CreateTextComment {
            text_id,
            start_scalar: 0,
            end_scalar: 2,
            body: "note".into(),
            created_by: MetadataValue::Text("tester".into()),
            quoted_context: Some("ab".into()),
        }
        .into(),
    );
    let created = run(
        surface,
        &mut runtime,
        VectorCommand::Dataset {
            fields: vec![
                collab_types::DatasetField {
                    field_id: "name".into(),
                    field_type: DatasetFieldType::Text,
                },
                collab_types::DatasetField {
                    field_id: "score".into(),
                    field_type: DatasetFieldType::Int,
                },
            ],
        },
    );
    let dataset_id = created_component(&created);
    run(
        surface,
        &mut runtime,
        VectorCommand::TableView { dataset_id },
    );
    run(
        surface,
        &mut runtime,
        VectorCommand::ChartView {
            dataset_id,
            label_field_id: "name".into(),
            value_field_id: "score".into(),
        },
    );
    run(
        surface,
        &mut runtime,
        VectorCommand::DatasetCell {
            dataset_id,
            row_id: "row-1".into(),
            field_id: "name".into(),
            value: DatasetCellValue::Text("Ada".into()),
        },
    );
    run(
        surface,
        &mut runtime,
        VectorCommand::DatasetCell {
            dataset_id,
            row_id: "row-1".into(),
            field_id: "score".into(),
            value: DatasetCellValue::Int(9),
        },
    );
    surface
        .commit(&mut runtime, transaction)
        .expect("populated commit");
    transact_generic(surface, &mut runtime, &insert(text_id, 0, "XY"))
        .expect("populated second run");
    transact_generic(
        surface,
        &mut runtime,
        &[Command::DeleteText {
            text_id,
            start_scalar: 2,
            end_scalar: 4,
        }],
    )
    .expect("populated deletion");
    (runtime, text_id)
}

/// Drives the 29 vectors of the F1 suite through `surface` and returns their digests in suite
/// order. Every change identifier, change byte string, and state hash that the reference run
/// (`run_connector_conformance_suite`) checks against a golden is checked here as well.
pub fn run_generic_conformance_suite<S: HostSurface>(
    surface: &mut S,
) -> Vec<ConnectorVectorDigest> {
    let mut digests = run_abstract_vectors(surface);
    digests.extend(run_binary_vectors(surface));
    digests
}

fn run_abstract_vectors<S: HostSurface>(surface: &mut S) -> Vec<ConnectorVectorDigest> {
    let base_actor = actor("00000000000000000000000000000001");
    let observer_actor = actor("00000000000000000000000000000009");
    let mut digests = Vec::new();

    // 1. text-v1
    for case in abstract_text_vectors() {
        if case.id == "unicode-index-conversion" {
            let mut runtime = surface.new_runtime(base_actor);
            let (text_id, commit) = create_text_with(surface, &mut runtime, &case.initial);
            for (scalar, _, _) in scalar_boundaries(&case.initial) {
                let anchor = surface.anchor_at(
                    &mut runtime,
                    text_id,
                    scalar,
                    AnchorAssociation::BeforeConcurrent,
                );
                assert_eq!(surface.resolve_anchor(&mut runtime, &anchor), scalar);
            }
            let visible = surface.visible_text(&mut runtime, text_id);
            assert_eq!(visible, case.expected_visible_text);
            assert_eq!(commit.state_hash_hex, case.expected_state_hash_hex);
            surface.dispose(runtime);
            digests.push(digest(&case.id, "text-v1", visible, commit.state_hash_hex));
            continue;
        }
        let mut base = surface.new_runtime(base_actor);
        let (text_id, _) = create_text_with(surface, &mut base, &case.initial);
        for mark in &case.setup_marks {
            let boundary_mode = match mark.boundary_mode.as_str() {
                "Fixed" => MarkBoundaryMode::Fixed,
                "Expanding" => MarkBoundaryMode::Expanding,
                other => panic!("unsupported boundary mode {other}"),
            };
            transact_generic(
                surface,
                &mut base,
                &[Command::SetMark {
                    text_id,
                    start_scalar: mark.start_scalar,
                    end_scalar: mark.end_scalar,
                    key: mark.key.clone(),
                    value: CanonicalValue::Bool(mark.value),
                    boundary_mode,
                }],
            )
            .expect("setup mark");
        }
        let mut anchor_blobs = BTreeMap::new();
        for spec in &case.anchors {
            let blob = surface.anchor_at(
                &mut base,
                text_id,
                spec.scalar_index,
                association(&spec.association),
            );
            anchor_blobs.insert(spec.name.clone(), blob);
        }
        let base_snapshot = surface.snapshot_blob(&mut base);
        let base_visible = surface.visible_text(&mut base, text_id);
        surface.dispose(base);

        let mut branch_changes = Vec::new();
        for branch in &case.branches {
            let mut branch_runtime =
                surface.restore_runtime(&base_snapshot, actor(&branch.actor_id_hex));
            let commit = transact_generic(
                surface,
                &mut branch_runtime,
                &text_commands(&branch.commands, text_id),
            )
            .expect("branch commit");
            branch_changes.push(commit.outbound_change);
            surface.dispose(branch_runtime);
        }
        let mut canonical_hash: Option<String> = None;
        let mut canonical_visible: Option<String> = None;
        for delivery in &case.deliveries {
            let mut replica = surface.restore_runtime(&base_snapshot, base_actor);
            let mut projection = base_visible.clone();
            let mut accepted = 0usize;
            for &index in delivery {
                let applied = surface
                    .apply_change(&mut replica, &branch_changes[index])
                    .expect("delivery");
                accepted += applied.accepted_changes;
                let patches = Patch::decode_list_v1(&applied.patches_cbor).expect("patches");
                projection = connector_apply_text_patches(projection, &patches);
                assert_eq!(
                    projection,
                    surface.visible_text(&mut replica, text_id),
                    "case {} patch projection diverged",
                    case.id
                );
            }
            let visible = surface.visible_text(&mut replica, text_id);
            assert_eq!(visible, case.expected_visible_text, "case {}", case.id);
            for forbidden in &case.forbidden_substrings {
                assert!(!visible.contains(forbidden), "case {}", case.id);
            }
            for run in &case.contiguous_runs {
                assert!(visible.contains(run), "case {}", case.id);
            }
            for (name, expected) in &case.resolved_scalar_indexes {
                let blob = anchor_blobs.get(name).expect("anchor blob");
                assert_eq!(
                    surface.resolve_anchor(&mut replica, blob),
                    *expected,
                    "case {} anchor {name}",
                    case.id
                );
            }
            if let Some(expected) = case.expected_change_applied_count {
                assert_eq!(accepted, expected, "case {}", case.id);
            }
            let hash = surface.state_hash_hex(&mut replica);
            assert_eq!(hash, case.expected_state_hash_hex, "case {} hash", case.id);
            match &canonical_hash {
                Some(previous) => assert_eq!(previous, &hash, "case {} diverged", case.id),
                None => {
                    canonical_hash = Some(hash);
                    canonical_visible = Some(visible);
                }
            }
            surface.dispose(replica);
        }
        digests.push(digest(
            &case.id,
            "text-v1",
            canonical_visible.expect("a delivery ran"),
            canonical_hash.expect("a delivery ran"),
        ));
    }

    // 2. replication-v1. The first change of an author creates the root text that it fills
    // (ADR-0022 decision 2.3, RT1); the three-change vectors share one text that a base document
    // creates and every author restores.
    {
        // child-before-parent
        let mut author = surface.new_runtime(base_actor);
        let (text_id, a1) = create_text_with(surface, &mut author, "a1");
        let a2 = transact_generic(surface, &mut author, &insert(text_id, 2, "a2")).unwrap();
        let mut replica = surface.new_runtime(observer_actor);
        let first = surface
            .apply_change(&mut replica, &a2.outbound_change)
            .unwrap();
        assert_eq!((first.accepted_changes, first.pending_changes), (0, 1));
        assert!(Patch::decode_list_v1(&first.patches_cbor)
            .unwrap()
            .is_empty());
        let second = surface
            .apply_change(&mut replica, &a1.outbound_change)
            .unwrap();
        assert_eq!((second.accepted_changes, second.pending_changes), (2, 0));
        let visible = surface.visible_text(&mut replica, text_id);
        assert_eq!(visible, "a1a2");
        let hash = surface.state_hash_hex(&mut replica);
        assert_eq!(hash, surface.state_hash_hex(&mut author));
        digests.push(digest(
            "child-before-parent",
            "replication-v1",
            visible,
            hash,
        ));
        surface.dispose(author);
        surface.dispose(replica);
    }
    {
        // duplicate-change
        let mut author = surface.new_runtime(base_actor);
        let (text_id, a1) = create_text_with(surface, &mut author, "a1");
        let mut replica = surface.new_runtime(observer_actor);
        let first = surface
            .apply_change(&mut replica, &a1.outbound_change)
            .unwrap();
        assert_eq!((first.accepted_changes, first.pending_changes), (1, 0));
        for _ in 0..2 {
            let dup = surface
                .apply_change(&mut replica, &a1.outbound_change)
                .unwrap();
            assert_eq!((dup.accepted_changes, dup.pending_changes), (0, 0));
            assert!(Patch::decode_list_v1(&dup.patches_cbor).unwrap().is_empty());
        }
        let visible = surface.visible_text(&mut replica, text_id);
        assert_eq!(visible, "a1");
        let hash = surface.state_hash_hex(&mut replica);
        digests.push(digest("duplicate-change", "replication-v1", visible, hash));
        surface.dispose(author);
        surface.dispose(replica);
    }
    {
        // actor-fork-deterministic-winner: two replicas of one actor create the same root text
        // (the identity derives from the actor and the sequence) and fill it differently.
        let mut author_a = surface.new_runtime(base_actor);
        let mut author_b = surface.new_runtime(base_actor);
        let (text_id, fork_a) = create_text_with(surface, &mut author_a, "fork-alpha");
        let (fork_text, fork_b) = create_text_with(surface, &mut author_b, "fork-beta");
        assert_eq!(text_id, fork_text);
        let (low, high, low_text) = if fork_a.change_id_hex < fork_b.change_id_hex {
            (fork_a.outbound_change, fork_b.outbound_change, "fork-alpha")
        } else {
            (fork_b.outbound_change, fork_a.outbound_change, "fork-beta")
        };
        let mut outcomes = Vec::new();
        for order in [[&low, &high], [&high, &low]] {
            let mut replica = surface.new_runtime(observer_actor);
            for change in order {
                surface.apply_change(&mut replica, change).unwrap();
            }
            let visible = surface.visible_text(&mut replica, text_id);
            assert_eq!(visible, low_text);
            outcomes.push((visible, surface.state_hash_hex(&mut replica)));
            surface.dispose(replica);
        }
        assert_eq!(outcomes[0], outcomes[1]);
        let (visible, hash) = outcomes.remove(0);
        digests.push(digest(
            "actor-fork-deterministic-winner",
            "replication-v1",
            visible,
            hash,
        ));
        surface.dispose(author_a);
        surface.dispose(author_b);
    }
    {
        // three-concurrent-change-permutations and merge-barrier-collapses-frontier: a base
        // document creates the shared text, and each author restores its snapshot.
        let mut base = surface.new_runtime(base_actor);
        let (text_id, _) = create_text_with(surface, &mut base, "");
        let base_snapshot = surface.snapshot_blob(&mut base);
        surface.dispose(base);
        let actors = [
            actor("00000000000000000000000000000001"),
            actor("00000000000000000000000000000002"),
            actor("00000000000000000000000000000003"),
        ];
        let mut changes = Vec::new();
        for (actor_id, text) in actors.into_iter().zip(["a1", "b1", "c1"]) {
            let mut runtime = surface.restore_runtime(&base_snapshot, actor_id);
            let commit =
                transact_generic(surface, &mut runtime, &insert(text_id, 0, text)).unwrap();
            changes.push(commit.outbound_change);
            surface.dispose(runtime);
        }
        let mut permutation_outcome: Option<(String, String)> = None;
        for order in connector_permutations(vec![0, 1, 2]) {
            let mut replica = surface.restore_runtime(&base_snapshot, observer_actor);
            let mut projection = String::new();
            for index in order {
                let applied = surface.apply_change(&mut replica, &changes[index]).unwrap();
                projection = connector_apply_text_patches(
                    projection,
                    &Patch::decode_list_v1(&applied.patches_cbor).unwrap(),
                );
            }
            assert_eq!(projection, "a1b1c1");
            let visible = surface.visible_text(&mut replica, text_id);
            assert_eq!(visible, "a1b1c1");
            let hash = surface.state_hash_hex(&mut replica);
            match &permutation_outcome {
                Some((_, previous)) => assert_eq!(previous, &hash),
                None => permutation_outcome = Some((visible, hash)),
            }
            surface.dispose(replica);
        }
        let (visible, hash) = permutation_outcome.expect("a permutation ran");
        digests.push(digest(
            "three-concurrent-change-permutations",
            "replication-v1",
            visible,
            hash,
        ));

        let mut barrier_runtime =
            surface.restore_runtime(&base_snapshot, actor("00000000000000000000000000000004"));
        for change in &changes {
            surface.apply_change(&mut barrier_runtime, change).unwrap();
        }
        let barrier =
            transact_generic(surface, &mut barrier_runtime, &insert(text_id, 6, "!")).unwrap();
        let mut barrier_hash = String::new();
        for order in connector_permutations(vec![0, 1, 2]) {
            let mut replica = surface.restore_runtime(&base_snapshot, observer_actor);
            for index in order {
                surface.apply_change(&mut replica, &changes[index]).unwrap();
            }
            surface
                .apply_change(&mut replica, &barrier.outbound_change)
                .unwrap();
            assert_eq!(surface.visible_text(&mut replica, text_id), "a1b1c1!");
            barrier_hash = surface.state_hash_hex(&mut replica);
            assert_eq!(barrier_hash, barrier.state_hash_hex);
            surface.dispose(replica);
        }
        digests.push(digest(
            "merge-barrier-collapses-frontier",
            "replication-v1",
            "a1b1c1!".into(),
            barrier_hash,
        ));
        surface.dispose(barrier_runtime);
    }
    digests
}

fn run_binary_vectors<S: HostSurface>(surface: &mut S) -> Vec<ConnectorVectorDigest> {
    let base_actor = actor("00000000000000000000000000000001");
    let mut digests = Vec::new();

    // empty-runtime
    let empty = snapshot_golden("empty");
    let mut empty_runtime = surface.new_runtime(base_actor);
    let empty_hash = surface.state_hash_hex(&mut empty_runtime);
    assert_eq!(empty_hash, empty.kernel_state_hash);
    digests.push(digest(
        "empty-runtime",
        "binary-v1-snapshot",
        String::new(),
        empty_hash,
    ));
    surface.dispose(empty_runtime);

    // populated-authoring
    let populated = snapshot_golden("populated");
    let (mut populated_runtime, populated_text) = build_populated_generic(surface);
    let populated_hash = surface.state_hash_hex(&mut populated_runtime);
    assert_eq!(populated_hash, populated.kernel_state_hash);
    digests.push(digest(
        "populated-authoring",
        "binary-v1-snapshot",
        surface.visible_text(&mut populated_runtime, populated_text),
        populated_hash,
    ));
    surface.dispose(populated_runtime);

    // The ten command vectors on the populated base.
    let suite = command_vectors_golden();
    // The command vectors name the root text of their base document, which the golden pins.
    let command_text = TextId::from_hex(&suite.text_id).unwrap();
    for case in &suite.cases {
        // The identity of the base dataset is an input of the vector (a host reads it from the
        // document); the reference runtime of the same snapshot supplies it.
        let reference = collab_runtime::DocumentRuntime::from_snapshot(
            collab_snapshot::Snapshot::decode_canonical(&suite.base_snapshot_blob_bytes).unwrap(),
            actor(&suite.actor_id),
        )
        .unwrap();
        let command = command_for_golden_id(&case.id, &reference);
        let mut runtime =
            surface.restore_runtime(&suite.base_snapshot_blob_bytes, actor(&suite.actor_id));
        let commit = transact_vector_generic(surface, &mut runtime, &[command])
            .unwrap_or_else(|error| panic!("command vector {}: {error:?}", case.id));
        assert_eq!(
            commit.change_id_hex, case.change_id,
            "{} change id",
            case.id
        );
        assert_eq!(
            commit.outbound_change, case.outbound_change_bytes,
            "{} change bytes",
            case.id
        );
        assert_eq!(
            commit.state_hash_hex, case.post_kernel_state_hash,
            "{} state hash",
            case.id
        );
        assert_eq!(
            commit.patches_cbor, case.patches_bytes,
            "{} patches",
            case.id
        );
        digests.push(digest(
            &case.id,
            "binary-v1-command",
            surface.visible_text(&mut runtime, command_text),
            commit.state_hash_hex,
        ));
        surface.dispose(runtime);
    }

    // The transaction lifecycle vector.
    let golden = transaction_lifecycle_golden("multi-command-with-failed-step-and-abort-v1");
    let text_id = TextId::from_hex(&golden.text_id).unwrap();
    let mut runtime = surface.new_runtime(actor(&golden.actor_id));
    assert_eq!(
        surface.state_hash_hex(&mut runtime),
        golden.initial_kernel_state_hash
    );
    let transaction = surface.begin(&mut runtime, true).unwrap();
    // Step 0 creates the root text (ADR-0022 decision 2.3) and reports its identity, which the
    // vector pins; the steps below name it.
    let created = surface
        .execute(
            &mut runtime,
            transaction,
            &step_bytes(&Command::CreateRootText),
        )
        .unwrap();
    assert_eq!(created.created, vec![CreatedIdentity::RootText(text_id)]);
    assert!(Patch::decode_list_v1(&created.patches_cbor)
        .unwrap()
        .is_empty());
    let step1 = execute_generic(
        surface,
        &mut runtime,
        transaction,
        &VectorCommand::TextBlock {
            kind: TextBlockKind::Heading { level: 1 },
            block_index: 0,
        },
    )
    .unwrap();
    assert_eq!(step1.patches_cbor, golden.step_1_patches_bytes);
    let step2 = execute_generic(
        surface,
        &mut runtime,
        transaction,
        &VectorCommand::Host(Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "Hi\u{1f30d}!".into(),
        }),
    )
    .unwrap();
    assert_eq!(step2.patches_cbor, golden.step_2_patches_bytes);
    let step3 = execute_generic(
        surface,
        &mut runtime,
        transaction,
        &VectorCommand::Host(Command::DeleteText {
            text_id,
            start_scalar: 2,
            end_scalar: 99,
        }),
    );
    assert_eq!(step3.unwrap_err(), SurfaceError::named("InvalidRange"));
    let step4 = execute_generic(
        surface,
        &mut runtime,
        transaction,
        &VectorCommand::Host(Command::SetMark {
            text_id,
            start_scalar: 0,
            end_scalar: 3,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        }),
    )
    .unwrap();
    assert_eq!(step4.patches_cbor, golden.step_4_patches_bytes);
    assert_eq!(
        surface.state_hash_hex(&mut runtime),
        golden.initial_kernel_state_hash
    );
    let committed = surface.commit(&mut runtime, transaction).unwrap();
    assert_eq!(committed.change_id_hex, golden.committed_change_id);
    assert_eq!(
        committed.outbound_change,
        golden.committed_outbound_change_bytes
    );
    assert_eq!(committed.patches_cbor, golden.committed_patches_bytes);
    assert_eq!(
        committed.state_hash_hex,
        golden.post_commit_kernel_state_hash
    );
    assert_eq!(
        surface.visible_text(&mut runtime, text_id),
        golden.post_commit_visible_text
    );
    let failed = transact_generic(
        surface,
        &mut runtime,
        &[
            Command::InsertText {
                text_id,
                scalar_index: 4,
                text: " NO".into(),
            },
            Command::DeleteText {
                text_id,
                start_scalar: 0,
                end_scalar: 99,
            },
        ],
    );
    assert_eq!(failed.unwrap_err(), SurfaceError::named("InvalidRange"));
    assert_eq!(
        surface.state_hash_hex(&mut runtime),
        golden.post_commit_kernel_state_hash
    );
    let followup = transact_generic(surface, &mut runtime, &insert(text_id, 4, "?")).unwrap();
    assert_eq!(followup.change_id_hex, golden.followup_change_id);
    assert_eq!(
        followup.outbound_change,
        golden.followup_outbound_change_bytes
    );
    assert_eq!(followup.patches_cbor, golden.followup_patches_bytes);
    assert_eq!(
        followup.state_hash_hex,
        golden.post_followup_kernel_state_hash
    );
    let visible = surface.visible_text(&mut runtime, text_id);
    assert_eq!(visible, golden.post_followup_visible_text);
    digests.push(digest(
        &golden.id,
        "binary-v1-transaction",
        visible,
        followup.state_hash_hex,
    ));
    surface.dispose(runtime);

    // The anchor vector.
    let anchor_golden = anchor_vector_golden("text-anchor-v1-concurrent-edits");
    let anchor_text = TextId::from_hex(&anchor_golden.text_id).unwrap();
    let mut runtime = surface.new_runtime(actor(&anchor_golden.actor_1_id));
    // The base change creates the root text and fills it (ADR-0022 decision 2.3, rule I4): the
    // vector pins the identity that the creation derives.
    let mut base_commands = vec![Command::CreateRootText];
    base_commands.extend(insert(anchor_text, 0, "ab\u{1f44b}cd"));
    let base = transact_generic(surface, &mut runtime, &base_commands).unwrap();
    assert_eq!(base.created, vec![CreatedIdentity::RootText(anchor_text)]);
    assert_eq!(base.change_id_hex, anchor_golden.base_change_id);
    assert_eq!(base.outbound_change, anchor_golden.base_change_bytes);
    assert_eq!(base.state_hash_hex, anchor_golden.base_kernel_state_hash);
    let anchors = [
        surface.anchor_at(
            &mut runtime,
            anchor_text,
            0,
            AnchorAssociation::AfterConcurrent,
        ),
        surface.anchor_at(
            &mut runtime,
            anchor_text,
            3,
            AnchorAssociation::BeforeConcurrent,
        ),
        surface.anchor_at(
            &mut runtime,
            anchor_text,
            3,
            AnchorAssociation::AfterConcurrent,
        ),
        surface.anchor_at(
            &mut runtime,
            anchor_text,
            5,
            AnchorAssociation::BeforeConcurrent,
        ),
    ];
    assert_eq!(anchors[0], anchor_golden.start_anchor_bytes);
    assert_eq!(anchors[1], anchor_golden.gap_before_anchor_bytes);
    assert_eq!(anchors[2], anchor_golden.gap_after_anchor_bytes);
    assert_eq!(anchors[3], anchor_golden.end_anchor_bytes);
    let resolve = |surface: &mut S, runtime: &mut S::Runtime| -> [usize; 4] {
        [
            surface.resolve_anchor(runtime, &anchors[0]),
            surface.resolve_anchor(runtime, &anchors[1]),
            surface.resolve_anchor(runtime, &anchors[2]),
            surface.resolve_anchor(runtime, &anchors[3]),
        ]
    };
    assert_eq!(
        resolve(surface, &mut runtime),
        anchor_golden.initial_resolved
    );
    let inserted = surface
        .apply_change(&mut runtime, &anchor_golden.concurrent_insert_change_bytes)
        .unwrap();
    assert_eq!(
        inserted.patches_cbor,
        anchor_golden.concurrent_insert_apply_patches_bytes
    );
    assert_eq!(
        inserted.state_hash_hex,
        anchor_golden.post_insert_kernel_state_hash
    );
    assert_eq!(
        surface.visible_text(&mut runtime, anchor_text),
        anchor_golden.post_insert_visible_text
    );
    assert_eq!(
        resolve(surface, &mut runtime),
        anchor_golden.post_insert_resolved
    );
    let deleted = surface
        .apply_change(&mut runtime, &anchor_golden.concurrent_delete_change_bytes)
        .unwrap();
    assert_eq!(
        deleted.patches_cbor,
        anchor_golden.concurrent_delete_apply_patches_bytes
    );
    let visible = surface.visible_text(&mut runtime, anchor_text);
    assert_eq!(visible, anchor_golden.post_delete_visible_text);
    let hash = surface.state_hash_hex(&mut runtime);
    assert_eq!(hash, anchor_golden.post_delete_kernel_state_hash);
    assert_eq!(
        resolve(surface, &mut runtime),
        anchor_golden.post_delete_resolved
    );
    digests.push(digest(&anchor_golden.id, "binary-v1-anchor", visible, hash));
    surface.dispose(runtime);

    // The undo vector.
    let undo = undo_vector_golden("selective-insertion-undo-and-rejections-v1");
    let undo_text = TextId::from_hex(&undo.text_id).unwrap();
    let mut runtime = surface.new_runtime(actor(&undo.actor_id));
    let mut setup_commands = vec![Command::CreateRootText];
    setup_commands.extend(insert(undo_text, 0, "Hello "));
    let u1 = transact_generic(surface, &mut runtime, &setup_commands).unwrap();
    assert_eq!(u1.created, vec![CreatedIdentity::RootText(undo_text)]);
    assert_eq!(u1.change_id_hex, undo.setup_insert.change_id);
    let u2 = transact_generic(surface, &mut runtime, &insert(undo_text, 6, "brave ")).unwrap();
    assert_eq!(u2.change_id_hex, undo.target_insert.change_id);
    let u3 = transact_generic(surface, &mut runtime, &insert(undo_text, 12, "world")).unwrap();
    assert_eq!(u3.change_id_hex, undo.later_insert.change_id);
    let undone = surface
        .undo_change(&mut runtime, &undo.undo_target_change_id)
        .unwrap();
    assert_eq!(undone.change_id_hex, undo.undo_change_id);
    assert_eq!(undone.outbound_change, undo.undo_outbound_change_bytes);
    assert_eq!(undone.patches_cbor, undo.undo_patches_bytes);
    assert_eq!(undone.state_hash_hex, undo.undo_post_kernel_state_hash);
    let undo_visible = surface.visible_text(&mut runtime, undo_text);
    assert_eq!(undo_visible, undo.undo_post_visible_text);
    let deletion = transact_generic(
        surface,
        &mut runtime,
        &[Command::DeleteText {
            text_id: undo_text,
            start_scalar: 5,
            end_scalar: 11,
        }],
    )
    .unwrap();
    assert_eq!(
        deletion.change_id_hex,
        undo.unsupported_delete_target.change_id
    );
    let refused = surface.undo_change(&mut runtime, &deletion.change_id_hex);
    assert_eq!(refused.unwrap_err(), SurfaceError::named("UnsupportedUndo"));
    let undo_hash = surface.state_hash_hex(&mut runtime);
    assert_eq!(
        undo_hash,
        undo.unsupported_delete_target.post_kernel_state_hash
    );
    // RM4.7 review fix, X7: the digest pins one state, the state after the later delete, so the visible
    // text is sampled there too (the text after the undo was asserted against the vector above).
    let undo_visible_after_delete = surface.visible_text(&mut runtime, undo_text);
    digests.push(digest(
        &undo.id,
        "binary-v1-undo",
        undo_visible_after_delete,
        undo_hash,
    ));
    surface.dispose(runtime);
    digests
}

/// The Rust runtime as a host surface: every write decodes the same canonical host command bytes
/// that the C ABI and the WASM binding take, so the F1 runner proves the shared decoder and the
/// generic expansion of the vector commands against the reference run.
pub struct RustHostSurface;

impl RustHostSurface {
    fn error(error: collab_types::CollabError) -> SurfaceError {
        SurfaceError(error.code().to_owned())
    }

    fn commit(result: collab_runtime::CommitResult) -> SurfaceCommit {
        SurfaceCommit {
            change_id_hex: result.change_id.to_hex(),
            outbound_change: result.outbound_change,
            patches_cbor: Patch::encode_list_v1(&result.patches).expect("patches encode"),
            state_hash_hex: result.state_hash.to_hex(),
            created: result.created,
        }
    }
}

impl HostSurface for RustHostSurface {
    type Runtime = collab_runtime::DocumentRuntime;

    fn new_runtime(&mut self, actor: ActorId) -> Self::Runtime {
        crate::runtime_for_actor(actor)
    }

    fn restore_runtime(&mut self, snapshot: &[u8], actor: ActorId) -> Self::Runtime {
        collab_runtime::DocumentRuntime::from_snapshot(
            collab_snapshot::Snapshot::decode_canonical(snapshot).expect("snapshot decodes"),
            actor,
        )
        .expect("snapshot restores")
    }

    fn dispose(&mut self, _runtime: Self::Runtime) {}

    fn transact(
        &mut self,
        runtime: &mut Self::Runtime,
        undoable: bool,
        host_command: &[u8],
    ) -> Result<SurfaceCommit, SurfaceError> {
        let commands =
            match collab_history::decode_host_command(host_command).map_err(Self::error)? {
                collab_history::HostCommand::Step(command) => vec![command],
                collab_history::HostCommand::Transaction(commands) => commands,
            };
        let metadata = collab_types::TransactionMetadata {
            undoable,
            ..collab_types::TransactionMetadata::default()
        };
        runtime
            .transact(metadata, &commands)
            .map(Self::commit)
            .map_err(Self::error)
    }

    fn begin(&mut self, runtime: &mut Self::Runtime, undoable: bool) -> Result<u64, SurfaceError> {
        let metadata = collab_types::TransactionMetadata {
            undoable,
            ..collab_types::TransactionMetadata::default()
        };
        runtime
            .begin_transaction(metadata)
            .map(|handle| handle.value())
            .map_err(Self::error)
    }

    fn execute(
        &mut self,
        runtime: &mut Self::Runtime,
        transaction: u64,
        host_command: &[u8],
    ) -> Result<SurfaceStep, SurfaceError> {
        let command = collab_history::decode_host_step(host_command).map_err(Self::error)?;
        let result = runtime
            .execute(collab_types::TransactionHandle(transaction), command)
            .map_err(Self::error)?;
        Ok(SurfaceStep {
            patches_cbor: Patch::encode_list_v1(&result.patches).expect("patches encode"),
            created: result.created,
        })
    }

    fn commit(
        &mut self,
        runtime: &mut Self::Runtime,
        transaction: u64,
    ) -> Result<SurfaceCommit, SurfaceError> {
        runtime
            .commit(collab_types::TransactionHandle(transaction))
            .map(Self::commit)
            .map_err(Self::error)
    }

    fn abort(&mut self, runtime: &mut Self::Runtime, transaction: u64) {
        let _ = runtime.abort(collab_types::TransactionHandle(transaction));
    }

    fn apply_change(
        &mut self,
        runtime: &mut Self::Runtime,
        change: &[u8],
    ) -> Result<SurfaceApply, SurfaceError> {
        let applied = runtime.apply_change(change).map_err(Self::error)?;
        Ok(SurfaceApply {
            accepted_changes: applied.accepted_changes,
            pending_changes: applied.pending_changes,
            patches_cbor: Patch::encode_list_v1(&applied.patches).expect("patches encode"),
            state_hash_hex: applied.state_hash.to_hex(),
        })
    }

    fn undo_change(
        &mut self,
        runtime: &mut Self::Runtime,
        change_id_hex: &str,
    ) -> Result<SurfaceCommit, SurfaceError> {
        let change_id = collab_types::ChangeId::from_hex(change_id_hex).map_err(Self::error)?;
        runtime
            .undo_change(change_id, collab_types::TransactionMetadata::default())
            .map(Self::commit)
            .map_err(Self::error)
    }

    fn visible_text(&mut self, runtime: &mut Self::Runtime, text_id: TextId) -> String {
        runtime.visible_text(text_id)
    }

    fn state_hash_hex(&mut self, runtime: &mut Self::Runtime) -> String {
        runtime.state_hash().expect("state hash").to_hex()
    }

    fn snapshot_blob(&mut self, runtime: &mut Self::Runtime) -> Vec<u8> {
        runtime
            .current_snapshot()
            .snapshot_blob_bytes()
            .expect("snapshot bytes")
    }

    fn registry_keys(&mut self, runtime: &mut Self::Runtime) -> Vec<u8> {
        runtime
            .component_registry()
            .keys_cbor()
            .expect("registry keys encode")
    }

    fn anchor_at(
        &mut self,
        runtime: &mut Self::Runtime,
        text_id: TextId,
        scalar_index: usize,
        association: AnchorAssociation,
    ) -> Vec<u8> {
        let anchor = runtime
            .anchor_at(text_id, scalar_index, association)
            .expect("anchor");
        collab_history::encode_text_anchor_v1(&anchor).expect("anchor encodes")
    }

    fn resolve_anchor(&mut self, runtime: &mut Self::Runtime, anchor: &[u8]) -> usize {
        let decoded = collab_history::decode_text_anchor(
            u64::from(collab_history::TEXT_ANCHOR_FORMAT_VERSION),
            anchor,
        )
        .expect("anchor decodes");
        runtime.resolve_anchor(&decoded).expect("anchor resolves")
    }

    fn text_block_order(&mut self, runtime: &mut Self::Runtime) -> Vec<ComponentId> {
        runtime.text_block_order().expect("block order")
    }
}

/// The host-command goldens, read at run time: the regeneration command is their only writer.
pub fn host_command_goldens_text() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tests/conformance/vectors/host-command-goldens.json"
    ))
    .expect("tests/conformance/vectors/host-command-goldens.json must exist")
}

/// A surface that answers read queries (roadmap step 2): canonical CBOR in, canonical CBOR out.
pub trait ReadSurface: HostSurface {
    fn read(&mut self, runtime: &mut Self::Runtime, query: &[u8]) -> Result<Vec<u8>, SurfaceError>;
}

impl ReadSurface for RustHostSurface {
    fn read(&mut self, runtime: &mut Self::Runtime, query: &[u8]) -> Result<Vec<u8>, SurfaceError> {
        runtime.read(query).map_err(Self::error)
    }
}

/// Replays the recorded reads of every scenario of both lists (`scenarios` and `read_scenarios`)
/// on `surface`: a runtime that replays the host command bytes and a runtime restored from the
/// recorded snapshot must both answer every recorded query with the recorded view bytes, and a
/// read must not change the state. A step that records a change of a remote actor is applied to
/// the author. Returns the number of reads compared.
pub fn replay_host_scenario_reads<S: ReadSurface>(surface: &mut S) -> usize {
    let goldens: serde_json::Value =
        serde_json::from_str(&host_command_goldens_text()).expect("the host goldens parse");
    let mut compared = 0;
    let recorded = goldens["scenarios"]
        .as_array()
        .expect("scenarios")
        .iter()
        .chain(
            goldens["read_scenarios"]
                .as_array()
                .expect("read_scenarios"),
        );
    for scenario in recorded {
        let id = scenario["id"].as_str().expect("scenario id").to_owned();
        let text = |value: &serde_json::Value, key: &str| -> String {
            value[key]
                .as_str()
                .unwrap_or_else(|| panic!("{id}: {key} is a string"))
                .to_owned()
        };
        let bytes = |value: &serde_json::Value, key: &str| -> Vec<u8> {
            crate::hex_to_bytes(&text(value, key))
        };
        let final_hash = text(scenario, "kernel_state_hash");
        let mut author = surface.new_runtime(crate::actor(&text(scenario, "actor_id_hex")));
        for step in scenario["steps"].as_array().expect("steps") {
            let step_id = text(step, "id");
            if step.get("remote_change_cbor_hex").is_some() {
                // A change of the remote actor of the scenario: the author applies it.
                let applied = surface
                    .apply_change(&mut author, &bytes(step, "remote_change_cbor_hex"))
                    .unwrap_or_else(|error| panic!("{id}/{step_id}: {error:?}"));
                assert_eq!(
                    applied.pending_changes, 0,
                    "{id}/{step_id}: the remote change applies"
                );
                assert_eq!(
                    applied.state_hash_hex,
                    text(step, "kernel_state_hash"),
                    "{id}/{step_id}: state hash"
                );
                continue;
            }
            let commit = surface
                .transact(&mut author, true, &bytes(step, "host_command_cbor_hex"))
                .unwrap_or_else(|error| panic!("{id}/{step_id}: {error:?}"));
            assert_eq!(
                commit.outbound_change,
                bytes(step, "outbound_change_cbor_hex"),
                "{id}/{step_id}: outbound change"
            );
            assert_eq!(
                commit.state_hash_hex,
                text(step, "kernel_state_hash"),
                "{id}/{step_id}: state hash"
            );
        }
        let mut restored = surface.restore_runtime(
            &bytes(scenario, "snapshot_blob_hex"),
            crate::actor(&text(scenario, "replica_actor_id_hex")),
        );
        let reads = scenario["reads"].as_array().expect("reads");
        assert!(!reads.is_empty(), "{id}: the scenario records reads");
        for read in reads {
            let read_id = text(read, "id");
            let query = bytes(read, "query_cbor_hex");
            let view = bytes(read, "view_cbor_hex");
            assert_eq!(
                surface
                    .read(&mut author, &query)
                    .unwrap_or_else(|error| panic!("{id}/{read_id}: {error:?}")),
                view,
                "{id}/{read_id}: author view"
            );
            assert_eq!(
                surface
                    .read(&mut restored, &query)
                    .unwrap_or_else(|error| panic!("{id}/{read_id}: {error:?}")),
                view,
                "{id}/{read_id}: restored view"
            );
            compared += 1;
        }
        assert_eq!(
            surface.state_hash_hex(&mut author),
            final_hash,
            "{id}: reads change nothing"
        );
        assert_eq!(
            surface.state_hash_hex(&mut restored),
            final_hash,
            "{id}: reads change nothing"
        );
        // A malformed query and a query for an unknown identity are refused.
        // The structural class: `Structural` in the error codes of the Rust runtime and of the WASM
        // binding, `StructuralError` in the status names of the C ABI (ADR-0019).
        let refused = surface
            .read(&mut author, &[0x81, 0x07])
            .expect_err("an unknown query tag is refused");
        assert!(
            matches!(refused.0.as_str(), "Structural" | "StructuralError"),
            "{id}: unknown query tag: {refused:?}"
        );
        let mut unknown = vec![0x82, 0x01, 0x50];
        unknown.extend([0xee; 16]);
        assert_eq!(
            surface.read(&mut author, &unknown),
            Err(SurfaceError::named("InvalidRange")),
            "{id}: unknown component"
        );
        surface.dispose(author);
        surface.dispose(restored);
    }
    compared
}

/// Replays every host scenario of host-command-goldens.json on `surface` from the recorded host
/// command bytes alone, and compares by value what the surface reports with what the reference
/// recorded: the outbound change, the created identities, and the state hash of every commit, the
/// final snapshot, and the texts. Then a replica that receives the changes in order, a replica that
/// receives them in reverse order, and a runtime restored from the recorded snapshot must hold the
/// same state. Returns the number of scenarios replayed.
pub fn replay_host_scenarios<S: HostSurface>(surface: &mut S) -> usize {
    let goldens: serde_json::Value =
        serde_json::from_str(&host_command_goldens_text()).expect("the host goldens parse");
    let scenarios = goldens["scenarios"]
        .as_array()
        .expect("host-command-goldens.json holds a scenarios list");
    for scenario in scenarios {
        let id = scenario["id"].as_str().expect("scenario id").to_owned();
        let text = |value: &serde_json::Value, key: &str| -> String {
            value[key]
                .as_str()
                .unwrap_or_else(|| panic!("{id}: {key} is a string"))
                .to_owned()
        };
        let bytes = |value: &serde_json::Value, key: &str| -> Vec<u8> {
            crate::hex_to_bytes(&text(value, key))
        };
        let actor = crate::actor(&text(scenario, "actor_id_hex"));
        let replica_actor = crate::actor(&text(scenario, "replica_actor_id_hex"));
        let final_hash = text(scenario, "kernel_state_hash");
        let snapshot = bytes(scenario, "snapshot_blob_hex");
        let registry_keys = bytes(scenario, "registry_keys_cbor_hex");
        let texts: Vec<(TextId, String)> = scenario["texts"]
            .as_array()
            .expect("texts")
            .iter()
            .map(|entry| {
                (
                    TextId::from_hex(&text(entry, "text_id_hex")).expect("text id"),
                    text(entry, "visible_text"),
                )
            })
            .collect();

        // The author replays the host command bytes: every commit reports the recorded change,
        // identities, and state.
        let mut author = surface.new_runtime(actor);
        let mut changes: Vec<Vec<u8>> = Vec::new();
        for step in scenario["steps"].as_array().expect("steps") {
            let step_id = text(step, "id");
            let commit = surface
                .transact(&mut author, true, &bytes(step, "host_command_cbor_hex"))
                .unwrap_or_else(|error| panic!("{id}/{step_id}: {error:?}"));
            assert_eq!(
                collab_history::encode_created_identities(&commit.created)
                    .expect("created identities encode"),
                bytes(step, "created_identities_cbor_hex"),
                "{id}/{step_id}: created identities"
            );
            assert_eq!(
                commit.outbound_change,
                bytes(step, "outbound_change_cbor_hex"),
                "{id}/{step_id}: outbound change"
            );
            assert_eq!(
                commit.state_hash_hex,
                text(step, "kernel_state_hash"),
                "{id}/{step_id}: state hash"
            );
            changes.push(commit.outbound_change);
        }
        assert_eq!(
            surface.state_hash_hex(&mut author),
            final_hash,
            "{id}: author state"
        );
        assert_eq!(
            surface.registry_keys(&mut author),
            registry_keys,
            "{id}: author registry keys"
        );
        assert_eq!(
            surface.snapshot_blob(&mut author),
            snapshot,
            "{id}: author snapshot"
        );
        for (text_id, expected) in &texts {
            assert_eq!(
                &surface.visible_text(&mut author, *text_id),
                expected,
                "{id}: author text"
            );
        }

        // A replica that receives the changes in order converges to the same state.
        let mut ordered = surface.new_runtime(replica_actor);
        for change in &changes {
            surface
                .apply_change(&mut ordered, change)
                .unwrap_or_else(|error| panic!("{id}: ordered apply: {error:?}"));
        }
        assert_eq!(
            surface.state_hash_hex(&mut ordered),
            final_hash,
            "{id}: ordered replica"
        );
        assert_eq!(
            surface.registry_keys(&mut ordered),
            registry_keys,
            "{id}: ordered registry keys"
        );
        for (text_id, expected) in &texts {
            assert_eq!(
                &surface.visible_text(&mut ordered, *text_id),
                expected,
                "{id}: ordered text"
            );
        }

        // A replica that receives them in reverse order holds each change until its causes
        // arrive, and converges too.
        let mut reversed = surface.new_runtime(replica_actor);
        let mut pending = usize::MAX;
        for change in changes.iter().rev() {
            pending = surface
                .apply_change(&mut reversed, change)
                .unwrap_or_else(|error| panic!("{id}: reversed apply: {error:?}"))
                .pending_changes;
        }
        assert_eq!(pending, 0, "{id}: nothing stays pending");
        assert_eq!(
            surface.state_hash_hex(&mut reversed),
            final_hash,
            "{id}: reversed replica"
        );
        assert_eq!(
            surface.registry_keys(&mut reversed),
            registry_keys,
            "{id}: reversed registry keys"
        );
        for (text_id, expected) in &texts {
            assert_eq!(
                &surface.visible_text(&mut reversed, *text_id),
                expected,
                "{id}: reversed text"
            );
        }

        // A runtime restored from the recorded snapshot holds the same state.
        let mut restored = surface.restore_runtime(&snapshot, replica_actor);
        assert_eq!(
            surface.state_hash_hex(&mut restored),
            final_hash,
            "{id}: restored state"
        );
        assert_eq!(
            surface.registry_keys(&mut restored),
            registry_keys,
            "{id}: restored registry keys"
        );
        for (text_id, expected) in &texts {
            assert_eq!(
                &surface.visible_text(&mut restored, *text_id),
                expected,
                "{id}: restored text"
            );
        }

        surface.dispose(author);
        surface.dispose(ordered);
        surface.dispose(reversed);
        surface.dispose(restored);
    }
    scenarios.len()
}
