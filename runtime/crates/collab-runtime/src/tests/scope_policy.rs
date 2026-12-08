//! Wave 1 comprehensive runtime & permutation convergence tests covering:
//! - Item 1a + Addition B: `scope_root` + `leading` (`field_equals`, `empty_texts`, `leading.max`),
//!   concurrent genesis `SetScopePolicy` and concurrent `SetScopePolicy` vs `ScopeRoot` placement
//!   across all 2! and 3! delivery permutations + snapshot round-trip + relay batch validator.
//! - Item 1b: `unique_among_siblings: true` (`required && immutable`), local refusal, concurrent
//!   offline `DuplicateSiblingKey (5)` convergence in both orders, snapshot round-trip, and relay
//!   batch validator refusal even without an active `scope_policy`.
//! - Item 1c: `protected_definitions` + `AuthoringPrivileges` across every protected action and
//!   field scope, `seed_successor_from_snapshot` carry-forward, and reapply plan op-132/cmd-19 skip.
//! - Item 1d: Tier 1 `allowed_marks`/`allowed_inlines` + unified `Plain` suggestion refusal, and
//!   Tier 2 `text_policy_overrides` local + relay enforcement with offline merge tolerance.
//! - Item 2: `allowed_capabilities` (`core.flow-block`) across all 6 official FLOW slots, refusal
//!   for non-flow definitions, refusal in all 4 official structural slots, and capability-only custom
//!   container slots (`allowed_definitions: []`).
//! - Item 3: `core.image` and `core.video` ADR-0023 Amd 1 fields (`alt`, `asset_ref`, `width`).
//! - Read Query 9 (`ReadQuery::ScopePolicy`) before and after op 132.

use std::collections::{BTreeMap, BTreeSet};

use collab_history::{
    decode_scope_policy_view, encode_host_command, ChangeRecord, HostCommand, ReadQuery,
};
use collab_snapshot::kernel::{ComponentDefinition, ComponentDefinitionKey, ComponentRegistry};
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    AnchorAssociation, AnchoredTextCommand, AtomRef, AuthoringPrivileges, BlockRef, CanonicalValue,
    ChangeId, CollabError, Command, ComponentKernelError, ComponentLifecycleState,
    ComponentPlacementOp, CreatedIdentity, DefinitionKey, DocumentId, MarkBoundaryMode, MarkValue,
    Operation, PinnedDefinitionKey, PlacementAction, PlacementConflictReason, PlacementTarget,
    ProtectedAction, ProtectedDefinitionRule, ScopeId, ScopePolicyV1, ScopeRootLeading,
    ScopeRootLeadingEntry, ScopeRootPolicy, TextAnchor, TextMarkSpan, TextPolicyOverride,
    TransactionMetadata,
};

use super::actor;
use crate::{
    plan_refused_changes_reapplication, plan_refused_commands_reapplication,
    seed_successor_from_snapshot, DocumentRuntime, ScopePolicyBatchReport, ScopePolicyRefusal,
    Snapshot,
};

fn doc_id(byte: u8) -> DocumentId {
    DocumentId::from_bytes([byte; 16])
}

fn scope_id(byte: u8) -> ScopeId {
    ScopeId::from_bytes([byte; 16])
}

fn def_key(type_id: &str) -> DefinitionKey {
    DefinitionKey {
        type_id: type_id.into(),
        schema_version: 1,
    }
}

fn official_pinned(type_id: &str) -> PinnedDefinitionKey {
    let key = ComponentDefinitionKey {
        type_id: type_id.to_owned(),
        schema_version: 1,
    };
    let hash = ComponentRegistry::official()
        .definition(&key)
        .expect("official definition")
        .hash();
    PinnedDefinitionKey {
        type_id: type_id.to_owned(),
        schema_version: 1,
        definition_hash: hash,
    }
}

fn cv_str(s: &str) -> CanonicalValue {
    CanonicalValue::Text(s.to_owned())
}

fn cv_int(n: i128) -> CanonicalValue {
    CanonicalValue::Int(n)
}

fn cv_bool(b: bool) -> CanonicalValue {
    CanonicalValue::Bool(b)
}

fn cv_arr(items: Vec<CanonicalValue>) -> CanonicalValue {
    CanonicalValue::Array(items)
}

fn cv_map(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
    let mut mapped: Vec<(CanonicalValue, CanonicalValue)> = entries
        .into_iter()
        .map(|(k, v)| (CanonicalValue::Text(k.to_owned()), v))
        .collect();
    mapped.sort_by(|(a, _), (b, _)| {
        let (CanonicalValue::Text(ak), CanonicalValue::Text(bk)) = (a, b) else {
            unreachable!()
        };
        ak.len().cmp(&bk.len()).then_with(|| ak.cmp(bk))
    });
    CanonicalValue::Map(mapped)
}

fn manifest_pinned(manifest: &CanonicalValue) -> PinnedDefinitionKey {
    let def = ComponentDefinition::from_manifest(manifest.clone()).unwrap();
    PinnedDefinitionKey {
        type_id: def.key().type_id.clone(),
        schema_version: def.key().schema_version,
        definition_hash: def.hash(),
    }
}

fn section_manifest() -> CanonicalValue {
    cv_map(vec![
        ("manifest_format", cv_int(1)),
        ("type_id", cv_str("com.irrumpe.section")),
        ("schema_version", cv_int(1)),
        ("state_profile", cv_str("core.generic.v1")),
        ("capabilities", cv_arr(vec![])),
        (
            "fields",
            cv_map(vec![
                (
                    "section_key",
                    cv_map(vec![
                        ("kind", cv_str("profile_state")),
                        ("state_class", cv_str("replicated")),
                        (
                            "value_schema",
                            cv_map(vec![("type", cv_str("text")), ("max_bytes", cv_int(64))]),
                        ),
                        ("required", cv_bool(true)),
                        ("immutable", cv_bool(true)),
                        ("unique_among_siblings", cv_bool(true)),
                    ]),
                ),
                (
                    "title",
                    cv_map(vec![
                        ("kind", cv_str("profile_state")),
                        ("state_class", cv_str("replicated")),
                        (
                            "value_schema",
                            cv_map(vec![("type", cv_str("text")), ("max_bytes", cv_int(128))]),
                        ),
                        ("required", cv_bool(false)),
                        ("immutable", cv_bool(false)),
                    ]),
                ),
                (
                    "notes",
                    cv_map(vec![
                        ("kind", cv_str("profile_state")),
                        ("state_class", cv_str("replicated")),
                        (
                            "value_schema",
                            cv_map(vec![("type", cv_str("text")), ("max_bytes", cv_int(128))]),
                        ),
                        ("required", cv_bool(false)),
                        ("immutable", cv_bool(false)),
                    ]),
                ),
            ]),
        ),
        (
            "slots",
            cv_map(vec![(
                "body",
                cv_map(vec![
                    ("allowed_definitions", cv_arr(vec![])),
                    (
                        "allowed_capabilities",
                        cv_arr(vec![cv_str("core.flow-block")]),
                    ),
                    ("min", cv_int(0)),
                    ("max", CanonicalValue::Null),
                ]),
            )]),
        ),
        ("commands", cv_arr(vec![])),
        ("anchors", cv_arr(vec![])),
        ("migration_policy", cv_str("explicit_only")),
    ])
}

fn flow_card_manifest() -> CanonicalValue {
    cv_map(vec![
        ("manifest_format", cv_int(1)),
        ("type_id", cv_str("com.irrumpe.callout-card")),
        ("schema_version", cv_int(1)),
        ("state_profile", cv_str("core.generic.v1")),
        ("capabilities", cv_arr(vec![cv_str("core.flow-block")])),
        (
            "fields",
            cv_map(vec![(
                "content",
                cv_map(vec![
                    ("kind", cv_str("owned_resource")),
                    ("state_class", cv_str("replicated")),
                    ("required", cv_bool(true)),
                    ("primitive", cv_str("RText")),
                    ("text_policy", cv_str("rich")),
                    (
                        "allowed_marks",
                        cv_arr(vec![cv_str("core.bold"), cv_str("core.italic")]),
                    ),
                    ("allowed_inlines", cv_arr(vec![cv_str("core.mention")])),
                ]),
            )]),
        ),
        ("slots", cv_map(vec![])),
        ("commands", cv_arr(vec![])),
        ("anchors", cv_arr(vec![])),
        ("migration_policy", cv_str("explicit_only")),
    ])
}

fn commit_one(rt: &mut DocumentRuntime, cmd: Command) -> collab_types::Result<crate::CommitResult> {
    rt.transact(TransactionMetadata::default(), &[cmd])
}

fn record_of(res: &crate::CommitResult) -> ChangeRecord {
    ChangeRecord::decode(&res.outbound_change).unwrap()
}

fn heads_of(rt: &DocumentRuntime) -> Vec<ChangeId> {
    rt.current_snapshot()
        .version()
        .heads
        .iter()
        .copied()
        .collect()
}

fn register_manifest(rt: &mut DocumentRuntime, manifest: &CanonicalValue) -> ChangeRecord {
    let res = commit_one(
        rt,
        Command::AppendRegistryDefinitions {
            definitions: vec![manifest.clone()],
        },
    )
    .unwrap();
    record_of(&res)
}

fn created_component(created: &[CreatedIdentity]) -> collab_types::ComponentId {
    created
        .iter()
        .find_map(|id| match id {
            CreatedIdentity::Component(cid) => Some(*cid),
            _ => None,
        })
        .expect("expected created component")
}

fn create_and_attach_root(
    rt: &mut DocumentRuntime,
    def: PinnedDefinitionKey,
    fields: BTreeMap<String, CanonicalValue>,
    before: BlockRef,
    after: BlockRef,
) -> collab_types::Result<(collab_types::ComponentId, ChangeRecord)> {
    let handle = rt.begin_transaction(TransactionMetadata::default())?;
    let step = match rt.execute(
        handle,
        Command::CreateComponent {
            definition: def,
            initial_fields: fields,
            references: BTreeMap::new(),
        },
    ) {
        Ok(res) => res,
        Err(err) => {
            let _ = rt.abort(handle);
            return Err(err);
        }
    };
    let comp = created_component(&step.created);
    if let Err(err) = rt.execute(
        handle,
        Command::AttachComponent {
            component_id: comp,
            target: PlacementTarget::ScopeRoot,
            before,
            after,
        },
    ) {
        let _ = rt.abort(handle);
        return Err(err);
    }
    let committed = rt.commit(handle)?;
    Ok((comp, record_of(&committed)))
}

fn commit_detached_create(
    rt: &mut DocumentRuntime,
    def: PinnedDefinitionKey,
    fields: BTreeMap<String, CanonicalValue>,
) -> (collab_types::ComponentId, ChangeRecord) {
    let res = commit_one(
        rt,
        Command::CreateComponent {
            definition: def,
            initial_fields: fields,
            references: BTreeMap::new(),
        },
    )
    .unwrap();
    (created_component(&res.created), record_of(&res))
}

fn owned_text_of(
    rt: &DocumentRuntime,
    comp: collab_types::ComponentId,
    field: &str,
) -> collab_types::TextId {
    match rt
        .component_state()
        .unwrap()
        .components()
        .get(&comp)
        .unwrap()
        .owned_resources()
        .get(field)
        .copied()
        .unwrap()
    {
        collab_snapshot::kernel::ResourceIdentity::Text(id) => id,
    }
}

fn all_permutations<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut out = Vec::new();
    for i in 0..items.len() {
        let mut rest = items.to_vec();
        let head = rest.remove(i);
        for mut tail in all_permutations(&rest) {
            let mut perm = Vec::with_capacity(items.len());
            perm.push(head.clone());
            perm.append(&mut tail);
            out.push(perm);
        }
    }
    out
}

#[test]
fn item_1a_and_addition_b_scope_root_leading_local_relay_and_permutation_convergence() {
    let doc = doc_id(0x1a);
    let scope = scope_id(0x1a);
    let section_m = section_manifest();
    let section_pin = manifest_pinned(&section_m);

    let policy = ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![def_key("com.irrumpe.section")],
            allowed_capabilities: Vec::new(),
            max: Some(8),
            leading: Some(ScopeRootLeading {
                max: 2,
                entries: vec![
                    ScopeRootLeadingEntry {
                        definition: def_key("core.heading"),
                        field_equals: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                        empty_texts: BTreeSet::new(),
                    },
                    ScopeRootLeadingEntry {
                        definition: def_key("core.paragraph"),
                        field_equals: BTreeMap::new(),
                        empty_texts: BTreeSet::from(["text".into()]),
                    },
                ],
            }),
        }),
        protected_definitions: Vec::new(),
        text_policy_overrides: Vec::new(),
    };

    // ReadQuery::ScopePolicy returns CBOR null before any op 132.
    let mut author = DocumentRuntime::new(doc, scope, actor("01010101010101010101010101010101"));
    let empty_view = author.read_query(&ReadQuery::ScopePolicy).unwrap();
    assert_eq!(empty_view, vec![0xf6]);
    assert_eq!(decode_scope_policy_view(&empty_view).unwrap(), None);

    // Non-structural actor cannot issue SetScopePolicy.
    assert!(matches!(
        commit_one(&mut author, Command::SetScopePolicy(policy.clone())),
        Err(CollabError::PermissionDenied { .. })
    ));

    // Structural actor sets scope policy and registers section.
    author.set_authoring_privileges(AuthoringPrivileges::structural());
    let c_policy =
        record_of(&commit_one(&mut author, Command::SetScopePolicy(policy.clone())).unwrap());
    let c_reg = register_manifest(&mut author, &section_m);

    // ReadQuery::ScopePolicy now returns the active ScopePolicyState.
    let active_view = author.read_query(&ReadQuery::ScopePolicy).unwrap();
    let decoded_view = decode_scope_policy_view(&active_view).unwrap().unwrap();
    assert_eq!(
        decoded_view.effective(),
        Some(&policy.clone().normalized().unwrap())
    );

    // Relay runtime mirrors committed base before testing local & relay validations.
    let mut relay = DocumentRuntime::new(doc, scope, actor("99999999999999999999999999999999"));
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(
                std::slice::from_ref(&c_policy),
                AuthoringPrivileges::standard()
            )
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::StructuralPermissionRequired {
            change_id,
            ..
        }) if change_id == c_policy.id()
    ));
    assert!(relay
        .validate_batch_against_scope_policy(
            std::slice::from_ref(&c_policy),
            AuthoringPrivileges::structural()
        )
        .unwrap()
        .is_allowed());
    relay.apply_change_record(c_policy).unwrap();
    relay.apply_change_record(c_reg).unwrap();

    // 1. Accepted in leading area: h1 (level = 1) at index 0, empty paragraph at index 1.
    let (h1_id, c_h1) = create_and_attach_root(
        &mut author,
        official_pinned("core.heading"),
        BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
        BlockRef::Start,
        BlockRef::End,
    )
    .unwrap();
    let (empty_p_id, c_empty_p) = create_and_attach_root(
        &mut author,
        official_pinned("core.paragraph"),
        BTreeMap::new(),
        BlockRef::Component(h1_id),
        BlockRef::End,
    )
    .unwrap();
    // 2. Accepted in body area: section at index 2 (>= k=2).
    let (sec1_id, c_sec1) = create_and_attach_root(
        &mut author,
        section_pin.clone(),
        BTreeMap::from([("section_key".into(), CanonicalValue::Text("intro".into()))]),
        BlockRef::Component(empty_p_id),
        BlockRef::End,
    )
    .unwrap();
    assert!(relay
        .validate_batch_against_scope_policy(
            &[c_h1.clone(), c_empty_p.clone(), c_sec1.clone()],
            AuthoringPrivileges::standard(),
        )
        .unwrap()
        .is_allowed());
    for rec in [c_h1, c_empty_p, c_sec1] {
        relay.apply_change_record(rec).unwrap();
    }

    // 3. Refused locally:
    // (a) h2 (level = 2) at root.
    assert!(create_and_attach_root(
        &mut author,
        official_pinned("core.heading"),
        BTreeMap::from([("level".into(), CanonicalValue::Int(2))]),
        BlockRef::Start,
        BlockRef::Component(h1_id),
    )
    .is_err());
    // (b) 3rd leading block exceeding leading.max = 2.
    assert!(create_and_attach_root(
        &mut author,
        official_pinned("core.heading"),
        BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
        BlockRef::Component(empty_p_id),
        BlockRef::Component(sec1_id),
    )
    .is_err());
    // (c) Changing leading h1's level from 1 -> 2 via SetField.
    assert!(commit_one(
        &mut author,
        Command::SetField {
            component_id: h1_id,
            field: "level".into(),
            key: None,
            value: MarkValue::Set(CanonicalValue::Int(2)),
        },
    )
    .is_err());
    // (d) Typing into leading empty paragraph via InsertText, AnchoredText::Insert, and InsertInline.
    let empty_p_text = owned_text_of(&author, empty_p_id, "text");
    assert!(commit_one(
        &mut author,
        Command::InsertText {
            text_id: empty_p_text,
            scalar_index: 0,
            text: "nope".into(),
        },
    )
    .is_err());
    let empty_anchor = author
        .anchor_at(empty_p_text, 0, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    assert!(commit_one(
        &mut author,
        Command::AnchoredText(Box::new(AnchoredTextCommand::Insert {
            anchor: empty_anchor,
            text: "nope".into(),
        })),
    )
    .is_err());
    assert!(commit_one(
        &mut author,
        Command::InsertInline {
            text_id: empty_p_text,
            scalar_index: 0,
            kind: InlineKind::Date,
            value: CanonicalValue::Map(vec![(
                CanonicalValue::Text("value".into()),
                CanonicalValue::Text("2026-01-01".into()),
            )]),
        },
    )
    .is_err());
    // (e) Attaching non-section body block (core.horizontal-rule) at root.
    assert!(create_and_attach_root(
        &mut author,
        official_pinned("core.horizontal-rule"),
        BTreeMap::new(),
        BlockRef::Component(sec1_id),
        BlockRef::End,
    )
    .is_err());
    // (f) Attaching a section BEFORE leading prefix (index 0 < k = 2).
    assert!(create_and_attach_root(
        &mut author,
        section_pin,
        BTreeMap::from([("section_key".into(), CanonicalValue::Text("early".into()))]),
        BlockRef::Start,
        BlockRef::Component(h1_id),
    )
    .is_err());

    // 4. Relay durability-point batch validator refuses EVERY one of those same violations!
    let relay_heads = heads_of(&relay);
    let rogue_actor = actor("02020202020202020202020202020202");
    let build_rogue = |seq: u64, ops: Vec<Operation>| -> ChangeRecord {
        let body = collab_history::ChangeBody::new(collab_history::ChangeBodyInit {
            document_id: doc,
            scope_id: scope,
            actor_id: rogue_actor,
            actor_sequence: seq,
            dependencies: relay_heads.clone(),
            transaction_id: collab_types::TransactionId::from_bytes([seq as u8; 16]),
            metadata: collab_types::ChangeMetadata::default(),
            operations: ops,
        })
        .unwrap();
        ChangeRecord::decode(&body.canonical_bytes().unwrap()).unwrap()
    };

    // Relay refuses SetField level=2 on leading h1.
    let rogue_level2 = build_rogue(
        1,
        vec![Operation::ComponentSetField(
            collab_types::ComponentSetField {
                component_id: h1_id,
                field: "level".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Int(2)),
            },
        )],
    );
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(&[rogue_level2], AuthoringPrivileges::standard())
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::PolicyViolation { code, .. })
            if code == "ScopeRootLeadingViolation"
    ));

    // Relay refuses typing into leading empty paragraph.
    let rogue_type = build_rogue(
        1,
        vec![Operation::TextInsertRun(collab_types::TextInsertRun {
            text_id: empty_p_text,
            left_origin: AtomRef::Start,
            right_origin: AtomRef::End,
            utf8: "forged".into(),
        })],
    );
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(&[rogue_type], AuthoringPrivileges::standard())
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::PolicyViolation { code, .. })
            if code == "ScopeRootLeadingViolation"
    ));

    // Relay refuses inserting inline into leading empty paragraph.
    let rogue_inline = build_rogue(
        1,
        vec![Operation::TextInsertInline(
            collab_types::TextInsertInline {
                text_id: empty_p_text,
                left_origin: AtomRef::Start,
                right_origin: AtomRef::End,
                kind: InlineKind::Date,
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("value".into()),
                    CanonicalValue::Text("2026-01-01".into()),
                )]),
            },
        )],
    );
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(&[rogue_inline], AuthoringPrivileges::standard())
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::PolicyViolation { code, .. })
            if code == "ScopeRootLeadingViolation"
    ));

    // Relay refuses attaching h2 at root.
    let op0 = collab_types::OperationId::new(rogue_actor, 1, 0).unwrap();
    let h2_derived = collab_history::component_id_for_create(op0).unwrap();
    let rogue_h2 = build_rogue(
        1,
        vec![
            Operation::ComponentCreate(collab_types::ComponentCreate {
                definition: official_pinned("core.heading"),
                initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(2))]),
                references: BTreeMap::new(),
            }),
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: h2_derived,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(h1_id),
                },
            }),
        ],
    );
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(&[rogue_h2], AuthoringPrivileges::standard())
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::PolicyViolation { .. })
    ));

    // Relay refuses attaching non-section core.horizontal-rule at root.
    let hr_derived = collab_history::component_id_for_create(op0).unwrap();
    let rogue_hr = build_rogue(
        1,
        vec![
            Operation::ComponentCreate(collab_types::ComponentCreate {
                definition: official_pinned("core.horizontal-rule"),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }),
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: hr_derived,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(sec1_id),
                    after: BlockRef::End,
                },
            }),
        ],
    );
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(&[rogue_hr], AuthoringPrivileges::standard())
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::PolicyViolation { code, .. })
            if code == "SlotConstraintViolation" || code == "ScopeRootLeadingViolation"
    ));

    // 5. Multi-replica permutation convergence (3! = 6 delivery orders!):
    //    - Actor A: SetScopePolicy allowing only core.paragraph at root.
    //    - Actor B: SetScopePolicy allowing only core.horizontal-rule at root.
    //    - Actor C: Creates & attaches a core.paragraph AND a core.horizontal-rule at ScopeRoot.
    //    Because Actor A < Actor B in OperationId order, A's policy MUST win in ALL 6 permutations,
    //    triggering deterministic PlacementReducer::rereduce so paragraph attaches and hr skips!
    let p_doc = doc_id(0x1b);
    let p_scope = scope_id(0x1b);
    let mut ra = DocumentRuntime::new(p_doc, p_scope, actor("01000000000000000000000000000000"));
    ra.set_authoring_privileges(AuthoringPrivileges::structural());
    let policy_a = ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![def_key("core.paragraph")],
            allowed_capabilities: Vec::new(),
            max: None,
            leading: None,
        }),
        protected_definitions: Vec::new(),
        text_policy_overrides: Vec::new(),
    };
    let rec_a = record_of(&commit_one(&mut ra, Command::SetScopePolicy(policy_a.clone())).unwrap());

    let mut rb = DocumentRuntime::new(p_doc, p_scope, actor("02000000000000000000000000000000"));
    rb.set_authoring_privileges(AuthoringPrivileges::structural());
    let policy_b = ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![def_key("core.horizontal-rule")],
            allowed_capabilities: Vec::new(),
            max: None,
            leading: None,
        }),
        protected_definitions: Vec::new(),
        text_policy_overrides: Vec::new(),
    };
    let rec_b = record_of(&commit_one(&mut rb, Command::SetScopePolicy(policy_b)).unwrap());

    let mut rc = DocumentRuntime::new(p_doc, p_scope, actor("03000000000000000000000000000000"));
    let (p_id, rec_c1) = create_and_attach_root(
        &mut rc,
        official_pinned("core.paragraph"),
        BTreeMap::new(),
        BlockRef::Start,
        BlockRef::End,
    )
    .unwrap();
    let (hr_id, rec_c2) = create_and_attach_root(
        &mut rc,
        official_pinned("core.horizontal-rule"),
        BTreeMap::new(),
        BlockRef::Component(p_id),
        BlockRef::End,
    )
    .unwrap();

    // All 6 permutations of [rec_a, rec_b, (rec_c1, rec_c2)] must converge bit-for-bit!
    let streams = vec![vec![rec_a], vec![rec_b], vec![rec_c1, rec_c2]];
    let mut reference_hash = None;
    let mut reference_snapshot_bytes = None;
    let mut reference_policy_view = None;
    for perm in all_permutations(&streams) {
        let mut replica =
            DocumentRuntime::new(p_doc, p_scope, actor("ff000000000000000000000000000000"));
        for batch in perm {
            for rec in batch {
                replica.apply_change_record(rec).unwrap();
            }
        }
        assert_eq!(replica.effective_scope_policy(), Some(&policy_a));
        assert_eq!(replica.scope_policy().entries.len(), 2);
        let state = replica.component_state().unwrap();
        assert!(matches!(
            state.lifecycles().get(&p_id),
            Some(ComponentLifecycleState::Attached {
                target: PlacementTarget::ScopeRoot,
                index: 0,
            })
        ));
        assert_eq!(
            state.lifecycles().get(&hr_id),
            Some(&ComponentLifecycleState::Detached)
        );
        assert!(state
            .placement_diagnostics()
            .iter()
            .any(|d| d.component_id == hr_id
                && d.reason == PlacementConflictReason::SlotConstraintViolation));

        let snap = replica.current_snapshot();
        let state_hash = snap.state_hash().unwrap();
        let blob = snap.snapshot_blob_bytes().unwrap();
        let decoded = Snapshot::decode_canonical(&blob).unwrap();
        assert_eq!(decoded.state_hash().unwrap(), state_hash);
        let restored =
            DocumentRuntime::from_snapshot(decoded, actor("ee000000000000000000000000000000"))
                .unwrap();
        assert_eq!(restored.effective_scope_policy(), Some(&policy_a));
        assert_eq!(
            restored.current_snapshot().state_hash().unwrap(),
            state_hash
        );

        let view = replica.read_query(&ReadQuery::ScopePolicy).unwrap();
        match &reference_hash {
            None => {
                reference_hash = Some(state_hash);
                reference_snapshot_bytes = Some(blob);
                reference_policy_view = Some(view);
            }
            Some(expected_hash) => {
                assert_eq!(&state_hash, expected_hash);
                assert_eq!(&blob, reference_snapshot_bytes.as_ref().unwrap());
                assert_eq!(&view, reference_policy_view.as_ref().unwrap());
            }
        }
    }
}

#[test]
fn item_1b_unique_among_siblings_local_concurrent_snapshot_and_relay() {
    let doc = doc_id(0x1c);
    let scope = scope_id(0x1c);
    let section_m = section_manifest();
    let section_pin = manifest_pinned(&section_m);

    // Note: NO scope_policy active — unique_among_siblings is Tier 1!
    let mut r1 = DocumentRuntime::new(doc, scope, actor("01010101010101010101010101010101"));
    let mut r2 = DocumentRuntime::new(doc, scope, actor("02020202020202020202020202020202"));
    let c_reg = register_manifest(&mut r1, &section_m);
    r2.apply_change_record(c_reg.clone()).unwrap();

    let (s1, c_s1) = create_and_attach_root(
        &mut r1,
        section_pin.clone(),
        BTreeMap::from([("section_key".into(), CanonicalValue::Text("hero".into()))]),
        BlockRef::Start,
        BlockRef::End,
    )
    .unwrap();

    // Local duplicate key at ScopeRoot is refused immediately!
    assert_eq!(
        create_and_attach_root(
            &mut r1,
            section_pin.clone(),
            BTreeMap::from([("section_key".into(), CanonicalValue::Text("hero".into()))]),
            BlockRef::Component(s1),
            BlockRef::End,
        )
        .unwrap_err(),
        CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)
    );

    // Moving the already-attached component within the same parent does NOT self-collide.
    let (s_other, _c_s_other) = create_and_attach_root(
        &mut r1,
        section_pin.clone(),
        BTreeMap::from([("section_key".into(), CanonicalValue::Text("faq".into()))]),
        BlockRef::Component(s1),
        BlockRef::End,
    )
    .unwrap();
    commit_one(
        &mut r1,
        Command::MoveComponent {
            component_id: s1,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(s_other),
            after: BlockRef::End,
        },
    )
    .unwrap();

    // Concurrent offline replicas both attach a section with section_key == "hero"!
    let (s2, c_s2) = create_and_attach_root(
        &mut r2,
        section_pin,
        BTreeMap::from([("section_key".into(), CanonicalValue::Text("hero".into()))]),
        BlockRef::Start,
        BlockRef::End,
    )
    .unwrap();

    // Relay batch validator refuses c_s2 on top of [c_reg, c_s1] with DuplicateSiblingKey
    // EVEN WITH NO SCOPE POLICY!
    let mut relay = DocumentRuntime::new(doc, scope, actor("99999999999999999999999999999999"));
    relay.apply_change_record(c_reg.clone()).unwrap();
    relay.apply_change_record(c_s1.clone()).unwrap();
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(
                std::slice::from_ref(&c_s2),
                AuthoringPrivileges::standard(),
            )
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::PolicyViolation { code, .. })
            if code == "DuplicateSiblingKey"
    ));

    // Both delivery orders converge bit-for-bit with DuplicateSiblingKey (5) on s2 (actor 2 > actor 1)
    // and survive Snapshot round-trip!
    let mut a_then_b = DocumentRuntime::new(doc, scope, actor("0a000000000000000000000000000000"));
    a_then_b.apply_change_record(c_reg.clone()).unwrap();
    a_then_b.apply_change_record(c_s1.clone()).unwrap();
    a_then_b.apply_change_record(c_s2.clone()).unwrap();

    let mut b_then_a = DocumentRuntime::new(doc, scope, actor("0b000000000000000000000000000000"));
    b_then_a.apply_change_record(c_reg).unwrap();
    b_then_a.apply_change_record(c_s2).unwrap();
    b_then_a.apply_change_record(c_s1).unwrap();

    let snap_ab = a_then_b.current_snapshot();
    let snap_ba = b_then_a.current_snapshot();
    assert_eq!(snap_ab.state_hash().unwrap(), snap_ba.state_hash().unwrap());
    let state_ab = a_then_b.component_state().unwrap();
    assert!(matches!(
        state_ab.lifecycles().get(&s1),
        Some(ComponentLifecycleState::Attached {
            target: PlacementTarget::ScopeRoot,
            ..
        })
    ));
    assert_eq!(
        state_ab.lifecycles().get(&s2),
        Some(&ComponentLifecycleState::Detached)
    );
    assert!(state_ab
        .placement_diagnostics()
        .iter()
        .any(|d| d.component_id == s2 && d.reason == PlacementConflictReason::DuplicateSiblingKey));

    let blob = snap_ab.snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    assert_eq!(decoded.state_hash().unwrap(), snap_ab.state_hash().unwrap());
}

#[test]
fn item_1c_protected_definitions_authoring_privileges_and_successor_carry_forward() {
    let doc = doc_id(0x1d);
    let scope = scope_id(0x1d);
    let section_m = section_manifest();
    let section_pin = manifest_pinned(&section_m);

    let policy = ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![def_key("com.irrumpe.section")],
            allowed_capabilities: Vec::new(),
            max: Some(16),
            leading: None,
        }),
        protected_definitions: vec![ProtectedDefinitionRule {
            definition: def_key("com.irrumpe.section"),
            protected_actions: BTreeSet::from([
                ProtectedAction::Create,
                ProtectedAction::Attach,
                ProtectedAction::Move,
                ProtectedAction::Detach,
                ProtectedAction::Tombstone,
                ProtectedAction::Restore,
            ]),
            protected_fields: BTreeSet::from(["title".into()]),
        }],
        text_policy_overrides: Vec::new(),
    };

    let mut admin = DocumentRuntime::new(doc, scope, actor("01010101010101010101010101010101"));
    admin.set_authoring_privileges(AuthoringPrivileges::structural());
    let c_policy =
        record_of(&commit_one(&mut admin, Command::SetScopePolicy(policy.clone())).unwrap());
    let c_reg = register_manifest(&mut admin, &section_m);
    let (sec_id, c_sec) = create_and_attach_root(
        &mut admin,
        section_pin.clone(),
        BTreeMap::from([
            ("section_key".into(), CanonicalValue::Text("hero".into())),
            ("title".into(), CanonicalValue::Text("Hero".into())),
        ]),
        BlockRef::Start,
        BlockRef::End,
    )
    .unwrap();

    // Conflicting second op 132 is refused locally even with structural privilege, and by relay!
    assert!(commit_one(&mut admin, Command::SetScopePolicy(policy.clone())).is_err());

    let mut relay = DocumentRuntime::new(doc, scope, actor("99999999999999999999999999999999"));
    for rec in [c_policy.clone(), c_reg, c_sec] {
        relay.apply_change_record(rec).unwrap();
    }
    let conflict_132 = {
        let body = collab_history::ChangeBody::new(collab_history::ChangeBodyInit {
            document_id: doc,
            scope_id: scope,
            actor_id: actor("02020202020202020202020202020202"),
            actor_sequence: 1,
            dependencies: heads_of(&relay),
            transaction_id: collab_types::TransactionId::from_bytes([7; 16]),
            metadata: collab_types::ChangeMetadata::default(),
            operations: vec![Operation::ScopePolicySet(policy.clone())],
        })
        .unwrap();
        ChangeRecord::decode(&body.canonical_bytes().unwrap()).unwrap()
    };
    // Structural check takes precedence over ConflictingScopePolicy when structural == false!
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(
                std::slice::from_ref(&conflict_132),
                AuthoringPrivileges::standard(),
            )
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::StructuralPermissionRequired { .. })
    ));
    // With structural == true, conflicting op 132 reports ConflictingScopePolicy!
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(
                &[conflict_132],
                AuthoringPrivileges::structural(),
            )
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::PolicyViolation { code, .. })
            if code == "ConflictingScopePolicy"
    ));

    // Standard user (structural == false) is blocked from protected actions & protected field,
    // but ALLOWED to edit unprotected field `notes`!
    let mut editor = DocumentRuntime::from_snapshot(
        admin.current_snapshot().validate().unwrap(),
        actor("03030303030303030303030303030303"),
    )
    .unwrap();
    assert_eq!(
        editor.authoring_privileges(),
        AuthoringPrivileges::standard()
    );

    assert!(matches!(
        commit_one(
            &mut editor,
            Command::CreateComponent {
                definition: section_pin,
                initial_fields: BTreeMap::from([(
                    "section_key".into(),
                    CanonicalValue::Text("new".into()),
                )]),
                references: BTreeMap::new(),
            },
        ),
        Err(CollabError::PermissionDenied { .. })
    ));
    assert!(matches!(
        commit_one(
            &mut editor,
            Command::MoveComponent {
                component_id: sec_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        ),
        Err(CollabError::PermissionDenied { .. })
    ));
    assert!(matches!(
        commit_one(
            &mut editor,
            Command::DetachComponent {
                component_id: sec_id,
            },
        ),
        Err(CollabError::PermissionDenied { .. })
    ));
    assert!(matches!(
        commit_one(
            &mut editor,
            Command::TombstoneComponent {
                component_id: sec_id,
            },
        ),
        Err(CollabError::PermissionDenied { .. })
    ));
    assert!(matches!(
        commit_one(
            &mut editor,
            Command::SetField {
                component_id: sec_id,
                field: "title".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("Hijacked".into())),
            },
        ),
        Err(CollabError::PermissionDenied { .. })
    ));
    // Unprotected field `notes` ALLOWED!
    let c_notes = record_of(
        &commit_one(
            &mut editor,
            Command::SetField {
                component_id: sec_id,
                field: "notes".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("Editor note".into())),
            },
        )
        .unwrap(),
    );
    assert!(relay
        .validate_batch_against_scope_policy(&[c_notes], AuthoringPrivileges::standard())
        .unwrap()
        .is_allowed());

    // Admin with structural == true can set protected field; relay distinguishes privileges!
    let c_title = record_of(
        &commit_one(
            &mut admin,
            Command::SetField {
                component_id: sec_id,
                field: "title".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("Updated Hero".into())),
            },
        )
        .unwrap(),
    );
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(
                std::slice::from_ref(&c_title),
                AuthoringPrivileges::standard(),
            )
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::StructuralPermissionRequired { .. })
    ));
    assert!(relay
        .validate_batch_against_scope_policy(
            std::slice::from_ref(&c_title),
            AuthoringPrivileges::structural()
        )
        .unwrap()
        .is_allowed());
    relay.apply_change_record(c_title).unwrap();

    // Successor seeding carries forward scope_policy + protected section into a fresh successor scope!
    let pred_snap = admin.current_snapshot();
    let succ_scope = scope_id(0x2d);
    let seeded = seed_successor_from_snapshot(
        &pred_snap,
        doc,
        succ_scope,
        actor("04040404040404040404040404040404"),
    )
    .unwrap();
    assert_eq!(
        seeded.runtime.authoring_privileges(),
        AuthoringPrivileges::standard()
    );
    assert_eq!(
        seeded.runtime.effective_scope_policy(),
        Some(&policy.clone().normalized().unwrap())
    );
    // Confirm the seeded op 132 appears BEFORE any ScopeRoot placement op 128!
    let mut seen_132 = false;
    let mut seen_root_128 = false;
    for rec in &seeded.seed_changes {
        for op in rec.body().operations() {
            match op {
                Operation::ScopePolicySet(_) => {
                    assert!(
                        !seen_root_128,
                        "op 132 must precede any ScopeRoot placement in successor seed"
                    );
                    seen_132 = true;
                }
                Operation::ComponentPlacement(p)
                    if matches!(
                        p.action,
                        PlacementAction::Attach {
                            target: PlacementTarget::ScopeRoot,
                            ..
                        }
                    ) =>
                {
                    assert!(seen_132, "op 132 must precede ScopeRoot placement");
                    seen_root_128 = true;
                }
                _ => {}
            }
        }
    }
    assert!(seen_132 && seen_root_128);

    // Reapply planning skips Operation::ScopePolicySet and Command::SetScopePolicy cleanly!
    let change_plan = plan_refused_changes_reapplication(
        &pred_snap,
        doc,
        succ_scope,
        &[c_policy.canonical_bytes().to_vec()],
    )
    .unwrap();
    assert!(
        change_plan.steps.is_empty(),
        "op 132 must never be emitted as a reapply step"
    );

    let cmd_bytes =
        encode_host_command(&HostCommand::Step(Command::SetScopePolicy(policy))).unwrap();
    let cmd_plan =
        plan_refused_commands_reapplication(&admin, doc, succ_scope, &[cmd_bytes]).unwrap();
    assert!(
        cmd_plan.steps.is_empty(),
        "Command::SetScopePolicy must never be emitted as a reapply step"
    );
}

#[test]
fn item_1d_tier1_and_tier2_text_policy_enforcement() {
    let doc = doc_id(0x1e);
    let scope = scope_id(0x1e);
    let card_m = flow_card_manifest();
    let card_pin = manifest_pinned(&card_m);

    // Tier 1: custom component allows only marks ["core.bold", "core.italic"] and inlines ["core.mention"].
    let mut rt = DocumentRuntime::new(doc, scope, actor("01010101010101010101010101010101"));
    let c_reg = register_manifest(&mut rt, &card_m);
    let (card_id, c_card) = commit_detached_create(&mut rt, card_pin, BTreeMap::new());
    let card_text = owned_text_of(&rt, card_id, "content");
    let c_text = record_of(
        &commit_one(
            &mut rt,
            Command::InsertText {
                text_id: card_text,
                scalar_index: 0,
                text: "hello".into(),
            },
        )
        .unwrap(),
    );

    // Allowed mark "core.bold" and allowed inline Mention succeed.
    commit_one(
        &mut rt,
        Command::SetMark {
            text_id: card_text,
            start_scalar: 0,
            end_scalar: 5,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Expanding,
        },
    )
    .unwrap();
    commit_one(
        &mut rt,
        Command::InsertInline {
            text_id: card_text,
            scalar_index: 5,
            kind: InlineKind::Mention,
            value: CanonicalValue::Map(vec![(
                CanonicalValue::Text("ref".into()),
                CanonicalValue::Text("user:1".into()),
            )]),
        },
    )
    .unwrap();

    // Disallowed mark "core.code" and disallowed inline Date refused locally!
    assert!(matches!(
        commit_one(
            &mut rt,
            Command::SetMark {
                text_id: card_text,
                start_scalar: 0,
                end_scalar: 5,
                key: "core.code".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Expanding,
            },
        ),
        Err(CollabError::Structural(_))
    ));
    assert!(matches!(
        commit_one(
            &mut rt,
            Command::InsertInline {
                text_id: card_text,
                scalar_index: 0,
                kind: InlineKind::Date,
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("value".into()),
                    CanonicalValue::Text("2026-01-01".into()),
                )]),
            },
        ),
        Err(CollabError::Structural(_))
    ));

    // Forged remote Tier 1 violation is refused on apply_change_record too!
    let mut remote = DocumentRuntime::new(doc, scope, actor("02020202020202020202020202020202"));
    remote.apply_change_record(c_reg).unwrap();
    remote.apply_change_record(c_card).unwrap();
    remote.apply_change_record(c_text).unwrap();
    let forged_code_mark = {
        let body = collab_history::ChangeBody::new(collab_history::ChangeBodyInit {
            document_id: doc,
            scope_id: scope,
            actor_id: actor("03030303030303030303030303030303"),
            actor_sequence: 1,
            dependencies: heads_of(&remote),
            transaction_id: collab_types::TransactionId::from_bytes([9; 16]),
            metadata: collab_types::ChangeMetadata::default(),
            operations: vec![Operation::TextMarkSpan(TextMarkSpan {
                text_id: card_text,
                start: TextAnchor {
                    text_id: card_text,
                    left: AtomRef::Start,
                    right: AtomRef::End,
                    association: AnchorAssociation::AfterConcurrent,
                },
                end: TextAnchor {
                    text_id: card_text,
                    left: AtomRef::Start,
                    right: AtomRef::End,
                    association: AnchorAssociation::BeforeConcurrent,
                },
                boundary_mode: MarkBoundaryMode::Expanding,
                explicit_start_association: None,
                explicit_end_association: None,
                key: "core.code".into(),
                value: MarkValue::Set(CanonicalValue::Bool(true)),
            })],
        })
        .unwrap();
        ChangeRecord::decode(&body.canonical_bytes().unwrap()).unwrap()
    };
    assert!(remote.apply_change_record(forged_code_mark).is_err());

    // Tier 2: text_policy_overrides restricts official core.paragraph.text to core.bold only, no inlines!
    let doc2 = doc_id(0x1f);
    let scope2 = scope_id(0x1f);
    let override_policy = ScopePolicyV1 {
        scope_root: None,
        protected_definitions: Vec::new(),
        text_policy_overrides: vec![TextPolicyOverride {
            definition: def_key("core.paragraph"),
            field: "text".into(),
            allowed_marks: Some(BTreeSet::from(["core.bold".into()])),
            allowed_inlines: Some(BTreeSet::new()),
        }],
    };
    let mut r_policy =
        DocumentRuntime::new(doc2, scope2, actor("01010101010101010101010101010101"));
    r_policy.set_authoring_privileges(AuthoringPrivileges::structural());
    let c_pol =
        record_of(&commit_one(&mut r_policy, Command::SetScopePolicy(override_policy)).unwrap());
    let (p_id, c_p) = create_and_attach_root(
        &mut r_policy,
        official_pinned("core.paragraph"),
        BTreeMap::new(),
        BlockRef::Start,
        BlockRef::End,
    )
    .unwrap();
    let p_text = owned_text_of(&r_policy, p_id, "text");
    let c_pt = record_of(
        &commit_one(
            &mut r_policy,
            Command::InsertText {
                text_id: p_text,
                scalar_index: 0,
                text: "hello".into(),
            },
        )
        .unwrap(),
    );

    // Allowed mark "core.bold" succeeds locally.
    commit_one(
        &mut r_policy,
        Command::SetMark {
            text_id: p_text,
            start_scalar: 0,
            end_scalar: 5,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Expanding,
        },
    )
    .unwrap();
    // Disallowed mark "core.italic" and any inline refused locally!
    assert!(matches!(
        commit_one(
            &mut r_policy,
            Command::SetMark {
                text_id: p_text,
                start_scalar: 0,
                end_scalar: 5,
                key: "core.italic".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Expanding,
            },
        ),
        Err(CollabError::Structural(_))
    ));
    assert!(matches!(
        commit_one(
            &mut r_policy,
            Command::InsertInline {
                text_id: p_text,
                scalar_index: 0,
                kind: InlineKind::Mention,
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("ref".into()),
                    CanonicalValue::Text("u:1".into()),
                )]),
            },
        ),
        Err(CollabError::Structural(_))
    ));

    // Relay refuses forged core.italic mark on core.paragraph with TextPolicyOverrideViolation,
    // while apply_change_record STILL admits offline-replicated core.italic (soft Tier 2 merge boundary)!
    let mut relay = DocumentRuntime::new(doc2, scope2, actor("99999999999999999999999999999999"));
    for rec in [c_pol, c_p, c_pt] {
        relay.apply_change_record(rec).unwrap();
    }
    let offline_italic = {
        let body = collab_history::ChangeBody::new(collab_history::ChangeBodyInit {
            document_id: doc2,
            scope_id: scope2,
            actor_id: actor("02020202020202020202020202020202"),
            actor_sequence: 1,
            dependencies: heads_of(&relay),
            transaction_id: collab_types::TransactionId::from_bytes([11; 16]),
            metadata: collab_types::ChangeMetadata::default(),
            operations: vec![Operation::TextMarkSpan(TextMarkSpan {
                text_id: p_text,
                start: TextAnchor {
                    text_id: p_text,
                    left: AtomRef::Start,
                    right: AtomRef::End,
                    association: AnchorAssociation::AfterConcurrent,
                },
                end: TextAnchor {
                    text_id: p_text,
                    left: AtomRef::Start,
                    right: AtomRef::End,
                    association: AnchorAssociation::BeforeConcurrent,
                },
                boundary_mode: MarkBoundaryMode::Expanding,
                explicit_start_association: None,
                explicit_end_association: None,
                key: "core.italic".into(),
                value: MarkValue::Set(CanonicalValue::Bool(true)),
            })],
        })
        .unwrap();
        ChangeRecord::decode(&body.canonical_bytes().unwrap()).unwrap()
    };
    assert!(matches!(
        relay
            .validate_batch_against_scope_policy(
                std::slice::from_ref(&offline_italic),
                AuthoringPrivileges::standard(),
            )
            .unwrap(),
        ScopePolicyBatchReport::Refused(ScopePolicyRefusal::PolicyViolation { code, .. })
            if code == "TextPolicyOverrideViolation"
    ));
    // Soft merge boundary: offline apply_change_record admits it cleanly!
    relay.apply_change_record(offline_italic).unwrap();
}

#[test]
fn item_2_allowed_capabilities_across_all_6_flow_slots_4_structural_slots_and_custom_container() {
    let doc = doc_id(0x20);
    let scope = scope_id(0x20);
    let flow_m = flow_card_manifest();
    let flow_pin = manifest_pinned(&flow_m);
    let non_flow_m = section_manifest();
    let non_flow_pin = manifest_pinned(&non_flow_m);

    let mut rt = DocumentRuntime::new(doc, scope, actor("01010101010101010101010101010101"));
    register_manifest(&mut rt, &flow_m);
    register_manifest(&mut rt, &non_flow_m);

    // Create and attach all 6 official FLOW parents + table/column-group structural parents!
    let (blockquote_id, _) = create_and_attach_root(
        &mut rt,
        official_pinned("core.blockquote"),
        BTreeMap::new(),
        BlockRef::Start,
        BlockRef::End,
    )
    .unwrap();
    let (callout_id, _) = create_and_attach_root(
        &mut rt,
        official_pinned("core.callout"),
        BTreeMap::new(),
        BlockRef::Component(blockquote_id),
        BlockRef::End,
    )
    .unwrap();
    let (column_group_id, _) = create_and_attach_root(
        &mut rt,
        official_pinned("core.column-group"),
        BTreeMap::new(),
        BlockRef::Component(callout_id),
        BlockRef::End,
    )
    .unwrap();
    let (column_id, _) =
        commit_detached_create(&mut rt, official_pinned("core.column"), BTreeMap::new());
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: column_id,
            target: PlacementTarget::ComponentSlot {
                parent: column_group_id,
                slot: "columns".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    let (details_id, _) = create_and_attach_root(
        &mut rt,
        official_pinned("core.details"),
        BTreeMap::new(),
        BlockRef::Component(column_group_id),
        BlockRef::End,
    )
    .unwrap();
    let (footnote_id, _) = create_and_attach_root(
        &mut rt,
        official_pinned("core.footnote-definition"),
        BTreeMap::from([("identifier".into(), CanonicalValue::Text("fn1".into()))]),
        BlockRef::Component(details_id),
        BlockRef::End,
    )
    .unwrap();
    let (table_id, _) = create_and_attach_root(
        &mut rt,
        official_pinned("core.table"),
        BTreeMap::new(),
        BlockRef::Component(footnote_id),
        BlockRef::End,
    )
    .unwrap();
    let (table_col_id, _) = commit_detached_create(
        &mut rt,
        official_pinned("core.table-column"),
        BTreeMap::new(),
    );
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: table_col_id,
            target: PlacementTarget::ComponentSlot {
                parent: table_id,
                slot: "columns".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    let (table_row_id, _) =
        commit_detached_create(&mut rt, official_pinned("core.table-row"), BTreeMap::new());
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: table_row_id,
            target: PlacementTarget::ComponentSlot {
                parent: table_id,
                slot: "rows".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    let cell_slot = format!("cell:{}", table_col_id.to_hex());

    // 1. Custom `core.flow-block` attaches into ALL 6 official FLOW slots; non-flow refused in all 6!
    let flow_targets = [
        ("core.blockquote.content", blockquote_id, "content"),
        ("core.callout.content", callout_id, "content"),
        ("core.column.content", column_id, "content"),
        ("core.details.content", details_id, "content"),
        ("core.footnote-definition.content", footnote_id, "content"),
        ("core.table-row.cell", table_row_id, cell_slot.as_str()),
    ];
    for (label, parent, slot) in flow_targets {
        let (flow_child, _) = commit_detached_create(&mut rt, flow_pin.clone(), BTreeMap::new());
        commit_one(
            &mut rt,
            Command::AttachComponent {
                component_id: flow_child,
                target: PlacementTarget::ComponentSlot {
                    parent,
                    slot: slot.into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        )
        .unwrap_or_else(|e| panic!("flow-block must attach into {label}: {e:?}"));

        let (non_flow_child, _) = commit_detached_create(
            &mut rt,
            non_flow_pin.clone(),
            BTreeMap::from([(
                "section_key".into(),
                CanonicalValue::Text(format!("k-{label}")),
            )]),
        );
        assert_eq!(
            commit_one(
                &mut rt,
                Command::AttachComponent {
                    component_id: non_flow_child,
                    target: PlacementTarget::ComponentSlot {
                        parent,
                        slot: slot.into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            )
            .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement),
            "non-flow component must be refused in {label}"
        );
    }

    // 2. Custom `core.flow-block` STILL refused in ALL 4 official structural slots!
    let structural_targets = [
        ("core.details.summary", details_id, "summary"),
        ("core.column-group.columns", column_group_id, "columns"),
        ("core.table.columns", table_id, "columns"),
        ("core.table.rows", table_id, "rows"),
    ];
    for (label, parent, slot) in structural_targets {
        let (flow_child, _) = commit_detached_create(&mut rt, flow_pin.clone(), BTreeMap::new());
        assert_eq!(
            commit_one(
                &mut rt,
                Command::AttachComponent {
                    component_id: flow_child,
                    target: PlacementTarget::ComponentSlot {
                        parent,
                        slot: slot.into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            )
            .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement),
            "flow-block must remain refused in structural slot {label}"
        );
    }

    // 3. Custom container (`com.irrumpe.section.body`) with `allowed_definitions: []` +
    //    `allowed_capabilities: ["core.flow-block"]` accepts official core.paragraph AND custom
    //    flow-block, and rejects non-flow!
    let (section_id, _) = create_and_attach_root(
        &mut rt,
        non_flow_pin.clone(),
        BTreeMap::from([(
            "section_key".into(),
            CanonicalValue::Text("cap-host".into()),
        )]),
        BlockRef::Component(table_id),
        BlockRef::End,
    )
    .unwrap();
    let (p_child, _) =
        commit_detached_create(&mut rt, official_pinned("core.paragraph"), BTreeMap::new());
    let (custom_flow, _) = commit_detached_create(&mut rt, flow_pin, BTreeMap::new());
    let (nested_section, _) = commit_detached_create(
        &mut rt,
        non_flow_pin,
        BTreeMap::from([("section_key".into(), CanonicalValue::Text("nested".into()))]),
    );
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: p_child,
            target: PlacementTarget::ComponentSlot {
                parent: section_id,
                slot: "body".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: custom_flow,
            target: PlacementTarget::ComponentSlot {
                parent: section_id,
                slot: "body".into(),
            },
            before: BlockRef::Component(p_child),
            after: BlockRef::End,
        },
    )
    .unwrap();
    assert_eq!(
        commit_one(
            &mut rt,
            Command::AttachComponent {
                component_id: nested_section,
                target: PlacementTarget::ComponentSlot {
                    parent: section_id,
                    slot: "body".into(),
                },
                before: BlockRef::Component(custom_flow),
                after: BlockRef::End,
            },
        )
        .unwrap_err(),
        CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)
    );

    // Survives snapshot round-trip cleanly!
    let snap = rt.current_snapshot();
    let blob = snap.snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    assert_eq!(decoded.state_hash().unwrap(), snap.state_hash().unwrap());
}

#[test]
fn item_3_image_and_video_accept_alt_asset_ref_width_and_reject_invalid_width() {
    let doc = doc_id(0x21);
    let scope = scope_id(0x21);
    let mut rt = DocumentRuntime::new(doc, scope, actor("01010101010101010101010101010101"));

    for type_id in ["core.image", "core.video"] {
        let pin = official_pinned(type_id);

        // Valid: alt = "" (empty string allowed), asset_ref, width = "480".
        let (comp_id, _) = commit_detached_create(
            &mut rt,
            pin,
            BTreeMap::from([
                ("alt".into(), CanonicalValue::Text(String::new())),
                (
                    "asset_ref".into(),
                    CanonicalValue::Text("asset://media/hero-1".into()),
                ),
                ("width".into(), CanonicalValue::Text("480".into())),
            ]),
        );

        // Valid: width = "50%" and non-empty alt.
        commit_one(
            &mut rt,
            Command::SetField {
                component_id: comp_id,
                field: "width".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("50%".into())),
            },
        )
        .unwrap();
        commit_one(
            &mut rt,
            Command::SetField {
                component_id: comp_id,
                field: "alt".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("Accessible caption".into())),
            },
        )
        .unwrap();

        // Invalid widths must be rejected: "0", "-5%", "5.0%", "abc%", "50%%", "".
        for bad_width in ["0", "-5%", "5.0%", "abc%", "50%%", ""] {
            assert!(
                commit_one(
                    &mut rt,
                    Command::SetField {
                        component_id: comp_id,
                        field: "width".into(),
                        key: None,
                        value: MarkValue::Set(CanonicalValue::Text(bad_width.into())),
                    },
                )
                .is_err(),
                "{type_id} must reject invalid width {bad_width:?}"
            );
        }
    }

    // Verify all 6 official FLOW slots advertise `core.flow-block` in the official registry!
    let official = ComponentRegistry::official();
    for (type_id, slot_name) in [
        ("core.blockquote", "content"),
        ("core.callout", "content"),
        ("core.column", "content"),
        ("core.details", "content"),
        ("core.footnote-definition", "content"),
    ] {
        let def = official.definition(&def_key(type_id)).unwrap();
        assert!(
            def.slots()[slot_name]
                .allowed_capabilities
                .contains("core.flow-block"),
            "{type_id}.{slot_name} must allow core.flow-block"
        );
    }
    let row_def = official.definition(&def_key("core.table-row")).unwrap();
    assert!(
        row_def
            .family_of("cell:01010101010101010101010101010101")
            .unwrap()
            .0
            .allowed_capabilities
            .contains("core.flow-block"),
        "core.table-row.cell must allow core.flow-block"
    );
}

#[test]
fn duplicate_sibling_key_precedence_matches_python_oracle() {
    use collab_history::{ChangeBody, ChangeBodyInit};
    use collab_types::{ChangeMetadata, TransactionId};

    let item_manifest = cv_map(vec![
        ("manifest_format", cv_int(1)),
        ("type_id", cv_str("com.example.item")),
        ("schema_version", cv_int(1)),
        ("state_profile", cv_str("core.generic.v1")),
        ("capabilities", cv_arr(vec![])),
        (
            "fields",
            cv_map(vec![(
                "k",
                cv_map(vec![
                    ("kind", cv_str("profile_state")),
                    ("state_class", cv_str("replicated")),
                    ("required", cv_bool(true)),
                    ("immutable", cv_bool(true)),
                    ("unique_among_siblings", cv_bool(true)),
                    ("value_schema", cv_map(vec![("type", cv_str("text"))])),
                ]),
            )]),
        ),
        ("slots", cv_map(vec![])),
        ("commands", cv_arr(vec![])),
        ("anchors", cv_arr(vec![])),
        ("root_placeable", cv_bool(false)),
        ("migration_policy", cv_str("explicit_only")),
    ]);
    let box_min_manifest = cv_map(vec![
        ("manifest_format", cv_int(1)),
        ("type_id", cv_str("com.example.box-min")),
        ("schema_version", cv_int(1)),
        ("state_profile", cv_str("core.generic.v1")),
        ("capabilities", cv_arr(vec![])),
        ("fields", cv_map(vec![])),
        (
            "slots",
            cv_map(vec![(
                "items",
                cv_map(vec![
                    (
                        "allowed_definitions",
                        cv_arr(vec![cv_map(vec![
                            ("type_id", cv_str("com.example.item")),
                            ("schema_version", cv_int(1)),
                        ])]),
                    ),
                    ("min", cv_int(1)),
                    ("max", CanonicalValue::Null),
                ]),
            )]),
        ),
        ("commands", cv_arr(vec![])),
        ("anchors", cv_arr(vec![])),
        ("migration_policy", cv_str("explicit_only")),
    ]);
    let box_full_manifest = cv_map(vec![
        ("manifest_format", cv_int(1)),
        ("type_id", cv_str("com.example.box-full")),
        ("schema_version", cv_int(1)),
        ("state_profile", cv_str("core.generic.v1")),
        ("capabilities", cv_arr(vec![])),
        ("fields", cv_map(vec![])),
        (
            "slots",
            cv_map(vec![(
                "items",
                cv_map(vec![
                    (
                        "allowed_definitions",
                        cv_arr(vec![cv_map(vec![
                            ("type_id", cv_str("com.example.item")),
                            ("schema_version", cv_int(1)),
                        ])]),
                    ),
                    ("min", cv_int(0)),
                    ("max", cv_int(1)),
                ]),
            )]),
        ),
        ("commands", cv_arr(vec![])),
        ("anchors", cv_arr(vec![])),
        ("migration_policy", cv_str("explicit_only")),
    ]);
    let box_target_manifest = cv_map(vec![
        ("manifest_format", cv_int(1)),
        ("type_id", cv_str("com.example.box-target")),
        ("schema_version", cv_int(1)),
        ("state_profile", cv_str("core.generic.v1")),
        ("capabilities", cv_arr(vec![])),
        ("fields", cv_map(vec![])),
        (
            "slots",
            cv_map(vec![(
                "items",
                cv_map(vec![
                    (
                        "allowed_definitions",
                        cv_arr(vec![cv_map(vec![
                            ("type_id", cv_str("com.example.item")),
                            ("schema_version", cv_int(1)),
                        ])]),
                    ),
                    ("min", cv_int(0)),
                    ("max", CanonicalValue::Null),
                ]),
            )]),
        ),
        ("commands", cv_arr(vec![])),
        ("anchors", cv_arr(vec![])),
        ("migration_policy", cv_str("explicit_only")),
    ]);
    let outer_manifest = cv_map(vec![
        ("manifest_format", cv_int(1)),
        ("type_id", cv_str("com.example.outer")),
        ("schema_version", cv_int(1)),
        ("state_profile", cv_str("core.generic.v1")),
        ("capabilities", cv_arr(vec![])),
        ("fields", cv_map(vec![])),
        (
            "slots",
            cv_map(vec![(
                "body",
                cv_map(vec![
                    (
                        "allowed_definitions",
                        cv_arr(vec![cv_map(vec![
                            ("type_id", cv_str("com.example.box-full")),
                            ("schema_version", cv_int(1)),
                        ])]),
                    ),
                    ("min", cv_int(0)),
                    ("max", CanonicalValue::Null),
                ]),
            )]),
        ),
        ("commands", cv_arr(vec![])),
        ("anchors", cv_arr(vec![])),
        ("migration_policy", cv_str("explicit_only")),
    ]);

    let sec_manifest = section_manifest();
    let sec_pin = manifest_pinned(&sec_manifest);
    let item_pin = manifest_pinned(&item_manifest);
    let box_min_pin = manifest_pinned(&box_min_manifest);
    let box_full_pin = manifest_pinned(&box_full_manifest);
    let box_target_pin = manifest_pinned(&box_target_manifest);
    let outer_pin = manifest_pinned(&outer_manifest);
    let heading_pin = official_pinned("core.heading");

    let doc = doc_id(211);
    let scope = scope_id(211);
    let mut rt = DocumentRuntime::new(doc, scope, actor("01000000000000000000000000000000"))
        .with_authoring_privileges(AuthoringPrivileges::structural());
    let policy = ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![
                def_key("com.example.box-full"),
                def_key("com.example.box-min"),
                def_key("com.example.box-target"),
                def_key("com.example.outer"),
                def_key("com.irrumpe.section"),
            ],
            allowed_capabilities: Vec::new(),
            max: None,
            leading: Some(ScopeRootLeading {
                entries: vec![ScopeRootLeadingEntry {
                    definition: def_key("core.heading"),
                    field_equals: BTreeMap::new(),
                    empty_texts: BTreeSet::new(),
                }],
                max: 1,
            }),
        }),
        protected_definitions: Vec::new(),
        text_policy_overrides: Vec::new(),
    };
    commit_one(&mut rt, Command::SetScopePolicy(policy)).unwrap();
    for m in [
        &sec_manifest,
        &item_manifest,
        &box_min_manifest,
        &box_full_manifest,
        &box_target_manifest,
        &outer_manifest,
    ] {
        register_manifest(&mut rt, m);
    }

    let (h1, _) = create_and_attach_root(
        &mut rt,
        heading_pin,
        BTreeMap::from([("level".into(), cv_int(1))]),
        BlockRef::Start,
        BlockRef::End,
    )
    .unwrap();
    let (s1, _) = create_and_attach_root(
        &mut rt,
        sec_pin.clone(),
        BTreeMap::from([("section_key".into(), cv_str("intro"))]),
        BlockRef::Component(h1),
        BlockRef::End,
    )
    .unwrap();
    let (s_dup_anchor, _) = commit_detached_create(
        &mut rt,
        sec_pin.clone(),
        BTreeMap::from([("section_key".into(), cv_str("intro"))]),
    );
    let (s_dup_lead, _) = commit_detached_create(
        &mut rt,
        sec_pin,
        BTreeMap::from([("section_key".into(), cv_str("intro"))]),
    );
    let (box_min, _) = create_and_attach_root(
        &mut rt,
        box_min_pin,
        BTreeMap::new(),
        BlockRef::Component(s1),
        BlockRef::End,
    )
    .unwrap();
    let (box_full, _) = create_and_attach_root(
        &mut rt,
        box_full_pin.clone(),
        BTreeMap::new(),
        BlockRef::Component(box_min),
        BlockRef::End,
    )
    .unwrap();
    let (box_target, _) = create_and_attach_root(
        &mut rt,
        box_target_pin,
        BTreeMap::new(),
        BlockRef::Component(box_full),
        BlockRef::End,
    )
    .unwrap();
    let (c_in_min, _) = commit_detached_create(
        &mut rt,
        item_pin.clone(),
        BTreeMap::from([("k".into(), cv_str("k1"))]),
    );
    let (c_in_target, _) = commit_detached_create(
        &mut rt,
        item_pin.clone(),
        BTreeMap::from([("k".into(), cv_str("k1"))]),
    );
    let (c_in_full, _) = commit_detached_create(
        &mut rt,
        item_pin.clone(),
        BTreeMap::from([("k".into(), cv_str("k1"))]),
    );
    let (c_dup_full, _) = commit_detached_create(
        &mut rt,
        item_pin.clone(),
        BTreeMap::from([("k".into(), cv_str("k1"))]),
    );
    let (outer, _) = create_and_attach_root(
        &mut rt,
        outer_pin,
        BTreeMap::new(),
        BlockRef::Component(box_target),
        BlockRef::End,
    )
    .unwrap();
    let (mid, _) = commit_detached_create(&mut rt, box_full_pin, BTreeMap::new());
    let (c_casc, _) = commit_detached_create(
        &mut rt,
        item_pin.clone(),
        BTreeMap::from([("k".into(), cv_str("k1"))]),
    );
    let (c_casc_dup, _) = commit_detached_create(
        &mut rt,
        item_pin,
        BTreeMap::from([("k".into(), cv_str("k1"))]),
    );

    for (comp, parent) in [
        (c_in_min, box_min),
        (c_in_target, box_target),
        (c_in_full, box_full),
    ] {
        commit_one(
            &mut rt,
            Command::AttachComponent {
                component_id: comp,
                target: PlacementTarget::ComponentSlot {
                    parent,
                    slot: "items".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        )
        .unwrap();
    }
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: mid,
            target: PlacementTarget::ComponentSlot {
                parent: outer,
                slot: "body".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: c_casc,
            target: PlacementTarget::ComponentSlot {
                parent: mid,
                slot: "items".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    commit_one(
        &mut rt,
        Command::TombstoneComponent {
            component_id: outer,
        },
    )
    .unwrap();
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: mid,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(box_target),
            after: BlockRef::End,
        },
    )
    .unwrap();
    commit_one(
        &mut rt,
        Command::AttachComponent {
            component_id: c_casc_dup,
            target: PlacementTarget::ComponentSlot {
                parent: mid,
                slot: "items".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    // Restore outer: cascade tries to re-attach c_casc into mid.items (max=1 full AND duplicate key)
    commit_one(
        &mut rt,
        Command::RestoreComponent {
            component_id: outer,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(mid),
            after: BlockRef::End,
        },
    )
    .unwrap();

    // Now apply raw replicated placement ops that simultaneously violate DuplicateSiblingKey
    // and each higher-precedence constraint:
    let mut seq = 1u64;
    let mut apply_raw_placement =
        |rt: &mut DocumentRuntime, comp: collab_types::ComponentId, action: PlacementAction| {
            let deps = heads_of(rt);
            let mut tx = [0u8; 16];
            tx[8..].copy_from_slice(&seq.to_be_bytes());
            let body = ChangeBody::new(ChangeBodyInit {
                document_id: doc,
                scope_id: scope,
                actor_id: actor("99000000000000000000000000000000"),
                actor_sequence: seq,
                dependencies: deps,
                transaction_id: TransactionId::from_bytes(tx),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: comp,
                    action,
                })],
            })
            .unwrap();
            seq += 1;
            rt.apply_change(&body.canonical_bytes().unwrap()).unwrap();
        };

    // A. ScopeRoot InvalidAnchorOrder + DuplicateSiblingKey -> InvalidAnchorOrder (3)
    apply_raw_placement(
        &mut rt,
        s_dup_anchor,
        PlacementAction::Attach {
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::End,
            after: BlockRef::Start,
        },
    );
    // B. ScopeRoot leading violation + DuplicateSiblingKey -> SlotConstraintViolation (2)
    apply_raw_placement(
        &mut rt,
        s_dup_lead,
        PlacementAction::Attach {
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::Component(h1),
        },
    );
    // C. Slot leaving_violates_minimum + DuplicateSiblingKey -> SlotConstraintViolation (2)
    apply_raw_placement(
        &mut rt,
        c_in_min,
        PlacementAction::Move {
            target: PlacementTarget::ComponentSlot {
                parent: box_target,
                slot: "items".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    );
    // D. Slot rules.max (max=1) + DuplicateSiblingKey -> SlotConstraintViolation (2)
    apply_raw_placement(
        &mut rt,
        c_dup_full,
        PlacementAction::Attach {
            target: PlacementTarget::ComponentSlot {
                parent: box_full,
                slot: "items".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    );

    let diags: Vec<(collab_types::ComponentId, PlacementConflictReason)> = rt
        .component_state()
        .unwrap()
        .placement_diagnostics()
        .iter()
        .map(|d| (d.component_id, d.reason))
        .collect();
    assert_eq!(
        diags,
        vec![
            (c_casc, PlacementConflictReason::SlotConstraintViolation),
            (s_dup_anchor, PlacementConflictReason::InvalidAnchorOrder),
            (s_dup_lead, PlacementConflictReason::SlotConstraintViolation),
            (c_in_min, PlacementConflictReason::SlotConstraintViolation),
            (c_dup_full, PlacementConflictReason::SlotConstraintViolation),
        ],
        "Rust placement reducer and Python oracle must emit identical diagnostic precedence"
    );

    // Verify canonical snapshot round-trip preserves exact diagnostics too.
    let blob = rt.current_snapshot().snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    let roundtrip_rt =
        DocumentRuntime::from_snapshot(decoded, actor("02000000000000000000000000000000")).unwrap();
    let roundtrip_diags: Vec<(collab_types::ComponentId, PlacementConflictReason)> = roundtrip_rt
        .component_state()
        .unwrap()
        .placement_diagnostics()
        .iter()
        .map(|d| (d.component_id, d.reason))
        .collect();
    assert_eq!(roundtrip_diags, diags);
}

#[test]
fn wave_b_item1_budget_exceeding_chunked_transaction_refuses_upfront_with_zero_mutation() {
    use collab_snapshot::kernel::{budget_override, Budgets};

    let doc = doc_id(0xd1);
    let scp = scope_id(0xd1);
    let _guard = budget_override(Budgets {
        live_components: 12,
        ..Budgets::HARD
    });
    let mut rt = DocumentRuntime::new(doc, scp, actor("d1000000000000000000000000000000"));
    let para = official_pinned("core.paragraph");

    // Seed 2 paragraphs so the runtime has non-empty baseline state.
    for _ in 0..2 {
        rt.transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: para.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    }
    let baseline_hash = rt.state_hash().unwrap();
    let baseline_rev = rt.revision;
    let baseline_live = rt.budget_usage().live_components;

    // Attempt a chunked transaction creating 20 components (> live_components budget of 12).
    let commands: Vec<Command> = (0..20)
        .map(|_| Command::CreateComponent {
            definition: para.clone(),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .collect();
    let err = rt
        .transact_chunked_with_preconditions_gated_deferred_hash(
            TransactionMetadata::default(),
            &[],
            &commands,
            crate::BudgetLimit::LocalReserve,
            false,
            |_| Ok::<(), ()>(()),
        )
        .unwrap_err();
    assert!(
        matches!(
            err,
            crate::StagedCommitError::Runtime(CollabError::LimitExceeded {
                limit: collab_types::LimitKind::LiveComponents,
                ..
            })
        ),
        "expected LiveComponents LimitExceeded, got {err:?}"
    );
    assert_eq!(
        rt.state_hash().unwrap(),
        baseline_hash,
        "failed chunked commit must leave state_hash untouched"
    );
    assert_eq!(
        rt.revision, baseline_rev,
        "failed chunked commit must leave revision untouched"
    );
    assert_eq!(
        rt.budget_usage().live_components,
        baseline_live,
        "failed chunked commit must leave live_components untouched"
    );
}

#[test]
fn wave_b_item3a_protected_fields_enforced_on_create_component_initial_fields_local_and_batch() {
    let doc = doc_id(0xd2);
    let scp = scope_id(0xd2);
    let image_pin = official_pinned("core.image");

    let policy = ScopePolicyV1 {
        scope_root: None,
        protected_definitions: vec![ProtectedDefinitionRule {
            definition: def_key("core.image"),
            protected_actions: BTreeSet::new(),
            protected_fields: BTreeSet::from(["blob".into(), "source_url".into(), "url".into()]),
        }],
        text_policy_overrides: Vec::new(),
    };

    let mut rt = DocumentRuntime::new(doc, scp, actor("d2000000000000000000000000000000"))
        .with_authoring_privileges(AuthoringPrivileges::structural());
    let policy_commit = rt
        .transact(
            TransactionMetadata::default(),
            &[Command::SetScopePolicy(policy)],
        )
        .unwrap();

    // Non-structural local authoring: url, source_url, and blob initial_fields are all refused!
    rt.set_authoring_privileges(AuthoringPrivileges::standard());
    for (field, val) in [
        (
            "url",
            CanonicalValue::Text("https://evil.example/a.png".into()),
        ),
        (
            "source_url",
            CanonicalValue::Text("https://evil.example/b.png".into()),
        ),
        (
            "blob",
            CanonicalValue::Map(vec![(
                CanonicalValue::Text("external_url".into()),
                CanonicalValue::Text("https://evil.example/c.png".into()),
            )]),
        ),
    ] {
        let err = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: image_pin.clone(),
                    initial_fields: BTreeMap::from([(field.into(), val)]),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap_err();
        assert!(
            matches!(err, CollabError::PermissionDenied { .. }),
            "non-structural CreateComponent with protected field {field} must return PermissionDenied, got {err:?}"
        );
    }

    // Non-structural CreateComponent with asset_ref + alt succeeds!
    rt.transact(
        TransactionMetadata::default(),
        &[Command::CreateComponent {
            definition: image_pin.clone(),
            initial_fields: BTreeMap::from([
                ("asset_ref".into(), CanonicalValue::Text("asset-123".into())),
                ("alt".into(), CanonicalValue::Text("Diagram".into())),
            ]),
            references: BTreeMap::new(),
        }],
    )
    .expect("non-structural CreateComponent with non-protected asset_ref + alt must succeed");

    // Structural writer CAN create core.image@1 with url/source_url/blob.
    let mut structural_peer =
        DocumentRuntime::new(doc, scp, actor("d3000000000000000000000000000000"))
            .with_authoring_privileges(AuthoringPrivileges::structural());
    structural_peer
        .apply_change(&policy_commit.outbound_change)
        .unwrap();
    let img_with_url = structural_peer
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: image_pin,
                initial_fields: BTreeMap::from([(
                    "url".into(),
                    CanonicalValue::Text("https://cdn.example/img.png".into()),
                )]),
                references: BTreeMap::new(),
            }],
        )
        .expect("structural CreateComponent with protected initial_fields must succeed");

    // Relay batch validator refuses the exact same Operation::ComponentCreate for non-structural
    // privileges and allows it for structural privileges!
    let rec = ChangeRecord::decode(&img_with_url.outbound_change).unwrap();
    let non_struct_report = rt
        .validate_batch_against_scope_policy(
            std::slice::from_ref(&rec),
            AuthoringPrivileges::standard(),
        )
        .unwrap();
    assert!(
        matches!(
            non_struct_report,
            ScopePolicyBatchReport::Refused(ScopePolicyRefusal::StructuralPermissionRequired { .. })
        ),
        "batch validator must refuse protected initial_fields for non-structural writer, got {non_struct_report:?}"
    );
    let struct_report = rt
        .validate_batch_against_scope_policy(
            std::slice::from_ref(&rec),
            AuthoringPrivileges::structural(),
        )
        .unwrap();
    assert_eq!(struct_report, ScopePolicyBatchReport::Allowed);
}

#[test]
fn wave_b_item4a_registry_append_gated_by_structural_locally_with_policy_and_unconditionally_in_batch(
) {
    let doc = doc_id(0xd4);
    let scp = scope_id(0xd4);
    let custom_manifest = {
        let mut raw = ComponentRegistry::official()
            .definition(&ComponentDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap()
            .manifest()
            .unwrap();
        if let CanonicalValue::Map(ref mut entries) = raw {
            for (k, v) in entries.iter_mut() {
                if *k == CanonicalValue::Text("type_id".into()) {
                    *v = CanonicalValue::Text("com.example.custom-para".into());
                }
            }
        }
        raw
    };

    // 1. Standalone local runtime WITHOUT scope_policy still permits AppendRegistryDefinitions.
    let mut standalone = DocumentRuntime::new(doc, scp, actor("d4000000000000000000000000000000"));
    let reg_commit = standalone
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![custom_manifest.clone()],
            }],
        )
        .expect("standalone no-policy local runtime permits AppendRegistryDefinitions");

    // 2. Relay batch validator refuses Operation::RegistryAppend unconditionally when
    //    !privileges.structural, EVEN BEFORE scope_policy is installed!
    let fresh_room_rt = DocumentRuntime::new(doc, scp, actor("d5000000000000000000000000000000"));
    assert!(fresh_room_rt.scope_policy().is_empty());
    let reg_rec = ChangeRecord::decode(&reg_commit.outbound_change).unwrap();
    let pre_policy_report = fresh_room_rt
        .validate_batch_against_scope_policy(
            std::slice::from_ref(&reg_rec),
            AuthoringPrivileges::standard(),
        )
        .unwrap();
    assert!(
        matches!(
            pre_policy_report,
            ScopePolicyBatchReport::Refused(ScopePolicyRefusal::StructuralPermissionRequired { .. })
        ),
        "op 131 must be refused for non-structural even before scope_policy is set, got {pre_policy_report:?}"
    );
    assert_eq!(
        fresh_room_rt
            .validate_batch_against_scope_policy(
                std::slice::from_ref(&reg_rec),
                AuthoringPrivileges::structural(),
            )
            .unwrap(),
        ScopePolicyBatchReport::Allowed
    );

    // 3. Once scope_policy is installed, local runtime ALSO refuses AppendRegistryDefinitions
    //    when !privileges.structural, and allows it when structural == true.
    let mut policy_rt = DocumentRuntime::new(doc, scp, actor("d6000000000000000000000000000000"))
        .with_authoring_privileges(AuthoringPrivileges::structural());
    policy_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::SetScopePolicy(ScopePolicyV1 {
                scope_root: Some(ScopeRootPolicy {
                    allowed_definitions: vec![def_key("core.paragraph")],
                    allowed_capabilities: Vec::new(),
                    max: None,
                    leading: None,
                }),
                protected_definitions: Vec::new(),
                text_policy_overrides: Vec::new(),
            })],
        )
        .unwrap();
    policy_rt.set_authoring_privileges(AuthoringPrivileges::standard());
    let err = policy_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![custom_manifest.clone()],
            }],
        )
        .unwrap_err();
    assert!(
        matches!(err, CollabError::PermissionDenied { .. }),
        "local AppendRegistryDefinitions with active policy and !structural must fail with PermissionDenied, got {err:?}"
    );
    policy_rt.set_authoring_privileges(AuthoringPrivileges::structural());
    policy_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![custom_manifest],
            }],
        )
        .expect("local AppendRegistryDefinitions with structural must succeed");
}
