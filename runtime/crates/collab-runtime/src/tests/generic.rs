//! Runtime tests: generic components created by operation 129 and written by operation 130
//! (RM4.5 R1; ADR-0022 decisions 2 to 4; rules I1 to I4, C1 to C7, O1, O4, P1 to P7, R1 to R6).

use super::*;
use crate::document::DocumentRuntime;
use collab_codec::{decode_canonical, encode, CborValue};
use collab_history::{
    component_id_for_create, owned_text_id_for_create, ChangeBody, ChangeBodyInit,
};
use collab_snapshot::kernel::ComponentDefinition;
use collab_types::{
    ActorId, CanonicalValue, ComponentCreate, ComponentReference, ComponentSetField,
    CreatedIdentity, Operation, PinnedDefinitionKey, PlacementAction, PlacementTarget,
    ReferenceResolutionState, ScopeId,
};
use std::collections::BTreeMap;

const CARD: &str = "com.example.card";

fn t(value: &str) -> CanonicalValue {
    CanonicalValue::Text(value.into())
}

fn i(value: i128) -> CanonicalValue {
    CanonicalValue::Int(value)
}

fn b(value: bool) -> CanonicalValue {
    CanonicalValue::Bool(value)
}

fn map(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
    CanonicalValue::Map(entries.into_iter().map(|(k, v)| (t(k), v)).collect())
}

fn array(items: Vec<CanonicalValue>) -> CanonicalValue {
    CanonicalValue::Array(items)
}

/// A `core.generic.v1` definition with a text state field, a text-keyed integer map, a rich owned
/// text, a plain owned text, an optional reference to the same definition, and a local field.
fn card_manifest() -> CanonicalValue {
    let reference_target = map(vec![("type_id", t(CARD)), ("schema_version", i(1))]);
    map(vec![
        ("manifest_format", i(1)),
        ("type_id", t(CARD)),
        ("schema_version", i(1)),
        ("state_profile", t("core.generic.v1")),
        (
            "fields",
            map(vec![
                (
                    "title",
                    map(vec![
                        ("kind", t("profile_state")),
                        ("state_class", t("replicated")),
                        ("required", b(true)),
                        ("immutable", b(false)),
                        (
                            "value_schema",
                            map(vec![("type", t("text")), ("max_bytes", i(64))]),
                        ),
                    ]),
                ),
                (
                    "rank",
                    map(vec![
                        ("kind", t("profile_state")),
                        ("state_class", t("replicated")),
                        ("required", b(false)),
                        ("immutable", b(false)),
                        (
                            "value_schema",
                            map(vec![("type", t("int")), ("min", i(0)), ("max", i(9))]),
                        ),
                    ]),
                ),
                (
                    "tags",
                    map(vec![
                        ("kind", t("profile_map")),
                        ("state_class", t("replicated")),
                        ("required", b(false)),
                        (
                            "key_schema",
                            map(vec![("type", t("text")), ("max_bytes", i(16))]),
                        ),
                        (
                            "value_schema",
                            map(vec![("type", t("int")), ("min", i(0)), ("max", i(9))]),
                        ),
                    ]),
                ),
                (
                    "body",
                    map(vec![
                        ("kind", t("owned_resource")),
                        ("state_class", t("replicated")),
                        ("required", b(true)),
                        ("primitive", t("RText")),
                        ("text_policy", t("rich")),
                    ]),
                ),
                (
                    "notes",
                    map(vec![
                        ("kind", t("owned_resource")),
                        ("state_class", t("replicated")),
                        ("required", b(false)),
                        ("primitive", t("RText")),
                        ("text_policy", t("plain")),
                    ]),
                ),
                (
                    "link",
                    map(vec![
                        ("kind", t("reference")),
                        ("state_class", t("replicated")),
                        ("required", b(false)),
                        ("target_definitions", array(vec![reference_target])),
                        ("integrity", t("strong_local")),
                        ("scope_policy", t("same_scope")),
                        ("immutable", b(true)),
                    ]),
                ),
                (
                    "cache",
                    map(vec![
                        ("kind", t("local")),
                        ("state_class", t("derived")),
                        ("required", b(false)),
                    ]),
                ),
            ]),
        ),
        ("slots", map(Vec::new())),
        (
            "commands",
            array(vec![map(vec![
                ("name", t("set_title")),
                ("runtime_command", t("SetField")),
                ("atomic", b(true)),
            ])]),
        ),
        ("anchors", array(vec![t("text_point"), t("text_range")])),
        ("capabilities", array(Vec::new())),
        ("migration_policy", t("explicit_only")),
    ])
}

fn card_hash() -> [u8; 32] {
    ComponentDefinition::from_manifest(card_manifest())
        .unwrap()
        .hash()
}

fn card_key() -> PinnedDefinitionKey {
    PinnedDefinitionKey {
        type_id: CARD.into(),
        schema_version: 1,
        definition_hash: card_hash(),
    }
}

pub(super) fn runtime(actor_byte: u8) -> DocumentRuntime {
    DocumentRuntime::new(
        DocumentId::from_bytes([0x61; 16]),
        ScopeId::from_bytes([0x62; 16]),
        ActorId::from_bytes([actor_byte; 16]),
    )
}

/// A replica that already holds the card definition (operation 131 of its own change).
pub(super) fn runtime_with_card(actor_byte: u8) -> DocumentRuntime {
    let mut runtime = runtime(actor_byte);
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![card_manifest()],
            }],
        )
        .unwrap();
    runtime
}

pub(super) fn create_card(title: &str) -> Command {
    Command::CreateComponent {
        definition: card_key(),
        initial_fields: BTreeMap::from([("title".to_owned(), t(title))]),
        references: BTreeMap::new(),
    }
}

pub(super) fn created_component(result: &CommitResult) -> ComponentId {
    match result.created[0] {
        CreatedIdentity::Component(component_id) => component_id,
        ref other => panic!("the first created identity is the component, got {other:?}"),
    }
}

fn set_field(
    component_id: ComponentId,
    field: &str,
    key: Option<&str>,
    value: MarkValue,
) -> Command {
    Command::SetField {
        component_id,
        field: field.into(),
        key: key.map(str::to_owned),
        value,
    }
}

pub(super) fn foreign_change(
    runtime: &DocumentRuntime,
    actor_byte: u8,
    sequence: u64,
    dependencies: Vec<ChangeId>,
    operations: Vec<Operation>,
) -> Vec<u8> {
    ChangeBody::new(ChangeBodyInit {
        document_id: runtime.document_id(),
        scope_id: runtime.scope_id(),
        actor_id: ActorId::from_bytes([actor_byte; 16]),
        actor_sequence: sequence,
        dependencies,
        transaction_id: TransactionId::from_bytes([actor_byte; 16]),
        metadata: ChangeMetadata::default(),
        operations,
    })
    .unwrap()
    .canonical_bytes()
    .unwrap()
}

fn create_op(actor_byte: u8, sequence: u64, index: u32, title: &str) -> (ComponentId, Operation) {
    let operation =
        OperationId::new(ActorId::from_bytes([actor_byte; 16]), sequence, index).unwrap();
    (
        component_id_for_create(operation).unwrap(),
        Operation::ComponentCreate(ComponentCreate {
            definition: card_key(),
            initial_fields: BTreeMap::from([("title".to_owned(), t(title))]),
            references: BTreeMap::new(),
        }),
    )
}

fn set_op(
    component_id: ComponentId,
    field: &str,
    key: Option<&str>,
    value: MarkValue,
) -> Operation {
    Operation::ComponentSetField(ComponentSetField {
        component_id,
        field: field.into(),
        key: key.map(str::to_owned),
        value,
    })
}

#[test]
fn create_component_is_detached_with_owned_text() {
    // Rules C6 and C7, and rule I3: the component starts Detached, and each owned field gets one
    // fresh RText under its derived OwnedTextId.
    let mut runtime = runtime_with_card(0x11);
    let result = runtime
        .transact(TransactionMetadata::default(), &[create_card("Hello")])
        .unwrap();
    let component_id = created_component(&result);
    assert_eq!(
        runtime.component_state().unwrap().lifecycle(component_id),
        Some(&ComponentLifecycleState::Detached)
    );
    let created_by = runtime
        .generic_component(component_id)
        .unwrap()
        .created_by();
    assert_eq!(
        result.created,
        vec![
            CreatedIdentity::Component(component_id),
            CreatedIdentity::Text(owned_text_id_for_create(created_by, "body").unwrap()),
            CreatedIdentity::Text(owned_text_id_for_create(created_by, "notes").unwrap()),
        ],
        "the created identities follow the creation order: component, then owned texts by field"
    );
    assert!(runtime
        .text(owned_text_id_for_create(created_by, "body").unwrap())
        .is_some());
    assert_eq!(
        runtime
            .generic_component(component_id)
            .unwrap()
            .visible_value("title"),
        Some(&t("Hello"))
    );
}

#[test]
fn set_field_waits_for_its_create_change() {
    // Rule O1 through the causal pending path: a 130 whose change depends on the change that holds
    // its 129 is pending until that change arrives, and both are then accepted.
    let mut author = runtime_with_card(0x21);
    let definitions_change = author.graph().accepted().keys().copied().next().unwrap();
    let create = author
        .transact(TransactionMetadata::default(), &[create_card("Hello")])
        .unwrap();
    let component_id = created_component(&create);
    let create_bytes = create.outbound_change.clone();
    let create_change = create.change_id;
    let write_bytes = foreign_change(
        &author,
        0x22,
        1,
        vec![create_change],
        vec![set_op(
            component_id,
            "title",
            None,
            MarkValue::Set(t("Edited")),
        )],
    );

    let mut receiver = runtime(0x23);
    let definitions_bytes = author
        .graph()
        .record(&definitions_change)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    receiver
        .apply_change_deferred_hash(&definitions_bytes)
        .unwrap();
    let pending = receiver.apply_change_deferred_hash(&write_bytes).unwrap();
    assert_eq!((pending.accepted_changes, pending.pending_changes), (0, 1));
    assert!(receiver.generic_component(component_id).is_none());

    let arrived = receiver.apply_change_deferred_hash(&create_bytes).unwrap();
    assert_eq!(
        arrived.accepted_changes, 2,
        "the 129 and the waiting 130 are accepted together"
    );
    assert_eq!(
        receiver
            .generic_component(component_id)
            .unwrap()
            .visible_value("title"),
        Some(&t("Edited"))
    );
}

#[test]
fn same_change_component_naming_requires_lower_index() {
    // Rule O1 and rule I4: a 130 or a 128 that names a component created at an equal or higher
    // operation index of the same change rejects the whole change.
    let author = runtime_with_card(0x31);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = author
        .graph()
        .record(&definitions)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let (component_id, create) = create_op(0x32, 1, 1, "Late");
    let before = author.graph().accepted().len();
    let mut receiver = runtime(0x33);
    receiver
        .apply_change_deferred_hash(&definitions_bytes)
        .unwrap();
    let write_first = foreign_change(
        &author,
        0x32,
        1,
        vec![definitions],
        vec![
            set_op(component_id, "title", None, MarkValue::Set(t("Too early"))),
            create.clone(),
        ],
    );
    assert!(
        receiver.apply_change_deferred_hash(&write_first).is_err(),
        "a 130 before its 129 in the same change is invalid"
    );
    let (placed_id, placed_create) = create_op(0x34, 1, 1, "Late");
    let place_first = foreign_change(
        &author,
        0x34,
        1,
        vec![definitions],
        vec![
            Operation::ComponentPlacement(collab_types::ComponentPlacementOp {
                component_id: placed_id,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: collab_types::BlockRef::Start,
                    after: collab_types::BlockRef::End,
                },
            }),
            placed_create,
        ],
    );
    assert!(receiver.apply_change_deferred_hash(&place_first).is_err());
    assert_eq!(
        author.graph().accepted().len(),
        before,
        "the author graph is untouched"
    );
}

#[test]
fn derived_identity_mismatch_rejects_change() {
    // Rule I4: a later operation names an identity that no admitted 129 derives. The causal past is
    // known, so the change is invalid rather than pending.
    let author = runtime_with_card(0x41);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = author
        .graph()
        .record(&definitions)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let mut receiver = runtime(0x42);
    receiver
        .apply_change_deferred_hash(&definitions_bytes)
        .unwrap();
    let bogus = foreign_change(
        &author,
        0x43,
        1,
        vec![definitions],
        vec![set_op(
            ComponentId::from_bytes([0x99; 16]),
            "title",
            None,
            MarkValue::Set(t("x")),
        )],
    );
    assert!(receiver.apply_change_deferred_hash(&bogus).is_err());
}

#[test]
fn existing_identity_refused() {
    // Rule C1: a derived identity that is already in use is refused. A host can no longer plant a
    // clashing identity (RM4.5 R2c: every component is generic, so the only way to hold the identity
    // of operation 129 is to have applied that operation), so the guard is checked on the store
    // (kernel test create_generic_refuses_an_identity_that_exists) and the reachable case here is
    // the replay of the creating operation: it is a known change, creates nothing twice, and
    // leaves the state as it was.
    let mut author = runtime_with_card(0x52);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = author
        .graph()
        .record(&definitions)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Once")])
        .unwrap();
    let mut receiver = runtime(0x51);
    receiver
        .apply_change_deferred_hash(&definitions_bytes)
        .unwrap();
    receiver
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    let before = receiver.state_hash().unwrap();
    let components = receiver.component_state().unwrap().components().len();
    let again = receiver
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    assert_eq!(again.accepted_changes, 0);
    assert_eq!(receiver.state_hash().unwrap(), before);
    assert_eq!(
        receiver.component_state().unwrap().components().len(),
        components
    );
}

#[test]
fn invalid_register_value_rejects_whole_change() {
    // Rule R4 and rule C3: a value that does not validate against its schema rejects the change
    // (rule O3), so no field of it is applied.
    let mut runtime = runtime_with_card(0x61);
    let too_long = "x".repeat(65);
    let before = runtime.graph().accepted().len();
    assert!(runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: card_key(),
                initial_fields: BTreeMap::from([("title".to_owned(), t(&too_long))]),
                references: BTreeMap::new(),
            }],
        )
        .is_err());
    assert_eq!(runtime.graph().accepted().len(), before);
}

#[test]
fn set_field_refuses_owned_and_reference_fields() {
    // Rule P2: owned, reference, and local fields are never written by operation 130.
    let mut runtime = runtime_with_card(0x71);
    let component_id = created_component(
        &runtime
            .transact(TransactionMetadata::default(), &[create_card("Hi")])
            .unwrap(),
    );
    for field in ["body", "notes", "link", "cache", "missing"] {
        assert!(
            runtime
                .transact(
                    TransactionMetadata::default(),
                    &[set_field(component_id, field, None, MarkValue::Set(t("x")))],
                )
                .is_err(),
            "P2 refuses a 130 on {field}"
        );
    }
}

#[test]
fn set_field_key_must_match_field_kind() {
    // Rule P3: a profile_state field takes a null key, and a profile_map field takes a key.
    let mut runtime = runtime_with_card(0x81);
    let component_id = created_component(
        &runtime
            .transact(TransactionMetadata::default(), &[create_card("Hi")])
            .unwrap(),
    );
    assert!(runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(
                component_id,
                "title",
                Some("k"),
                MarkValue::Set(t("x"))
            )],
        )
        .is_err());
    assert!(runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(component_id, "tags", None, MarkValue::Set(i(3)))],
        )
        .is_err());
    runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(
                component_id,
                "tags",
                Some("urgent"),
                MarkValue::Set(i(3)),
            )],
        )
        .unwrap();
    assert_eq!(
        runtime
            .generic_component(component_id)
            .unwrap()
            .visible_map_value("tags", "urgent"),
        Some(&i(3))
    );
}

#[test]
fn set_field_immutable_refused_after_creation() {
    // Rule P4: an immutable profile_state field rejects every write after creation. The card
    // definition has no immutable field, so the definition below adds one.
    let mut manifest = card_manifest();
    if let CanonicalValue::Map(entries) = &mut manifest {
        for (key, value) in entries.iter_mut() {
            if key == &t("type_id") {
                *value = t("com.example.frozen");
            }
            if key == &t("fields") {
                if let CanonicalValue::Map(fields) = value {
                    for (name, field) in fields.iter_mut() {
                        if name == &t("title") {
                            if let CanonicalValue::Map(spec) = field {
                                for (k, v) in spec.iter_mut() {
                                    if k == &t("immutable") {
                                        *v = b(true);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let hash = ComponentDefinition::from_manifest(manifest.clone())
        .unwrap()
        .hash();
    let mut runtime = runtime(0x91);
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![manifest],
            }],
        )
        .unwrap();
    let component_id = created_component(
        &runtime
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: PinnedDefinitionKey {
                        type_id: "com.example.frozen".into(),
                        schema_version: 1,
                        definition_hash: hash,
                    },
                    initial_fields: BTreeMap::from([("title".to_owned(), t("Fixed"))]),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap(),
    );
    assert!(runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(
                component_id,
                "title",
                None,
                MarkValue::Set(t("Changed"))
            )],
        )
        .is_err());
}

#[test]
fn clear_rules_follow_requiredness() {
    // Rule P6: Clear on a required field is invalid; Clear on an optional field or a map key is valid.
    let mut runtime = runtime_with_card(0xa1);
    let component_id = created_component(
        &runtime
            .transact(TransactionMetadata::default(), &[create_card("Hi")])
            .unwrap(),
    );
    assert!(runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(component_id, "title", None, MarkValue::Clear)],
        )
        .is_err());
    runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(component_id, "rank", None, MarkValue::Set(i(4)))],
        )
        .unwrap();
    runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(component_id, "rank", None, MarkValue::Clear)],
        )
        .unwrap();
    assert_eq!(
        runtime
            .generic_component(component_id)
            .unwrap()
            .visible_value("rank"),
        None
    );
}

#[test]
fn create_component_admission_refusals() {
    // Rules C2, C3, C5: a wrong hash, a field that is not a profile_state field, a missing
    // required field, and a reference whose target is missing or in another scope.
    let mut runtime = runtime_with_card(0xb1);
    let wrong_hash = Command::CreateComponent {
        definition: PinnedDefinitionKey {
            definition_hash: [0; 32],
            ..card_key()
        },
        initial_fields: BTreeMap::from([("title".to_owned(), t("x"))]),
        references: BTreeMap::new(),
    };
    let not_a_field = Command::CreateComponent {
        definition: card_key(),
        initial_fields: BTreeMap::from([("title".to_owned(), t("x")), ("tags".to_owned(), i(1))]),
        references: BTreeMap::new(),
    };
    let missing_required = Command::CreateComponent {
        definition: card_key(),
        initial_fields: BTreeMap::from([("rank".to_owned(), i(1))]),
        references: BTreeMap::new(),
    };
    let dangling_reference = Command::CreateComponent {
        definition: card_key(),
        initial_fields: BTreeMap::from([("title".to_owned(), t("x"))]),
        references: BTreeMap::from([(
            "link".to_owned(),
            ComponentReference {
                target_scope: runtime.scope_id(),
                target_component: ComponentId::from_bytes([0x77; 16]),
            },
        )]),
    };
    for command in [
        wrong_hash,
        not_a_field,
        missing_required,
        dangling_reference,
    ] {
        assert!(runtime
            .transact(TransactionMetadata::default(), &[command])
            .is_err());
    }
    let target = created_component(
        &runtime
            .transact(TransactionMetadata::default(), &[create_card("Target")])
            .unwrap(),
    );
    let linked = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: card_key(),
                initial_fields: BTreeMap::from([("title".to_owned(), t("Linked"))]),
                references: BTreeMap::from([(
                    "link".to_owned(),
                    ComponentReference {
                        target_scope: runtime.scope_id(),
                        target_component: target,
                    },
                )]),
            }],
        )
        .unwrap();
    assert!(runtime
        .generic_component(created_component(&linked))
        .is_some());
}

#[test]
fn plain_text_refuses_formatting_marks() {
    // Rule O4 with text_policy plain: operation 34 on the plain owned text is refused, and the rich
    // text of the same component accepts it.
    let mut runtime = runtime_with_card(0xc1);
    let result = runtime
        .transact(TransactionMetadata::default(), &[create_card("Hi")])
        .unwrap();
    let created_by = runtime
        .generic_component(created_component(&result))
        .unwrap()
        .created_by();
    let notes = owned_text_id_for_create(created_by, "notes").unwrap();
    let body = owned_text_id_for_create(created_by, "body").unwrap();
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: notes,
                scalar_index: 0,
                text: "plain".into(),
            }],
        )
        .unwrap();
    assert!(runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id: notes,
                start_scalar: 0,
                end_scalar: 3,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: collab_types::MarkBoundaryMode::Fixed,
            }],
        )
        .is_err());
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: body,
                scalar_index: 0,
                text: "rich".into(),
            }],
        )
        .unwrap();
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id: body,
                start_scalar: 0,
                end_scalar: 4,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: collab_types::MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();
}

#[test]
fn app_dataset_profile_definition_is_appended_and_its_component_created() {
    // The explicit R1 deferral (failure list E9) was: core.dataset.v3 is admitted by operation 131,
    // and operation 129 refuses it with UnsupportedStateProfile until RM4.5 R2 supplies its
    // invariants. RM4.5 R2c supplies them (ADR-0023 rules D1 to D5), so the same sequence now
    // creates the component, and the refusal moved to the rules that
    // dataset_v3_column_and_cell_rules and derived_view_source_rules pin.
    let dataset_v3 = map(vec![
        ("manifest_format", i(1)),
        ("type_id", t("com.example.table")),
        ("schema_version", i(1)),
        ("state_profile", t("core.dataset.v3")),
        (
            "fields",
            map(vec![
                (
                    "columns",
                    map(vec![
                        ("kind", t("profile_state")),
                        ("state_class", t("replicated")),
                        ("required", b(true)),
                        ("immutable", b(true)),
                        (
                            "value_schema",
                            map(vec![
                                ("type", t("array")),
                                ("max_items", i(256)),
                                (
                                    "items",
                                    map(vec![
                                        ("type", t("record")),
                                        (
                                            "fields",
                                            map(vec![
                                                (
                                                    "field_id",
                                                    map(vec![
                                                        (
                                                            "schema",
                                                            map(vec![
                                                                ("type", t("text")),
                                                                ("max_bytes", i(64)),
                                                            ]),
                                                        ),
                                                        ("optional", b(false)),
                                                    ]),
                                                ),
                                                (
                                                    "type",
                                                    map(vec![
                                                        (
                                                            "schema",
                                                            map(vec![
                                                                ("type", t("text")),
                                                                (
                                                                    "enum",
                                                                    array(vec![
                                                                        t("text"),
                                                                        t("int"),
                                                                    ]),
                                                                ),
                                                            ]),
                                                        ),
                                                        ("optional", b(false)),
                                                    ]),
                                                ),
                                            ]),
                                        ),
                                    ]),
                                ),
                            ]),
                        ),
                    ]),
                ),
                (
                    "cells",
                    map(vec![
                        ("kind", t("profile_map")),
                        ("state_class", t("replicated")),
                        ("required", b(false)),
                        (
                            "key_schema",
                            map(vec![("type", t("text")), ("max_bytes", i(266))]),
                        ),
                        (
                            "value_schema",
                            map(vec![
                                ("type", t("one_of")),
                                (
                                    "options",
                                    array(vec![
                                        map(vec![("type", t("text")), ("max_bytes", i(65536))]),
                                        map(vec![
                                            ("type", t("int")),
                                            ("min", i(i128::from(i64::MIN))),
                                            ("max", i(i128::from(i64::MAX))),
                                        ]),
                                    ]),
                                ),
                            ]),
                        ),
                    ]),
                ),
            ]),
        ),
        ("slots", map(Vec::new())),
        ("commands", array(Vec::new())),
        ("anchors", array(Vec::new())),
        ("capabilities", array(Vec::new())),
        ("migration_policy", t("explicit_only")),
    ]);
    let hash = ComponentDefinition::from_manifest(dataset_v3.clone())
        .unwrap()
        .hash();
    let mut runtime = runtime(0xd1);
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![dataset_v3],
            }],
        )
        .unwrap();
    let created = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: PinnedDefinitionKey {
                    type_id: "com.example.table".into(),
                    schema_version: 1,
                    definition_hash: hash,
                },
                initial_fields: BTreeMap::from([("columns".to_owned(), array(Vec::new()))]),
                references: BTreeMap::new(),
            }],
        )
        .expect("an app definition of the dataset profile is created by operation 129");
    let dataset = created_component(&created);
    assert!(runtime.dataset(dataset).is_some());
}

#[test]
fn command_result_reports_created_component() {
    // Rule I1 and the commit result: the created identities are reported in creation order.
    let mut runtime = runtime_with_card(0xe1);
    let result = runtime
        .transact(TransactionMetadata::default(), &[create_card("Hi")])
        .unwrap();
    let component_id = created_component(&result);
    assert_eq!(
        component_id,
        component_id_for_create(
            runtime
                .generic_component(component_id)
                .unwrap()
                .created_by()
        )
        .unwrap()
    );
    assert_eq!(result.created.len(), 3);
}

#[test]
fn visible_generic_change_emits_component_changed() {
    // Rule P-C: a visible change of a named field emits ComponentChanged; a hidden candidate
    // change emits no patch (rule R6).
    let mut runtime = runtime_with_card(0xf1);
    let component_id = created_component(
        &runtime
            .transact(TransactionMetadata::default(), &[create_card("Hi")])
            .unwrap(),
    );
    let visible = runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(
                component_id,
                "title",
                None,
                MarkValue::Set(t("Visible")),
            )],
        )
        .unwrap();
    assert!(visible.patches.iter().any(|patch| matches!(
        patch,
        Patch::ComponentChanged { component_id: changed, .. } if *changed == component_id
    )));
}

#[test]
fn generic_registers_converge_across_delivery_orders() {
    // Rules R2 and R3 across replicas: three concurrent writes to one field, delivered in every
    // order to fresh replicas, reach one canonical state hash and one visible value.
    let mut author = runtime_with_card(0x01);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = author
        .graph()
        .record(&definitions)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Start")])
        .unwrap();
    let component_id = created_component(&created);
    let create_bytes = created.outbound_change.clone();
    let writes: Vec<Vec<u8>> = [0x02u8, 0x03, 0x04]
        .iter()
        .enumerate()
        .map(|(index, actor)| {
            foreign_change(
                &author,
                *actor,
                1,
                vec![created.change_id],
                vec![set_op(
                    component_id,
                    "title",
                    None,
                    MarkValue::Set(t(&format!("w{index}"))),
                )],
            )
        })
        .collect();
    let orders = [
        [0usize, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut hashes = Vec::new();
    let mut visible = Vec::new();
    for order in orders {
        let mut replica = runtime(0x05);
        replica
            .apply_change_deferred_hash(&definitions_bytes)
            .unwrap();
        replica.apply_change_deferred_hash(&create_bytes).unwrap();
        for index in order {
            replica.apply_change_deferred_hash(&writes[index]).unwrap();
        }
        hashes.push(replica.state_hash().unwrap());
        visible.push(
            replica
                .generic_component(component_id)
                .unwrap()
                .visible_value("title")
                .cloned(),
        );
    }
    assert!(
        hashes.windows(2).all(|pair| pair[0] == pair[1]),
        "R2: one canonical state"
    );
    assert!(
        visible.windows(2).all(|pair| pair[0] == pair[1]),
        "R3: one visible value"
    );
}

#[test]
fn generic_component_state_round_trips() {
    // ADR-0022 decision 4: the canonical durable state of a generic component (its registers)
    // restores to the same state hash and the same visible values.
    let mut runtime = runtime_with_card(0x06);
    let component_id = created_component(
        &runtime
            .transact(TransactionMetadata::default(), &[create_card("Round")])
            .unwrap(),
    );
    runtime
        .transact(
            TransactionMetadata::default(),
            &[set_field(
                component_id,
                "tags",
                Some("a"),
                MarkValue::Set(i(1)),
            )],
        )
        .unwrap();
    let hash = runtime.state_hash().unwrap();
    let snapshot = runtime.current_snapshot();
    let bytes = snapshot.snapshot_blob_bytes().unwrap();
    let decoded = collab_snapshot::Snapshot::decode_canonical(&bytes).unwrap();
    let restored =
        DocumentRuntime::from_snapshot(decoded, ActorId::from_bytes([0x07; 16])).unwrap();
    assert_eq!(restored.state_hash().unwrap(), hash);
    assert_eq!(
        restored
            .generic_component(component_id)
            .unwrap()
            .visible_map_value("tags", "a"),
        Some(&i(1))
    );
}

#[test]
fn hidden_candidate_changes_hash_without_patch() {
    // Rule R6 across replicas: a concurrent write whose OperationId is not the greatest changes
    // the antichain and the canonical state hash, and emits no ComponentChanged patch.
    let mut author = runtime_with_card(0x0a);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = author
        .graph()
        .record(&definitions)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Start")])
        .unwrap();
    let component_id = created_component(&created);
    let create_bytes = created.outbound_change.clone();
    // Actor 0x09 sorts after actor 0x02, so its write is the greatest OperationId of the field.
    let low = foreign_change(
        &author,
        0x02,
        1,
        vec![created.change_id],
        vec![set_op(
            component_id,
            "title",
            None,
            MarkValue::Set(t("low")),
        )],
    );
    let high = foreign_change(
        &author,
        0x09,
        1,
        vec![created.change_id],
        vec![set_op(
            component_id,
            "title",
            None,
            MarkValue::Set(t("high")),
        )],
    );
    let mut replica = runtime(0x0b);
    replica
        .apply_change_deferred_hash(&definitions_bytes)
        .unwrap();
    replica.apply_change_deferred_hash(&create_bytes).unwrap();
    let visible = replica.apply_change_deferred_hash(&high).unwrap();
    assert!(visible.patches.iter().any(|patch| matches!(
        patch,
        Patch::ComponentChanged { component_id: changed, .. } if *changed == component_id
    )));
    let before_hash = replica.state_hash().unwrap();
    let hidden = replica.apply_change_deferred_hash(&low).unwrap();
    assert_eq!(hidden.accepted_changes, 1);
    assert!(
        hidden
            .patches
            .iter()
            .all(|patch| !matches!(patch, Patch::ComponentChanged { .. })),
        "R6: a hidden candidate emits no ComponentChanged patch"
    );
    assert_ne!(
        replica.state_hash().unwrap(),
        before_hash,
        "R6: the antichain changed"
    );
    assert_eq!(
        replica
            .generic_component(component_id)
            .unwrap()
            .visible_value("title"),
        Some(&t("high"))
    );
}

#[test]
fn snapshot_generic_registers_are_checked_at_admission() {
    // Rule R1 at snapshot admission: a generic register whose candidates are not sorted by
    // OperationId, or whose candidate is not covered by the actor clock, is refused. The state is
    // rewritten through the canonical CBOR of the snapshot.
    use collab_codec::{decode_canonical, encode, CborValue};
    let mut runtime = runtime_with_card(0x0c);
    let component_id = created_component(
        &runtime
            .transact(TransactionMetadata::default(), &[create_card("Base")])
            .unwrap(),
    );
    let bytes = runtime
        .current_snapshot()
        .snapshot_blob_bytes()
        .unwrap()
        .to_vec();
    let CborValue::Map(wrapper) = decode_canonical(&bytes).unwrap() else {
        panic!("the snapshot blob is a map")
    };
    let mut wrapper: BTreeMap<String, CborValue> = wrapper
        .into_iter()
        .map(|(key, value)| match key {
            CborValue::Text(key) => (key, value),
            other => panic!("unexpected key {other:?}"),
        })
        .collect();
    let CborValue::Bytes(state_bytes) = wrapper.remove("canonical_state").unwrap() else {
        panic!("the canonical state is bytes")
    };
    let CborValue::Map(state) = decode_canonical(&state_bytes).unwrap() else {
        panic!("the canonical state is a map")
    };
    let rebuilt_without_change = encode(&CborValue::Map(state.clone())).unwrap();
    assert_eq!(
        rebuilt_without_change, state_bytes,
        "the canonical state re-encodes exactly"
    );
    // Find the generic envelope and its title register. The register holds one candidate, so an
    // unsorted pair is built by duplicating that candidate, which R1 refuses structurally.
    let state_text = |key: &str| CborValue::Text(key.into());
    let components = state
        .iter()
        .find(|(key, _)| key == &state_text("components"))
        .map(|(_, value)| value.clone())
        .unwrap();
    let CborValue::Array(envelopes) = components else {
        panic!("components is an array")
    };
    let envelope = envelopes
        .iter()
        .find(|envelope| matches!(envelope, CborValue::Array(items) if items[1] == CborValue::Bytes(component_id.as_bytes().to_vec())))
        .cloned()
        .expect("the generic envelope is present");
    let CborValue::Array(items) = envelope else {
        panic!("an envelope is an array")
    };
    assert_eq!(
        items[2],
        CborValue::Text(CARD.into()),
        "the envelope names the card"
    );
    let CborValue::Map(durable) = items[7].clone() else {
        panic!("the durable state is a map")
    };
    let (title_key, title_register) = durable
        .iter()
        .find(|(key, _)| key == &state_text("title"))
        .cloned()
        .expect("the title register is durable");
    let CborValue::Array(candidates) = title_register else {
        panic!("a register is an array")
    };
    // A duplicated candidate breaks R1 uniqueness and order.
    let duplicated = CborValue::Array(vec![candidates[0].clone(), candidates[0].clone()]);
    let mut tampered_durable = durable.clone();
    for (key, value) in tampered_durable.iter_mut() {
        if *key == title_key {
            *value = duplicated.clone();
        }
    }
    let mut tampered_items = items.clone();
    tampered_items[7] = CborValue::Map(tampered_durable);
    let tampered_envelopes: Vec<CborValue> = envelopes
        .iter()
        .map(|envelope| {
            if matches!(envelope, CborValue::Array(items) if items[1] == CborValue::Bytes(component_id.as_bytes().to_vec())) {
                CborValue::Array(tampered_items.clone())
            } else {
                envelope.clone()
            }
        })
        .collect();
    let mut tampered_state = state.clone();
    for (key, value) in tampered_state.iter_mut() {
        if *key == state_text("components") {
            *value = CborValue::Array(tampered_envelopes.clone());
        }
    }
    wrapper.insert(
        "canonical_state".into(),
        CborValue::Bytes(encode(&CborValue::Map(tampered_state)).unwrap()),
    );
    let tampered_blob = encode(&CborValue::Map(
        wrapper
            .into_iter()
            .map(|(key, value)| (CborValue::Text(key), value))
            .collect(),
    ))
    .unwrap();
    let refused = collab_snapshot::Snapshot::decode_canonical(&tampered_blob);
    assert!(
        refused.is_err(),
        "R1: a register with a duplicate candidate is refused at admission"
    );
}

// RM4.5 R2 (G0b): the snapshot admission of generic registers. The tests build a register with two
// concurrent candidates from two actors, then rewrite its canonical bytes.

/// Rewrites the `title` register of one generic envelope in the canonical snapshot bytes. `mutate`
/// receives the candidates in stored order and returns the replacement register.
fn snapshot_with_title_register(
    bytes: &[u8],
    component_id: ComponentId,
    mutate: impl FnOnce(Vec<CborValue>) -> Vec<CborValue>,
) -> Vec<u8> {
    let CborValue::Map(wrapper) = decode_canonical(bytes).unwrap() else {
        panic!("the snapshot blob is a map")
    };
    let mut wrapper: BTreeMap<String, CborValue> = wrapper
        .into_iter()
        .map(|(key, value)| match key {
            CborValue::Text(key) => (key, value),
            other => panic!("unexpected key {other:?}"),
        })
        .collect();
    let CborValue::Bytes(state_bytes) = wrapper.remove("canonical_state").unwrap() else {
        panic!("the canonical state is bytes")
    };
    let CborValue::Map(mut state) = decode_canonical(&state_bytes).unwrap() else {
        panic!("the canonical state is a map")
    };
    let mut mutate = Some(mutate);
    for (key, value) in state.iter_mut() {
        if *key != CborValue::Text("components".into()) {
            continue;
        }
        let CborValue::Array(envelopes) = value else {
            panic!("components is an array")
        };
        for envelope in envelopes.iter_mut() {
            let CborValue::Array(items) = envelope else {
                panic!("an envelope is an array")
            };
            if items[1] != CborValue::Bytes(component_id.as_bytes().to_vec()) {
                continue;
            }
            let CborValue::Map(durable) = &mut items[7] else {
                panic!("the durable state is a map")
            };
            for (name, register) in durable.iter_mut() {
                if *name == CborValue::Text("title".into()) {
                    let CborValue::Array(candidates) = register.clone() else {
                        panic!("a register is an array")
                    };
                    let mutate = mutate.take().expect("one title register");
                    *register = CborValue::Array(mutate(candidates));
                }
            }
        }
    }
    wrapper.insert(
        "canonical_state".into(),
        CborValue::Bytes(encode(&CborValue::Map(state)).unwrap()),
    );
    encode(&CborValue::Map(
        wrapper
            .into_iter()
            .map(|(key, value)| (CborValue::Text(key), value))
            .collect(),
    ))
    .unwrap()
}

/// A snapshot whose `title` register holds two concurrent candidates, written by actors 0x02 and
/// 0x03 after the creation of actor 0x01. Both writes depend on the creation, so neither precedes
/// the other.
fn snapshot_with_two_concurrent_candidates() -> (Vec<u8>, ComponentId) {
    let mut author = runtime_with_card(0x01);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = author
        .graph()
        .record(&definitions)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Start")])
        .unwrap();
    let component_id = created_component(&created);
    let create_bytes = created.outbound_change.clone();
    let writes: Vec<Vec<u8>> = [0x02u8, 0x03]
        .iter()
        .enumerate()
        .map(|(index, actor)| {
            foreign_change(
                &author,
                *actor,
                1,
                vec![created.change_id],
                vec![set_op(
                    component_id,
                    "title",
                    None,
                    MarkValue::Set(t(&format!("w{index}"))),
                )],
            )
        })
        .collect();
    let mut replica = runtime(0x05);
    replica
        .apply_change_deferred_hash(&definitions_bytes)
        .unwrap();
    replica.apply_change_deferred_hash(&create_bytes).unwrap();
    for write in &writes {
        replica.apply_change_deferred_hash(write).unwrap();
    }
    let bytes = replica
        .current_snapshot()
        .snapshot_blob_bytes()
        .unwrap()
        .to_vec();
    (bytes, component_id)
}

#[test]
fn snapshot_generic_register_unsorted_refused() {
    // Rule R1: the candidates of a register are sorted by OperationId bytes. Two concurrent
    // candidates in reverse order are structurally invalid, and the untouched snapshot is admitted.
    let (bytes, component_id) = snapshot_with_two_concurrent_candidates();
    assert!(
        collab_snapshot::Snapshot::decode_canonical(&bytes).is_ok(),
        "the untampered snapshot with two concurrent candidates is admitted"
    );
    let reversed = snapshot_with_title_register(&bytes, component_id, |mut candidates| {
        assert_eq!(
            candidates.len(),
            2,
            "the register holds two concurrent candidates"
        );
        candidates.reverse();
        candidates
    });
    assert!(
        collab_snapshot::Snapshot::decode_canonical(&reversed).is_err(),
        "R1: an unsorted register is refused at snapshot admission"
    );
}

#[test]
fn snapshot_generic_register_actor_clock_refused() {
    // Rule R1 and the identity rule of ADR-0013: every candidate is covered by the accepted actor
    // clock. A candidate from an actor the snapshot never accepted is refused. The replacement keeps
    // the sort order, so only the clock coverage can refuse it.
    let (bytes, component_id) = snapshot_with_two_concurrent_candidates();
    let uncovered = snapshot_with_title_register(&bytes, component_id, |mut candidates| {
        let CborValue::Array(pair) = &mut candidates[1] else {
            panic!("a candidate is a pair")
        };
        let CborValue::Array(operation) = &mut pair[0] else {
            panic!("an operation id is an array")
        };
        operation[0] = CborValue::Bytes(vec![0x04; 16]);
        candidates
    });
    assert!(
        collab_snapshot::Snapshot::decode_canonical(&uncovered).is_err(),
        "R1: a candidate outside the actor clock is refused at snapshot admission"
    );
}

// RM4.5 R2 (G0c): soft_loadable references admit any target identifier, and their resolution is
// derived (SPEC-003 section 5). A strong_local reference still requires its target in the causal
// past.

const SOFT_LINK: &str = "com.example.soft-link";
const STRONG_LINK: &str = "com.example.strong-link";
const NOTE: &str = "com.example.note";

/// A `core.generic.v1` definition whose only field is one reference to `CARD` with the given
/// integrity. The reference is optional, so a creation may leave it empty.
fn reference_manifest(type_id: &str, integrity: &str) -> CanonicalValue {
    map(vec![
        ("manifest_format", i(1)),
        ("type_id", t(type_id)),
        ("schema_version", i(1)),
        ("state_profile", t("core.generic.v1")),
        (
            "fields",
            map(vec![(
                "pointer",
                map(vec![
                    ("kind", t("reference")),
                    ("state_class", t("replicated")),
                    ("required", b(false)),
                    (
                        "target_definitions",
                        array(vec![map(vec![
                            ("type_id", t(CARD)),
                            ("schema_version", i(1)),
                        ])]),
                    ),
                    ("integrity", t(integrity)),
                    ("scope_policy", t("same_scope")),
                    ("immutable", b(true)),
                ]),
            )]),
        ),
        ("slots", map(Vec::new())),
        ("commands", array(Vec::new())),
        ("anchors", array(Vec::new())),
        ("capabilities", array(Vec::new())),
        ("migration_policy", t("explicit_only")),
    ])
}

/// A card definition under another type identifier: a valid target of the wrong type for a
/// reference to `CARD`.
fn note_manifest() -> CanonicalValue {
    let CanonicalValue::Map(mut entries) = card_manifest() else {
        panic!("the card manifest is a map")
    };
    for (key, value) in entries.iter_mut() {
        if *key == t("type_id") {
            *value = t(NOTE);
        }
    }
    CanonicalValue::Map(entries)
}

fn pinned_key_of(manifest: &CanonicalValue, type_id: &str) -> PinnedDefinitionKey {
    PinnedDefinitionKey {
        type_id: type_id.into(),
        schema_version: 1,
        definition_hash: ComponentDefinition::from_manifest(manifest.clone())
            .unwrap()
            .hash(),
    }
}

fn create_with_pointer(definition: PinnedDefinitionKey, target: ComponentReference) -> Command {
    Command::CreateComponent {
        definition,
        initial_fields: BTreeMap::new(),
        references: BTreeMap::from([("pointer".to_owned(), target)]),
    }
}

#[test]
fn soft_loadable_admits_unavailable_target_and_derives_resolution() {
    // SPEC-003 section 5: a soft_loadable reference may name an unavailable target, and its
    // resolution is derived: missing_loadable for an absent target, resolved for a target of a
    // target definition, and invalid_type for a target of another definition.
    let mut author = runtime_with_card(0x31);
    let scope = author.scope_id();
    let soft = reference_manifest(SOFT_LINK, "soft_loadable");
    author
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![soft.clone(), note_manifest()],
            }],
        )
        .unwrap();
    let card_target = created_component(
        &author
            .transact(TransactionMetadata::default(), &[create_card("Target")])
            .unwrap(),
    );
    let note_target = created_component(
        &author
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: pinned_key_of(&note_manifest(), NOTE),
                    initial_fields: BTreeMap::from([("title".to_owned(), t("Note"))]),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap(),
    );
    let soft_key = pinned_key_of(&soft, SOFT_LINK);
    let link_to = |author: &mut DocumentRuntime, target: ComponentId| {
        created_component(
            &author
                .transact(
                    TransactionMetadata::default(),
                    &[create_with_pointer(
                        soft_key.clone(),
                        ComponentReference {
                            target_scope: scope,
                            target_component: target,
                        },
                    )],
                )
                .expect("a soft_loadable reference admits any target identifier"),
        )
    };
    let dangling = link_to(&mut author, ComponentId::from_bytes([0x7e; 16]));
    assert_eq!(
        author.generic_reference_state(dangling, "pointer").unwrap(),
        Some(ReferenceResolutionState::MissingLoadable)
    );
    let resolved = link_to(&mut author, card_target);
    assert_eq!(
        author.generic_reference_state(resolved, "pointer").unwrap(),
        Some(ReferenceResolutionState::Resolved)
    );
    let wrong_type = link_to(&mut author, note_target);
    assert_eq!(
        author
            .generic_reference_state(wrong_type, "pointer")
            .unwrap(),
        Some(ReferenceResolutionState::InvalidType)
    );
}

#[test]
fn strong_local_still_requires_causal_target() {
    // A strong_local reference to a target that is not in the causal past is refused at creation,
    // and a strong_local reference to an existing target of the right definition resolves.
    let mut author = runtime_with_card(0x41);
    let scope = author.scope_id();
    let strong = reference_manifest(STRONG_LINK, "strong_local");
    author
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![strong.clone()],
            }],
        )
        .unwrap();
    let strong_key = pinned_key_of(&strong, STRONG_LINK);
    let dangling = author.transact(
        TransactionMetadata::default(),
        &[create_with_pointer(
            strong_key.clone(),
            ComponentReference {
                target_scope: scope,
                target_component: ComponentId::from_bytes([0x7e; 16]),
            },
        )],
    );
    assert!(
        dangling.is_err(),
        "a strong_local reference to a missing target is refused"
    );
    let target = created_component(
        &author
            .transact(TransactionMetadata::default(), &[create_card("Target")])
            .unwrap(),
    );
    let link = created_component(
        &author
            .transact(
                TransactionMetadata::default(),
                &[create_with_pointer(
                    strong_key,
                    ComponentReference {
                        target_scope: scope,
                        target_component: target,
                    },
                )],
            )
            .unwrap(),
    );
    assert_eq!(
        author.generic_reference_state(link, "pointer").unwrap(),
        Some(ReferenceResolutionState::Resolved)
    );
}

// -------------------------------------------------------------------------------------------------
// Text blocks as generic components (RM4.5 R2b failure list, items H3 to H10 and H19). A paragraph
// is a `core.paragraph@1` component, a heading is a `core.heading@1` component whose level is a
// mutable profile_state register (ADR-0023 decision 1), and the order of the scope root is the
// placement reducer's (ADR-0022 decision 8.1).

fn official_key(type_id: &str) -> PinnedDefinitionKey {
    let definition = collab_snapshot::kernel::ComponentRegistry::official()
        .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
        })
        .unwrap()
        .hash();
    PinnedDefinitionKey {
        type_id: type_id.into(),
        schema_version: 1,
        definition_hash: definition,
    }
}

fn create_official(type_id: &str, level: Option<i128>) -> Command {
    Command::CreateComponent {
        definition: official_key(type_id),
        initial_fields: level
            .map(|level| BTreeMap::from([("level".to_owned(), i(level))]))
            .unwrap_or_default(),
        references: BTreeMap::new(),
    }
}

fn set_level(component_id: ComponentId, level: i128) -> Command {
    set_field(component_id, "level", None, MarkValue::Set(i(level)))
}

/// The identities that the creating operation at `(actor, sequence, index)` derives: the component
/// and its owned `text`.
fn derived_block(actor_byte: u8, sequence: u64, index: u32) -> (ComponentId, TextId) {
    let creating =
        OperationId::new(ActorId::from_bytes([actor_byte; 16]), sequence, index).unwrap();
    (
        component_id_for_create(creating).unwrap(),
        owned_text_id_for_create(creating, "text").unwrap(),
    )
}

#[test]
fn create_text_block_lowers_to_129_and_128() {
    // H3 (R5): creating a text block is the generic step CreateComponent of the official definition,
    // with the derived identities, followed by the step AttachComponent that places the created
    // component at the scope root; one change holds operation 129 and then operation 128. The neighbours of the attach come from the placement order, and nothing lowers to
    // operations 96 or 112 to 115.
    let mut author = runtime(0x71);
    let heading = author
        .transact_block(TextBlockKind::Heading { level: 3 }, 0)
        .unwrap();
    let (heading_id, heading_text) = derived_block(0x71, 1, 0);
    assert_eq!(
        heading.created,
        vec![
            CreatedIdentity::Component(heading_id),
            CreatedIdentity::Text(heading_text)
        ]
    );
    let body = ChangeBody::decode_canonical(&heading.outbound_change).unwrap();
    match body.operations() {
        [Operation::ComponentCreate(create), Operation::ComponentPlacement(placement)] => {
            assert_eq!(create.definition, official_key("core.heading"));
            assert_eq!(
                create.initial_fields,
                BTreeMap::from([("level".to_owned(), i(3))])
            );
            assert!(create.references.is_empty());
            assert_eq!(placement.component_id, heading_id);
            assert_eq!(
                placement.action,
                PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }
            );
        }
        other => panic!("operations 129 and 128 are expected, got {other:?}"),
    }

    // A paragraph at index 1 follows the heading, and one at index 0 precedes it.
    let after = author.transact_block(TextBlockKind::Paragraph, 1).unwrap();
    let before = author.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let neighbours = |bytes: &[u8]| -> (PinnedDefinitionKey, BlockRef, BlockRef) {
        match ChangeBody::decode_canonical(bytes).unwrap().operations() {
            [Operation::ComponentCreate(create), Operation::ComponentPlacement(placement)] => {
                match &placement.action {
                    PlacementAction::Attach { before, after, .. } => {
                        (create.definition.clone(), *before, *after)
                    }
                    other => panic!("an attach is expected, got {other:?}"),
                }
            }
            other => panic!("operations 129 and 128 are expected, got {other:?}"),
        }
    };
    assert_eq!(
        neighbours(&after.outbound_change),
        (
            official_key("core.paragraph"),
            BlockRef::Component(heading_id),
            BlockRef::End
        )
    );
    let (paragraph_after, _) = derived_block(0x71, 2, 0);
    assert_eq!(
        neighbours(&before.outbound_change),
        (
            official_key("core.paragraph"),
            BlockRef::Start,
            BlockRef::Component(paragraph_after.min(heading_id).max(heading_id))
        ),
        "the first block of the order is the heading, which the new paragraph precedes"
    );
    // The order is placement order: the newest paragraph, the heading, the earlier paragraph.
    let (paragraph_before, _) = derived_block(0x71, 3, 0);
    assert_eq!(
        author.text_block_order().unwrap(),
        vec![paragraph_before, heading_id, paragraph_after]
    );
    // No accepted change carries a removed typed creation.
    for record in author.graph().accepted().values() {
        for operation in record.body().operations() {
            assert!(
                !matches!(operation.opcode(), 96 | 112 | 113 | 114 | 115),
                "a text block creation lowers to 129 and 128 only"
            );
        }
    }
}

#[test]
fn heading_create_carries_level_and_rejects_out_of_range() {
    // H4: the level is a profile_state register with the value schema 1 to 6. Levels 0 and 7 reject
    // the whole change at a 129 (rule C3) and at a 130 (rule R4); a valid write after creation
    // changes the visible level.
    let mut author = runtime(0x72);
    let created = author
        .transact_block(TextBlockKind::Heading { level: 2 }, 0)
        .unwrap();
    let heading = created_component(&created);
    assert_eq!(author.text_block(heading).unwrap().level, Some(2));

    for level in [0, 7] {
        // At a 129, from a remote actor.
        let mut receiver = runtime(0x73);
        let before = receiver.state_hash().unwrap();
        let bytes = foreign_change(
            &author,
            0x74,
            1,
            vec![],
            vec![Operation::ComponentCreate(ComponentCreate {
                definition: official_key("core.heading"),
                initial_fields: BTreeMap::from([("level".to_owned(), i(level))]),
                references: BTreeMap::new(),
            })],
        );
        assert!(
            receiver.apply_change_deferred_hash(&bytes).is_err(),
            "a level of {level} at a 129 rejects the change"
        );
        assert_eq!(receiver.state_hash().unwrap(), before);
        // At a 129, authored locally: refused before any write.
        assert!(author
            .transact(
                TransactionMetadata::default(),
                &[create_official("core.heading", Some(level))]
            )
            .is_err());
        // At a 130, from a remote actor that has applied the creation.
        let mut receiver = runtime(0x75);
        receiver
            .apply_change_deferred_hash(&created.outbound_change)
            .unwrap();
        let before = receiver.state_hash().unwrap();
        let bytes = foreign_change(
            &author,
            0x76,
            1,
            vec![created.change_id],
            vec![set_op(heading, "level", None, MarkValue::Set(i(level)))],
        );
        assert!(
            receiver.apply_change_deferred_hash(&bytes).is_err(),
            "a level of {level} at a 130 rejects the change"
        );
        assert_eq!(receiver.state_hash().unwrap(), before);
        assert_eq!(receiver.text_block(heading).unwrap().level, Some(2));
        // At a 130, authored locally.
        assert!(author
            .transact(TransactionMetadata::default(), &[set_level(heading, level)])
            .is_err());
        assert_eq!(author.text_block(heading).unwrap().level, Some(2));
    }
    // The command that creates a block refuses the same levels.
    for level in [0u8, 7] {
        assert!(author
            .transact_block(TextBlockKind::Heading { level }, 0)
            .is_err());
    }
    // A level is required: Clear is refused (rule P6).
    assert!(author
        .transact(
            TransactionMetadata::default(),
            &[set_field(heading, "level", None, MarkValue::Clear)]
        )
        .is_err());

    // A valid write after creation changes the visible level.
    author
        .transact(TransactionMetadata::default(), &[set_level(heading, 2)])
        .unwrap();
    assert_eq!(author.text_block(heading).unwrap().level, Some(2));
    author
        .transact(TransactionMetadata::default(), &[set_level(heading, 5)])
        .unwrap();
    assert_eq!(author.text_block(heading).unwrap().level, Some(5));
}

#[test]
fn text_block_commit_reports_created_identities() {
    // H5: a commit reports CreatedIdentity::Component and then CreatedIdentity::Text for a
    // paragraph and for a heading, in creation order, and a transaction that creates two blocks
    // reports each pair in the order of its creating operations (indexes 0 and 2).
    let mut runtime = runtime(0x77);
    let paragraph = runtime.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let (component, text) = derived_block(0x77, 1, 0);
    assert_eq!(
        paragraph.created,
        vec![
            CreatedIdentity::Component(component),
            CreatedIdentity::Text(text)
        ]
    );
    assert_eq!(runtime.text_block(component).unwrap().text_id, text);
    let heading = runtime
        .transact_block(TextBlockKind::Heading { level: 4 }, 1)
        .unwrap();
    let (component, text) = derived_block(0x77, 2, 0);
    assert_eq!(
        heading.created,
        vec![
            CreatedIdentity::Component(component),
            CreatedIdentity::Text(text)
        ]
    );
    assert_eq!(runtime.text_block(component).unwrap().level, Some(4));

    let both = sugar::transact_text_blocks(
        &mut runtime,
        TransactionMetadata::default(),
        &[
            (TextBlockKind::Paragraph, 2),
            (TextBlockKind::Heading { level: 1 }, 3),
        ],
    )
    .unwrap();
    let (first, first_text) = derived_block(0x77, 3, 0);
    let (second, second_text) = derived_block(0x77, 3, 2);
    assert_eq!(
        both.created,
        vec![
            CreatedIdentity::Component(first),
            CreatedIdentity::Text(first_text),
            CreatedIdentity::Component(second),
            CreatedIdentity::Text(second_text),
        ]
    );
}

#[test]
fn component_without_attach_is_not_in_text_block_order() {
    // H6 (BK3): the creation-order rule is gone. A paragraph created by a 129 alone has no
    // placement, so the scope root has no order for it until an explicit 128 attaches it.
    let mut runtime = runtime(0x78);
    let created = runtime
        .transact(
            TransactionMetadata::default(),
            &[create_official("core.paragraph", None)],
        )
        .unwrap();
    let component = created_component(&created);
    assert!(runtime.text_block_order().unwrap().is_empty());
    assert!(
        runtime.text_block(component).is_some(),
        "the component is a paragraph by its definition"
    );
    assert_eq!(
        runtime.component_state().unwrap().lifecycle(component),
        Some(&ComponentLifecycleState::Detached)
    );
    // Another creation in a later change does not order it either.
    runtime
        .transact(
            TransactionMetadata::default(),
            &[create_official("core.paragraph", None)],
        )
        .unwrap();
    assert!(runtime.text_block_order().unwrap().is_empty());
    // Once the log holds an explicit placement, the unattached paragraphs are still not ordered.
    let placed = runtime.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let placed = created_component(&placed);
    assert_eq!(runtime.text_block_order().unwrap(), vec![placed]);
    // The explicit attach is what orders it.
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::AttachComponent {
                component_id: component,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(placed),
                after: BlockRef::End,
            }],
        )
        .unwrap();
    assert_eq!(runtime.text_block_order().unwrap(), vec![placed, component]);
}

/// A snapshot blob whose canonical state carries the extra top-level field `name`.
fn snapshot_with_extra_state_field(bytes: &[u8], name: &str, value: CborValue) -> Vec<u8> {
    let CborValue::Map(wrapper) = decode_canonical(bytes).unwrap() else {
        panic!("the snapshot blob is a map")
    };
    let mut wrapper: BTreeMap<String, CborValue> = wrapper
        .into_iter()
        .map(|(key, value)| match key {
            CborValue::Text(key) => (key, value),
            other => panic!("unexpected key {other:?}"),
        })
        .collect();
    let CborValue::Bytes(state_bytes) = wrapper.remove("canonical_state").unwrap() else {
        panic!("the canonical state is bytes")
    };
    let CborValue::Map(mut state) = decode_canonical(&state_bytes).unwrap() else {
        panic!("the canonical state is a map")
    };
    state.push((CborValue::Text(name.into()), value));
    wrapper.insert(
        "canonical_state".into(),
        CborValue::Bytes(encode(&collab_codec::canonical_map(state).unwrap()).unwrap()),
    );
    encode(&CborValue::Map(
        wrapper
            .into_iter()
            .map(|(key, value)| (CborValue::Text(key), value))
            .collect(),
    ))
    .unwrap()
}

#[test]
fn snapshot_refuses_text_blocks_field() {
    // H8: the canonical state has no text_blocks field any more (a text block is a generic
    // component). A state that carries one is refused as an unknown field, never ignored.
    let mut runtime = runtime(0x7d);
    runtime.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let blob = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    assert!(Snapshot::decode_canonical(&blob).is_ok());
    let with_field =
        snapshot_with_extra_state_field(&blob, "text_blocks", CborValue::Array(vec![]));
    assert_ne!(with_field, blob);
    let error = Snapshot::decode_canonical(&with_field).unwrap_err();
    assert!(
        !matches!(error, CollabError::UnsupportedArtifactVersion { .. }),
        "the refusal is about the unknown field, got {error:?}"
    );
    // A different unknown field is refused the same way, so the refusal is the closed state shape.
    assert!(Snapshot::decode_canonical(&snapshot_with_extra_state_field(
        &blob,
        "text_blocks_v2",
        CborValue::Array(vec![])
    ))
    .is_err());
}

#[test]
fn text_block_snapshot_round_trips_as_generic_components() {
    // H8: a paragraph and a heading are stored as core.generic.v1 envelopes, the snapshot has no
    // text_blocks field, and the blob is byte-identical after a decode and a restore.
    let mut runtime = runtime(0x7e);
    let heading = runtime
        .transact_block(TextBlockKind::Heading { level: 3 }, 0)
        .unwrap();
    let paragraph = runtime.transact_block(TextBlockKind::Paragraph, 1).unwrap();
    let heading_id = created_component(&heading);
    let paragraph_id = created_component(&paragraph);
    let heading_text = runtime.text_block(heading_id).unwrap().text_id;
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: heading_text,
                scalar_index: 0,
                text: "Title".into(),
            }],
        )
        .unwrap();
    runtime
        .transact(TransactionMetadata::default(), &[set_level(heading_id, 4)])
        .unwrap();

    let blob = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    assert_eq!(
        decoded.snapshot_blob_bytes().unwrap(),
        blob,
        "byte equality after decode"
    );
    // The canonical state holds the two blocks as generic envelopes and no text_blocks field.
    let CborValue::Map(state) =
        decode_canonical(&decoded.canonical_state_bytes().unwrap()).unwrap()
    else {
        panic!("the canonical state is a map")
    };
    assert!(!state
        .iter()
        .any(|(key, _)| key == &CborValue::Text("text_blocks".into())));
    let generic_types: Vec<String> = decoded
        .component_kernel()
        .generic_components()
        .map(|component| component.definition().type_id.clone())
        .collect();
    assert_eq!(generic_types.len(), 2);
    assert!(generic_types.contains(&"core.heading".to_owned()));
    assert!(generic_types.contains(&"core.paragraph".to_owned()));

    let restored =
        DocumentRuntime::from_snapshot(decoded, ActorId::from_bytes([0x7f; 16])).unwrap();
    assert_eq!(
        restored.current_snapshot().snapshot_blob_bytes().unwrap(),
        blob,
        "the restored runtime re-exports the same blob"
    );
    assert_eq!(
        restored.state_hash().unwrap(),
        runtime.state_hash().unwrap()
    );
    assert_eq!(
        restored.text_block_order().unwrap(),
        vec![heading_id, paragraph_id]
    );
    assert_eq!(restored.text_block(heading_id).unwrap().level, Some(4));
    assert_eq!(restored.visible_text(heading_text), "Title");
}

#[test]
fn heading_level_change_emits_component_changed() {
    // H9 (RM4.5 R3): a visible level change emits ComponentChanged for the level field (rule P-C),
    // both for the author and for a replica that applies the 130; a write that leaves the visible
    // level unchanged (a concurrent candidate with a lower OperationId) changes the hash and
    // emits no patch (rule R6).
    let mut author = runtime(0x81);
    let created = author
        .transact_block(TextBlockKind::Heading { level: 1 }, 0)
        .unwrap();
    let heading = created_component(&created);
    let written = author
        .transact(TransactionMetadata::default(), &[set_level(heading, 4)])
        .unwrap();
    assert_eq!(
        written.patches,
        vec![Patch::ComponentChanged {
            component_id: heading,
            field_paths: vec![("level".into(), None)],
        }]
    );
    assert_eq!(author.text_block(heading).unwrap().level, Some(4));

    let mut replica = runtime(0x82);
    replica
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    let applied = replica
        .apply_change_deferred_hash(&written.outbound_change)
        .unwrap();
    assert_eq!(
        applied.patches,
        vec![Patch::ComponentChanged {
            component_id: heading,
            field_paths: vec![("level".into(), None)],
        }]
    );
    assert_eq!(replica.text_block(heading).unwrap().level, Some(4));

    // Two concurrent writes: the one of the greater OperationId (actor 0x84) stays visible, and the
    // late arrival of the lower one (actor 0x83) emits no patch.
    let high = foreign_change(
        &author,
        0x84,
        1,
        vec![created.change_id],
        vec![set_op(heading, "level", None, MarkValue::Set(i(6)))],
    );
    let low = foreign_change(
        &author,
        0x83,
        1,
        vec![created.change_id],
        vec![set_op(heading, "level", None, MarkValue::Set(i(2)))],
    );
    let mut receiver = runtime(0x85);
    receiver
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    let after_high = receiver.apply_change_deferred_hash(&high).unwrap();
    assert_eq!(
        after_high.patches,
        vec![Patch::ComponentChanged {
            component_id: heading,
            field_paths: vec![("level".into(), None)],
        }]
    );
    let hash_before = receiver.state_hash().unwrap();
    let after_low = receiver.apply_change_deferred_hash(&low).unwrap();
    assert!(
        after_low.patches.is_empty(),
        "a hidden candidate emits no patch"
    );
    assert_ne!(receiver.state_hash().unwrap(), hash_before);
    assert_eq!(receiver.text_block(heading).unwrap().level, Some(6));
}

#[test]
fn heading_level_register_converges_under_permutations() {
    // H10: concurrent level writes are candidates of one register (rules R2 and R3). Every delivery
    // order of two writes, and of three writes, reaches one state hash, and the visible level is
    // the value of the greatest OperationId (the greatest actor, because the sequences are equal).
    fn orders(count: usize) -> Vec<Vec<usize>> {
        fn extend(prefix: Vec<usize>, rest: Vec<usize>, out: &mut Vec<Vec<usize>>) {
            if rest.is_empty() {
                out.push(prefix);
                return;
            }
            for index in 0..rest.len() {
                let mut next_rest = rest.clone();
                let head = next_rest.remove(index);
                let mut next = prefix.clone();
                next.push(head);
                extend(next, next_rest, out);
            }
        }
        let mut out = Vec::new();
        extend(Vec::new(), (0..count).collect(), &mut out);
        out
    }

    let mut author = runtime(0x91);
    let created = author
        .transact_block(TextBlockKind::Heading { level: 1 }, 0)
        .unwrap();
    let heading = created_component(&created);
    // Actors 0x92, 0x93, and 0x94 write 2, 5, and 3; the greatest OperationId is actor 0x94's, and
    // it is not the greatest value, so the rule is the OperationId order and not a numeric maximum.
    let writes: Vec<(u8, i128, Vec<u8>)> = [(0x92u8, 2i128), (0x93, 5), (0x94, 3)]
        .into_iter()
        .map(|(actor_byte, level)| {
            (
                actor_byte,
                level,
                foreign_change(
                    &author,
                    actor_byte,
                    1,
                    vec![created.change_id],
                    vec![set_op(heading, "level", None, MarkValue::Set(i(level)))],
                ),
            )
        })
        .collect();
    for count in [2usize, 3] {
        let expected_level = writes[..count].last().unwrap().1;
        let mut hashes = Vec::new();
        for order in orders(count) {
            let mut replica = runtime(0x95);
            replica
                .apply_change_deferred_hash(&created.outbound_change)
                .unwrap();
            for index in order {
                replica
                    .apply_change_deferred_hash(&writes[index].2)
                    .unwrap();
            }
            assert_eq!(
                replica.text_block(heading).unwrap().level,
                Some(u8::try_from(expected_level).unwrap()),
                "the greatest OperationId of {count} concurrent writes is visible"
            );
            hashes.push(replica.state_hash().unwrap());
        }
        assert!(
            hashes.windows(2).all(|pair| pair[0] == pair[1]),
            "every delivery order of {count} writes reaches one canonical state"
        );
    }
}

#[test]
fn placement_log_has_no_synthetic_creation_entries() {
    // H19 (ADR-0022 decision 8.1): the explicit placement log holds one entry for each operation 128
    // that was applied and none for a creation, so creating components adds nothing to the log. The
    // cap on the length of the log is gone (RM4.6 P4): the log is bounded by the snapshot budgets
    // only.
    let mut runtime = runtime(0xa1);
    sugar::transact_text_blocks(
        &mut runtime,
        TransactionMetadata::default(),
        &[
            (TextBlockKind::Paragraph, 0),
            (TextBlockKind::Heading { level: 2 }, 1),
        ],
    )
    .unwrap();
    let detached = runtime
        .transact(
            TransactionMetadata::default(),
            &[
                create_official("core.paragraph", None),
                create_official("core.heading", Some(1)),
            ],
        )
        .unwrap();
    assert_eq!(detached.created.len(), 4);
    let (first, _) = derived_block(0xa1, 2, 0);
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: first,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .ok();

    let applied_placements: Vec<OperationId> = runtime
        .graph()
        .accepted()
        .values()
        .flat_map(|record| {
            let body = record.body();
            body.operations()
                .iter()
                .enumerate()
                .filter(|(_, operation)| matches!(operation, Operation::ComponentPlacement(_)))
                .map(|(index, _)| body.operation_id(index).unwrap())
                .collect::<Vec<_>>()
        })
        .collect();
    let snapshot = runtime.current_snapshot();
    let log = snapshot.component_kernel().explicit_placement_log();
    assert_eq!(
        log.len(),
        applied_placements.len(),
        "one explicit entry per applied operation 128"
    );
    assert_eq!(
        applied_placements.len(),
        2,
        "the two attaches of the first change"
    );
    for operation_id in &applied_placements {
        assert!(log.contains_key(operation_id));
    }
    // No entry is placed by the operation that created its component.
    for component in runtime
        .component_state()
        .unwrap()
        .components()
        .keys()
        .copied()
    {
        let created_by = snapshot
            .component_kernel()
            .generic_component(component)
            .map(|generic| generic.created_by());
        for (operation_id, entry) in log {
            if entry.component_id == component {
                assert_ne!(Some(*operation_id), created_by);
            }
        }
    }
}

// -------------------------------------------------------------------------------------------------
// Datasets and derived views as generic components (RM4.5 R2c failure list, items N4 to N13, N17).
// A dataset is a `core.dataset@1` component of the `core.dataset.v3` profile: its `columns` are an
// immutable register and its `cells` are a `profile_map` whose key is the lowercase hexadecimal of
// the canonical CBOR of `[row-id, field-id]` (ADR-0023 rules D1 to D5). A table or chart view is a
// `core.derived-view.v1` component with a strong_local `source` reference (rules V1 to V3).

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The key of a dataset cell, derived here independently of the runtime: the lowercase hexadecimal
/// of the canonical CBOR of the two-element array of text (ADR-0023 rule D2).
fn cell_key(row: &str, field: &str) -> String {
    hex_of(
        &encode(&CborValue::Array(vec![
            CborValue::Text(row.into()),
            CborValue::Text(field.into()),
        ]))
        .unwrap(),
    )
}

fn columns_value(columns: &[(&str, &str)]) -> CanonicalValue {
    array(
        columns
            .iter()
            .map(|(field_id, column_type)| {
                map(vec![("field_id", t(field_id)), ("type", t(column_type))])
            })
            .collect(),
    )
}

fn create_dataset_command(columns: &[(&str, &str)]) -> Command {
    Command::CreateComponent {
        definition: official_key("core.dataset"),
        initial_fields: BTreeMap::from([("columns".to_owned(), columns_value(columns))]),
        references: BTreeMap::new(),
    }
}

fn create_view_command(
    type_id: &str,
    scope: ScopeId,
    source: ComponentId,
    fields: &[(&str, &str)],
) -> Command {
    Command::CreateComponent {
        definition: official_key(type_id),
        initial_fields: fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), t(value)))
            .collect(),
        references: BTreeMap::from([(
            "source".to_owned(),
            ComponentReference {
                target_scope: scope,
                target_component: source,
            },
        )]),
    }
}

fn write_cell(dataset: ComponentId, row: &str, field: &str, value: CanonicalValue) -> Command {
    set_field(
        dataset,
        "cells",
        Some(&cell_key(row, field)),
        MarkValue::Set(value),
    )
}

/// A replica that holds one dataset with a text column `name` and an int column `score`.
fn runtime_with_dataset(actor_byte: u8) -> (DocumentRuntime, ComponentId) {
    let mut replica = runtime(actor_byte);
    let created = replica
        .transact(
            TransactionMetadata::default(),
            &[create_dataset_command(&[
                ("name", "text"),
                ("score", "int"),
            ])],
        )
        .expect("a dataset is created by operation 129");
    let dataset = created_component(&created);
    (replica, dataset)
}

fn refused_without_effect(replica: &mut DocumentRuntime, command: Command, why: &str) {
    let before = replica.state_hash().unwrap();
    assert!(
        replica
            .transact(TransactionMetadata::default(), &[command])
            .is_err(),
        "{why}"
    );
    assert_eq!(
        replica.state_hash().unwrap(),
        before,
        "{why}: a refused command leaves the state unchanged"
    );
}

#[test]
fn dataset_v3_column_and_cell_rules() {
    // N4 (rule D1): a dataset is created by operation 129 with an immutable columns register. The
    // R1 deferral (UnsupportedStateProfile) is gone, so a valid list is admitted and every shape
    // the schema or rule D1 forbids is refused.
    let mut replica = runtime(0xc1);
    let created = replica
        .transact(
            TransactionMetadata::default(),
            &[create_dataset_command(&[
                ("name", "text"),
                ("score", "int"),
            ])],
        )
        .expect("a valid column list is admitted");
    let dataset = created_component(&created);
    // A stored value is in canonical form: its map entries are in canonical key order.
    let canonical = |value: CanonicalValue| {
        collab_history::canonical_value_from_cbor(
            collab_history::canonical_value_to_cbor(&value).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(
        replica
            .generic_component(dataset)
            .unwrap()
            .visible_value("columns"),
        Some(&canonical(columns_value(&[
            ("name", "text"),
            ("score", "int")
        ])))
    );
    assert_eq!(
        replica.component_state().unwrap().lifecycle(dataset),
        Some(&ComponentLifecycleState::Detached),
        "rule C7: a created dataset starts Detached"
    );
    let names: Vec<String> = (0..257).map(|n| format!("c{n}")).collect();
    let too_many: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "int")).collect();
    refused_without_effect(
        &mut replica,
        create_dataset_command(&[("a", "int"), ("a", "text")]),
        "rule D1: duplicate column identifiers",
    );
    refused_without_effect(
        &mut replica,
        create_dataset_command(&[("a", "float")]),
        "a column type other than text or int",
    );
    refused_without_effect(
        &mut replica,
        create_dataset_command(&too_many),
        "more than 256 columns",
    );
    refused_without_effect(
        &mut replica,
        Command::CreateComponent {
            definition: official_key("core.dataset"),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        },
        "a dataset without its required columns",
    );
    refused_without_effect(
        &mut replica,
        set_field(
            dataset,
            "columns",
            None,
            MarkValue::Set(columns_value(&[("x", "int")])),
        ),
        "rule P4: columns is immutable",
    );
}

#[test]
fn dataset_cell_key_must_be_canonical_hex_and_name_a_column() {
    // N5 (rule D2): the key is exactly the lowercase hex of the canonical CBOR of the two-element
    // array, and its field-id names a column.
    let (mut replica, dataset) = runtime_with_dataset(0xc2);
    let exact = cell_key("row-1", "score");
    replica
        .transact(
            TransactionMetadata::default(),
            &[write_cell(dataset, "row-1", "score", i(7))],
        )
        .expect("the exact key is admitted");
    let text_pair = |items: Vec<CborValue>| hex_of(&encode(&CborValue::Array(items)).unwrap());
    let three_elements = text_pair(vec![
        CborValue::Text("row".into()),
        CborValue::Text("score".into()),
        CborValue::Text("extra".into()),
    ]);
    let one_element = text_pair(vec![CborValue::Text("row".into())]);
    let non_text_row = text_pair(vec![CborValue::Int(1), CborValue::Text("score".into())]);
    let cases: Vec<(String, &str)> = vec![
        (exact.to_uppercase(), "uppercase hexadecimal"),
        (format!("{exact}00"), "trailing bytes after the array"),
        (three_elements, "a three-element array"),
        (one_element, "a one-element array"),
        (non_text_row, "a non-text row identifier"),
        (exact[1..].to_owned(), "an odd number of digits"),
        ("row-1:score".to_owned(), "a key that is not hexadecimal"),
        (String::new(), "an empty key"),
        (cell_key("", "score"), "an empty row identifier"),
        (cell_key("row", ""), "an empty field identifier"),
        (
            cell_key(&"r".repeat(65), "score"),
            "a 65-byte row identifier",
        ),
        (
            cell_key("row", &"f".repeat(65)),
            "a 65-byte field identifier",
        ),
        (
            cell_key("row", "unknown"),
            "a field-id that names no column",
        ),
    ];
    for (key, why) in cases {
        refused_without_effect(
            &mut replica,
            set_field(dataset, "cells", Some(&key), MarkValue::Set(i(1))),
            why,
        );
    }
    // A key of the right shape under 64-byte row and field identifiers is admitted.
    let field = "f".repeat(64);
    let mut wide = self::runtime(0xc3);
    let created = wide
        .transact(
            TransactionMetadata::default(),
            &[create_dataset_command(&[(field.as_str(), "int")])],
        )
        .unwrap();
    let wide_dataset = created_component(&created);
    wide.transact(
        TransactionMetadata::default(),
        &[write_cell(wide_dataset, &"r".repeat(64), &field, i(1))],
    )
    .expect("64-byte identifiers give the 266-byte key and are admitted");
}

#[test]
fn dataset_cell_value_must_match_column_type() {
    // N6 (rule D3): a text column holds text and an int column holds an int.
    let (mut replica, dataset) = runtime_with_dataset(0xc4);
    replica
        .transact(
            TransactionMetadata::default(),
            &[
                write_cell(dataset, "row", "name", t("Ada")),
                write_cell(dataset, "row", "score", i(9)),
            ],
        )
        .expect("matching types are admitted");
    refused_without_effect(
        &mut replica,
        write_cell(dataset, "row", "score", t("nine")),
        "text in an int column",
    );
    refused_without_effect(
        &mut replica,
        write_cell(dataset, "row", "name", i(9)),
        "an int in a text column",
    );
    refused_without_effect(
        &mut replica,
        write_cell(dataset, "row", "name", CanonicalValue::Bool(true)),
        "a boolean is neither text nor int",
    );
    refused_without_effect(
        &mut replica,
        write_cell(dataset, "row", "name", t(&"x".repeat(65_537))),
        "text longer than 65,536 bytes",
    );
}

#[test]
fn dataset_cell_clear_is_refused() {
    // N7 (rule D4 and rule P6): a cell is never cleared.
    let (mut replica, dataset) = runtime_with_dataset(0xc5);
    replica
        .transact(
            TransactionMetadata::default(),
            &[write_cell(dataset, "row", "score", i(1))],
        )
        .unwrap();
    refused_without_effect(
        &mut replica,
        set_field(
            dataset,
            "cells",
            Some(&cell_key("row", "score")),
            MarkValue::Clear,
        ),
        "Clear on a cell that has a value",
    );
    refused_without_effect(
        &mut replica,
        set_field(
            dataset,
            "cells",
            Some(&cell_key("row", "name")),
            MarkValue::Clear,
        ),
        "Clear on a cell that never had a value",
    );
}

#[test]
fn dataset_cells_are_profile_map_registers() {
    // N8 and N10 (ADR-0013 through ADR-0022 rules R1 to R6): concurrent writes of one cell are
    // candidates of the register of its hexadecimal key, the visible value is the candidate with the
    // greatest OperationId, and the antichain is never truncated.
    let (author, dataset) = runtime_with_dataset(0xc6);
    let creation = author.graph().accepted().keys().copied().next().unwrap();
    let created_bytes = author
        .graph()
        .record(&creation)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let key = cell_key("row", "score");
    let writers: Vec<Vec<u8>> = (1u8..=40)
        .map(|actor| {
            foreign_change(
                &author,
                0x80 + actor,
                1,
                vec![creation],
                vec![set_op(
                    dataset,
                    "cells",
                    Some(&key),
                    MarkValue::Set(i(i128::from(actor))),
                )],
            )
        })
        .collect();
    let mut replica = self::runtime(0xc7);
    replica.apply_change_deferred_hash(&created_bytes).unwrap();
    for change in &writers {
        replica.apply_change_deferred_hash(change).unwrap();
    }
    let component = replica.generic_component(dataset).unwrap();
    let Some(collab_snapshot::kernel::GenericFieldState::Map(entries)) =
        component.fields().get("cells")
    else {
        panic!("cells is a profile_map field")
    };
    assert_eq!(entries.len(), 1, "one register per written key");
    let register = &entries[&key];
    assert_eq!(
        register.candidate_count(),
        40,
        "R5: no candidate is truncated"
    );
    assert_eq!(
        component.visible_map_value("cells", &key),
        Some(&i(40)),
        "R3: the greatest OperationId (actor 0xa8) is visible"
    );
    let ids: Vec<OperationId> = register
        .candidates()
        .iter()
        .map(|candidate| candidate.operation_id())
        .collect();
    assert!(
        ids.windows(2).all(|pair| pair[0] < pair[1]),
        "R1: candidates are sorted by OperationId"
    );
    // Every delivery order reaches the same canonical state.
    let mut reversed = self::runtime(0xc8);
    reversed.apply_change_deferred_hash(&created_bytes).unwrap();
    for change in writers.iter().rev() {
        reversed.apply_change_deferred_hash(change).unwrap();
    }
    assert_eq!(
        replica.state_hash().unwrap(),
        reversed.state_hash().unwrap()
    );
}

/// The official `core.dataset@1` manifest under another type identifier: an alias dataset.
fn alias_dataset_manifest() -> CanonicalValue {
    let CanonicalValue::Map(mut entries) = collab_snapshot::kernel::ComponentRegistry::official()
        .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
            type_id: "core.dataset".into(),
            schema_version: 1,
        })
        .unwrap()
        .manifest()
        .unwrap()
    else {
        panic!("a manifest is a map")
    };
    for (key, value) in entries.iter_mut() {
        if *key == t("type_id") {
            *value = t("example.dataset");
        }
    }
    CanonicalValue::Map(entries)
}

#[test]
fn derived_view_source_rules() {
    // N11 (rules V1, C5, O1, O4): a view creation references an existing `core.dataset@1` of the
    // same scope through its `source` field, and nothing else.
    let (mut replica, dataset) = runtime_with_dataset(0xd2);
    let scope = replica.scope_id();
    let created = replica
        .transact(
            TransactionMetadata::default(),
            &[create_view_command("core.table-view", scope, dataset, &[])],
        )
        .expect("a table view over an existing dataset is admitted");
    let view = created_component(&created);
    assert_eq!(
        replica.generic_reference_state(view, "source").unwrap(),
        Some(ReferenceResolutionState::Resolved)
    );
    let paragraph = created_component(
        &replica
            .transact(
                TransactionMetadata::default(),
                &[create_official("core.paragraph", None)],
            )
            .unwrap(),
    );
    refused_without_effect(
        &mut replica,
        create_view_command(
            "core.table-view",
            scope,
            ComponentId::from_bytes([0x7e; 16]),
            &[],
        ),
        "a source that does not exist",
    );
    refused_without_effect(
        &mut replica,
        create_view_command(
            "core.table-view",
            ScopeId::from_bytes([0x63; 16]),
            dataset,
            &[],
        ),
        "a source in another scope",
    );
    refused_without_effect(
        &mut replica,
        create_view_command("core.table-view", scope, paragraph, &[]),
        "a source that is a paragraph",
    );
    refused_without_effect(
        &mut replica,
        Command::CreateComponent {
            definition: official_key("core.table-view"),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        },
        "a view without its required source",
    );
    refused_without_effect(
        &mut replica,
        Command::CreateComponent {
            definition: official_key("core.table-view"),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::from([(
                "dataset".to_owned(),
                ComponentReference {
                    target_scope: scope,
                    target_component: dataset,
                },
            )]),
        },
        "a reference under a field name other than source",
    );
    refused_without_effect(
        &mut replica,
        create_view_command(
            "core.chart-view",
            scope,
            dataset,
            &[("label_field", "name")],
        ),
        "a chart without its required value_field",
    );
    // An alias dataset is not a target of the official source field (InvalidComponentReference).
    let alias = alias_dataset_manifest();
    replica
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![alias.clone()],
            }],
        )
        .unwrap();
    let alias_dataset = created_component(
        &replica
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: pinned_key_of(&alias, "example.dataset"),
                    initial_fields: BTreeMap::from([(
                        "columns".to_owned(),
                        columns_value(&[("name", "text")]),
                    )]),
                    references: BTreeMap::new(),
                }],
            )
            .expect("an alias dataset is created by operation 129"),
    );
    let before = replica.state_hash().unwrap();
    let error = replica
        .transact(
            TransactionMetadata::default(),
            &[create_view_command(
                "core.table-view",
                scope,
                alias_dataset,
                &[],
            )],
        )
        .unwrap_err();
    assert_eq!(
        error,
        CollabError::ComponentKernel(ComponentKernelError::InvalidComponentReference),
        "a view over an alias dataset is refused with the reference class"
    );
    assert_eq!(replica.state_hash().unwrap(), before);
}

#[test]
fn derived_view_creation_in_the_same_change_follows_operation_order() {
    // N11 (rules O1 and O4): a view whose source dataset is created earlier in the same change is
    // admitted, and one whose source is created at a higher operation index is refused.
    let mut replica = runtime(0xd3);
    let scope = replica.scope_id();
    let dataset =
        component_id_for_create(OperationId::new(ActorId::from_bytes([0xd3; 16]), 1, 0).unwrap())
            .unwrap();
    let create_dataset = || {
        Operation::ComponentCreate(ComponentCreate {
            definition: official_key("core.dataset"),
            initial_fields: BTreeMap::from([(
                "columns".to_owned(),
                columns_value(&[("a", "int")]),
            )]),
            references: BTreeMap::new(),
        })
    };
    let view = |source| {
        Operation::ComponentCreate(ComponentCreate {
            definition: official_key("core.table-view"),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::from([(
                "source".to_owned(),
                ComponentReference {
                    target_scope: scope,
                    target_component: source,
                },
            )]),
        })
    };
    let ordered = foreign_change(
        &replica,
        0xd3,
        1,
        Vec::new(),
        vec![create_dataset(), view(dataset)],
    );
    let later_source =
        component_id_for_create(OperationId::new(ActorId::from_bytes([0xd4; 16]), 1, 1).unwrap())
            .unwrap();
    let reversed = foreign_change(
        &replica,
        0xd4,
        1,
        Vec::new(),
        vec![view(later_source), create_dataset()],
    );
    assert!(
        replica.apply_change_deferred_hash(&reversed).is_err(),
        "a source created at a higher operation index does not exist yet (rule O1)"
    );
    replica
        .apply_change_deferred_hash(&ordered)
        .expect("a source created earlier in the same change is admitted");
    assert!(replica.generic_component(dataset).is_some());
}

#[test]
fn chart_projection_mismatch_is_invalid_not_rejected() {
    // N12 (rule V2): label_field and value_field are immutable text values that name columns. Their
    // match to the column types is checked at projection, so a mismatch is an invalid projection of
    // that chart and never rejects a change.
    let (mut replica, dataset) = runtime_with_dataset(0xd5);
    let scope = replica.scope_id();
    replica
        .transact(
            TransactionMetadata::default(),
            &[
                write_cell(dataset, "row", "name", t("Ada")),
                write_cell(dataset, "row", "score", i(9)),
            ],
        )
        .unwrap();
    let chart = |label: &str, value: &str| {
        create_view_command(
            "core.chart-view",
            scope,
            dataset,
            &[("label_field", label), ("value_field", value)],
        )
    };
    let valid = created_component(
        &replica
            .transact(TransactionMetadata::default(), &[chart("name", "score")])
            .unwrap(),
    );
    assert_eq!(replica.chart_projection(valid).unwrap().points.len(), 1);
    for (label, value, why) in [
        ("score", "score", "an int column as the label"),
        ("name", "name", "a text column as the value"),
        ("name", "missing", "a value_field that names no column"),
        ("missing", "score", "a label_field that names no column"),
    ] {
        let created = replica
            .transact(TransactionMetadata::default(), &[chart(label, value)])
            .unwrap_or_else(|error| panic!("{why} is admitted by the replicated rules: {error:?}"));
        let view = created_component(&created);
        assert_eq!(
            replica.chart_projection(view).unwrap_err(),
            CollabError::InvalidRange,
            "{why} is an invalid projection"
        );
    }
    refused_without_effect(
        &mut replica,
        set_field(valid, "label_field", None, MarkValue::Set(t("score"))),
        "rule P4: label_field is immutable",
    );
}

#[test]
fn derived_view_state_holds_only_source_and_fields() {
    // N13 (rule V3): a projection is derived and never canonical. The canonical state of a chart
    // holds its two immutable registers and its source reference, and a table holds its source.
    let (mut replica, dataset) = runtime_with_dataset(0xd6);
    let scope = replica.scope_id();
    let chart = created_component(
        &replica
            .transact(
                TransactionMetadata::default(),
                &[create_view_command(
                    "core.chart-view",
                    scope,
                    dataset,
                    &[("label_field", "name"), ("value_field", "score")],
                )],
            )
            .unwrap(),
    );
    let table = created_component(
        &replica
            .transact(
                TransactionMetadata::default(),
                &[create_view_command("core.table-view", scope, dataset, &[])],
            )
            .unwrap(),
    );
    replica
        .transact(
            TransactionMetadata::default(),
            &[write_cell(dataset, "row", "score", i(3))],
        )
        .unwrap();
    let state = replica.component_state().unwrap();
    let chart_envelope = &state.components()[&chart];
    assert_eq!(
        chart_envelope
            .durable_state()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["label_field", "value_field"]
    );
    assert_eq!(
        chart_envelope
            .references()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["source"]
    );
    assert!(chart_envelope.owned_resources().is_empty());
    let table_envelope = &state.components()[&table];
    assert!(table_envelope.durable_state().is_empty());
    assert_eq!(
        table_envelope
            .references()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["source"]
    );
}

#[test]
fn removed_operations_are_refused_by_the_runtime_and_leave_no_state() {
    // RM4.5 R3 (ADR-0022 decision 1). This replaces text_block_create_96_is_refused_until_r3
    // and operations_112_to_115_are_refused_by_materialization, which pinned the interim state in
    // which the removed operations still decoded and materialization refused them. Now they fail
    // at decoding as unknown operation tags, so the runtime refuses the change before any state
    // changes. The decoder-level property is also covered by removed_operation_tags_decode_as_
    // unknown_opcode (collab-history tests/removed_operations.rs).
    use collab_codec::{encode, CborValue};
    let mut replica = runtime(0xd7);
    let before = replica.state_hash().unwrap();
    let id16 = |byte: u8| CborValue::Bytes(vec![byte; 16]);
    let removed = [
        (
            96,
            CborValue::Array(vec![
                id16(1),
                id16(2),
                CborValue::Array(vec![CborValue::Int(0)]),
                CborValue::Array(vec![CborValue::Int(0)]),
                CborValue::Array(vec![CborValue::Int(1)]),
            ]),
        ),
        (
            112,
            CborValue::Array(vec![id16(1), CborValue::Array(vec![])]),
        ),
        (
            113,
            CborValue::Array(vec![
                id16(1),
                CborValue::Text("row".into()),
                CborValue::Text("score".into()),
                CborValue::Array(vec![CborValue::Int(1), CborValue::Int(1)]),
            ]),
        ),
        (114, CborValue::Array(vec![id16(1), id16(2)])),
        (
            115,
            CborValue::Array(vec![
                id16(1),
                id16(2),
                CborValue::Text("label".into()),
                CborValue::Text("score".into()),
            ]),
        ),
    ];
    for (tag, payload) in removed {
        let change = encode(&CborValue::Array(vec![
            CborValue::Int(2),
            CborValue::Bytes(DocumentId::default().as_bytes().to_vec()),
            CborValue::Bytes(ScopeId::default().as_bytes().to_vec()),
            id16(0xe0),
            CborValue::Int(1),
            CborValue::Array(Vec::new()),
            id16(8),
            CborValue::Map(Vec::new()),
            CborValue::Array(vec![CborValue::Array(vec![CborValue::Int(tag), payload])]),
        ]))
        .unwrap();
        assert_eq!(
            replica.apply_change_deferred_hash(&change).unwrap_err(),
            CollabError::Structural("unknown operation opcode".into()),
            "operation {tag} is an unknown operation tag"
        );
        assert_eq!(replica.state_hash().unwrap(), before);
        assert!(replica.graph().accepted().is_empty());
    }
}

mod catalog;
mod comment_creator;
mod predecessors;
mod quarantine;
mod read;
mod root_texts;
mod undo_components;
