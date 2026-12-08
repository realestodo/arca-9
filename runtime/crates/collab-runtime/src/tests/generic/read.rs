//! Step 2 (read surface): the runtime answers a read query with a view that follows the state.

use super::*;
use collab_history::{encode_component_children, FieldView, ReadQuery};
use collab_types::{BlockRef, CommentId, ComponentLifecycleState};

fn commit(runtime: &mut DocumentRuntime, commands: &[Command]) -> Vec<CreatedIdentity> {
    runtime
        .transact(TransactionMetadata::default(), commands)
        .unwrap_or_else(|error| panic!("{commands:?}: {error:?}"))
        .created
}

#[test]
fn a_component_view_follows_its_lifecycle_and_its_registers() {
    let mut runtime = runtime(0x71);
    let created = commit(
        &mut runtime,
        &[Command::CreateComponent {
            definition: official_key("core.heading"),
            initial_fields: BTreeMap::from([("level".to_owned(), i(2))]),
            references: BTreeMap::new(),
        }],
    );
    let (heading, text) = match created.as_slice() {
        [CreatedIdentity::Component(component), CreatedIdentity::Text(text)] => (*component, *text),
        other => panic!("a heading reports its component and its text: {other:?}"),
    };

    // A created component is detached; its declared fields are all in the view.
    let view = runtime.component_view(heading).unwrap();
    assert_eq!(view.component_id, heading);
    assert_eq!(view.definition, official_key("core.heading"));
    assert_eq!(view.lifecycle, ComponentLifecycleState::Detached);
    assert_eq!(view.fields["level"], FieldView::Value(Some(i(2))));
    assert_eq!(view.fields["text"], FieldView::OwnedText(text));
    assert_eq!(view.fields["text_align"], FieldView::Value(None));
    assert_eq!(view.fields.len(), 13);
    assert!(view.slots.is_empty());

    // Attached at the root.
    commit(
        &mut runtime,
        &[Command::AttachComponent {
            component_id: heading,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        }],
    );
    assert_eq!(
        runtime.component_view(heading).unwrap().lifecycle,
        ComponentLifecycleState::Attached {
            target: PlacementTarget::ScopeRoot,
            index: 0
        }
    );
    assert_eq!(
        runtime
            .read_query(&ReadQuery::Children(PlacementTarget::ScopeRoot))
            .unwrap(),
        encode_component_children(&[heading]).unwrap()
    );

    // A register that is set and then cleared reads as unset again.
    commit(
        &mut runtime,
        &[set_field(
            heading,
            "text_align",
            None,
            MarkValue::Set(t("center")),
        )],
    );
    assert_eq!(
        runtime.component_view(heading).unwrap().fields["text_align"],
        FieldView::Value(Some(t("center")))
    );
    commit(
        &mut runtime,
        &[set_field(heading, "text_align", None, MarkValue::Clear)],
    );
    assert_eq!(
        runtime.component_view(heading).unwrap().fields["text_align"],
        FieldView::Value(None)
    );

    // The text view of the owned text.
    commit(
        &mut runtime,
        &[Command::InsertText {
            text_id: text,
            scalar_index: 0,
            text: "Title".into(),
        }],
    );
    let text_view = runtime.text_view(text).unwrap();
    assert_eq!(text_view.text_id, text);
    assert_eq!(text_view.visible, "Title");
    assert!(text_view.marks.is_empty());
    assert!(text_view.inlines.is_empty());

    // A read changes nothing, and the bytes entry equals the typed entry.
    let before = runtime.state_hash().unwrap();
    let query = ReadQuery::Component(heading);
    let bytes = runtime
        .read(&collab_history::encode_read_query(&query).unwrap())
        .unwrap();
    assert_eq!(bytes, runtime.read_query(&query).unwrap());
    assert_eq!(runtime.state_hash().unwrap(), before);

    // Tombstoned: the lifecycle says so, and the root has no child.
    commit(
        &mut runtime,
        &[Command::TombstoneComponent {
            component_id: heading,
        }],
    );
    assert_eq!(
        runtime.component_view(heading).unwrap().lifecycle,
        ComponentLifecycleState::Tombstoned
    );
    assert_eq!(
        runtime
            .read_query(&ReadQuery::Children(PlacementTarget::ScopeRoot))
            .unwrap(),
        encode_component_children(&[]).unwrap()
    );

    // An unknown identity is a typed refusal, and a malformed query is refused.
    assert_eq!(
        runtime
            .component_view(ComponentId::from_bytes([9; 16]))
            .unwrap_err(),
        CollabError::InvalidRange
    );
    assert_eq!(
        runtime.text_view(TextId::from_bytes([9; 16])).unwrap_err(),
        CollabError::InvalidRange
    );
    assert_eq!(
        runtime
            .comment_view(CommentId::from_bytes([9; 16]))
            .unwrap_err(),
        CollabError::InvalidRange
    );
    assert!(runtime
        .read_query(&ReadQuery::Children(PlacementTarget::ComponentSlot {
            parent: ComponentId::from_bytes([9; 16]),
            slot: "content".into(),
        }))
        .is_err());
    assert!(runtime.read(&[0x81, 0x07]).is_err());
}

#[test]
fn a_local_change_that_a_replica_would_refuse_for_its_nesting_is_refused_at_the_author() {
    // Review finding R7: whatever the author commits, a replica applies. A value nested past the
    // decode limit of a change is refused at the author, with the class that a replica gives, and
    // the author's state is unchanged.
    let nested = |levels: usize| {
        let mut value = t("leaf");
        for _ in 0..levels {
            value = map(vec![("k", value)]);
        }
        value
    };
    let mut refused_levels = Vec::new();
    for levels in [
        1usize, 10, 30, 50, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 70,
    ] {
        let mut author = runtime(0x72);
        let mut replica = runtime(0x73);
        let creation = author
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: official_key("core.excalidraw"),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let mut outbound = vec![creation.outbound_change.clone()];
        let drawing = match creation.created.first() {
            Some(CreatedIdentity::Component(component)) => *component,
            other => panic!("the drawing reports its component: {other:?}"),
        };
        let before = author.state_hash().unwrap();
        let result = author.transact(
            TransactionMetadata::default(),
            &[set_field(
                drawing,
                "app_state",
                None,
                MarkValue::Set(nested(levels)),
            )],
        );
        match result {
            Ok(commit) => {
                // Every change that the author made applies on a replica.
                outbound.push(commit.outbound_change.clone());
                for change in outbound {
                    replica.apply_change(&change).unwrap_or_else(|error| {
                        panic!("levels {levels}: a replica refuses: {error:?}")
                    });
                }
                assert_eq!(
                    replica.state_hash().unwrap(),
                    commit.state_hash,
                    "levels {levels}"
                );
            }
            Err(error) => {
                assert!(
                    matches!(
                        error,
                        CollabError::LimitExceeded {
                            limit: collab_types::LimitKind::CborNestingDepth,
                            ..
                        }
                    ),
                    "levels {levels}: {error:?}"
                );
                assert_eq!(author.state_hash().unwrap(), before, "levels {levels}");
                refused_levels.push(levels);
            }
        }
    }
    assert!(!refused_levels.contains(&10), "a shallow value is admitted");
    assert!(
        refused_levels.contains(&70),
        "a value nested 70 levels is refused"
    );
}

#[test]
fn resolve_reference_and_effective_registry_read_queries_cover_all_states_and_definitions() {
    use collab_history::{
        decode_effective_registry_view, decode_read_query, decode_reference_resolution_view,
        encode_effective_registry_view, encode_read_query, encode_reference_resolution_view,
        ReferenceResolutionView,
    };

    const CROSS_SOFT_LINK: &str = "com.example.cross-soft-link";
    let cross_soft = map(vec![
        ("manifest_format", i(1)),
        ("type_id", t(CROSS_SOFT_LINK)),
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
                    ("integrity", t("soft_loadable")),
                    ("scope_policy", t("same_document")),
                    ("immutable", b(true)),
                ]),
            )]),
        ),
        ("slots", map(Vec::new())),
        ("commands", array(Vec::new())),
        ("anchors", array(Vec::new())),
        ("capabilities", array(Vec::new())),
        ("migration_policy", t("explicit_only")),
    ]);

    let mut fresh = runtime(0x74);
    let q_reg = encode_read_query(&ReadQuery::EffectiveRegistry).unwrap();
    assert_eq!(
        decode_read_query(&q_reg).unwrap(),
        ReadQuery::EffectiveRegistry
    );
    let initial_reg_bytes = fresh.read(&q_reg).unwrap();
    let initial_reg = decode_effective_registry_view(&initial_reg_bytes).unwrap();
    assert_eq!(initial_reg.len(), 24);
    assert!(initial_reg.windows(2).all(|w| w[0].0 < w[1].0));
    assert_eq!(
        encode_effective_registry_view(&initial_reg).unwrap(),
        initial_reg_bytes
    );

    commit(
        &mut fresh,
        &[Command::AppendRegistryDefinitions {
            definitions: vec![card_manifest(), note_manifest(), cross_soft.clone()],
        }],
    );
    let updated_reg_bytes = fresh.read_query(&ReadQuery::EffectiveRegistry).unwrap();
    let updated_reg = decode_effective_registry_view(&updated_reg_bytes).unwrap();
    assert_eq!(updated_reg.len(), 27);
    assert!(updated_reg.windows(2).all(|w| w[0].0 < w[1].0));

    let first_component = |created: Vec<CreatedIdentity>| match created.first() {
        Some(CreatedIdentity::Component(id)) => *id,
        other => panic!("expected first created identity to be Component, got {other:?}"),
    };
    let scope = fresh.scope_id();
    let link_key = pinned_key_of(&cross_soft, CROSS_SOFT_LINK);
    let card_target = first_component(commit(&mut fresh, &[create_card("Card A")]));
    let note_target = first_component(commit(
        &mut fresh,
        &[Command::CreateComponent {
            definition: pinned_key_of(&note_manifest(), NOTE),
            initial_fields: BTreeMap::from([("title".to_owned(), t("Note A"))]),
            references: BTreeMap::new(),
        }],
    ));

    let unset_link = first_component(commit(
        &mut fresh,
        &[Command::CreateComponent {
            definition: link_key.clone(),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        }],
    ));
    let make_link =
        |rt: &mut DocumentRuntime, target_scope: ScopeId, target_component: ComponentId| {
            first_component(commit(
                rt,
                &[create_with_pointer(
                    link_key.clone(),
                    ComponentReference {
                        target_scope,
                        target_component,
                    },
                )],
            ))
        };

    let resolved_link = make_link(&mut fresh, scope, card_target);
    let missing_id = ComponentId::from_bytes([0xee; 16]);
    let missing_link = make_link(&mut fresh, scope, missing_id);
    let other_scope = ScopeId::from_bytes([0xd0; 16]);
    assert_ne!(other_scope, scope);
    let wrong_type_link = make_link(&mut fresh, scope, note_target);

    // Zero snapshot encodes / zero component clones on generic_reference_state:
    crate::counters::reset();
    assert_eq!(
        fresh
            .generic_reference_state(resolved_link, "pointer")
            .unwrap(),
        Some(ReferenceResolutionState::Resolved)
    );
    let counts = crate::counters::read();
    assert_eq!(counts.snapshot_encodes, 0);
    assert_eq!(counts.component_clones, 0);

    // Cross-scope target_scope != runtime.scope_id derives ReferenceResolutionState::Inaccessible (3):
    let mut cross_scope_runtime = fresh.clone();
    cross_scope_runtime.scope_id = other_scope;
    crate::counters::reset();
    assert_eq!(
        cross_scope_runtime
            .generic_reference_state(resolved_link, "pointer")
            .unwrap(),
        Some(ReferenceResolutionState::Inaccessible)
    );
    let cross_counts = crate::counters::read();
    assert_eq!(cross_counts.snapshot_encodes, 0);
    assert_eq!(cross_counts.component_clones, 0);

    let query_for = |cid: ComponentId, field: &str| ReadQuery::ResolveReference {
        component_id: cid,
        field: field.to_owned(),
    };

    let cross_q = query_for(resolved_link, "pointer");
    let cross_bytes = cross_scope_runtime.read_query(&cross_q).unwrap();
    assert_eq!(
        decode_reference_resolution_view(&cross_bytes).unwrap(),
        ReferenceResolutionView::Set {
            state: ReferenceResolutionState::Inaccessible,
            target_scope_id: scope,
            target_component_id: card_target,
        }
    );

    // Unset -> null
    let unset_bytes = fresh.read_query(&query_for(unset_link, "pointer")).unwrap();
    assert_eq!(unset_bytes, vec![0xf6]);
    assert_eq!(
        decode_reference_resolution_view(&unset_bytes).unwrap(),
        ReferenceResolutionView::Unset
    );

    // 0 = Resolved, 1 = MissingLoadable, 4 = InvalidType
    for (link_id, expected_state, exp_scope, exp_comp) in [
        (
            resolved_link,
            ReferenceResolutionState::Resolved,
            scope,
            card_target,
        ),
        (
            missing_link,
            ReferenceResolutionState::MissingLoadable,
            scope,
            missing_id,
        ),
        (
            wrong_type_link,
            ReferenceResolutionState::InvalidType,
            scope,
            note_target,
        ),
    ] {
        let q = query_for(link_id, "pointer");
        let raw_q = encode_read_query(&q).unwrap();
        assert_eq!(decode_read_query(&raw_q).unwrap(), q);
        let view_bytes = fresh.read(&raw_q).unwrap();
        let expected_view = ReferenceResolutionView::Set {
            state: expected_state,
            target_scope_id: exp_scope,
            target_component_id: exp_comp,
        };
        assert_eq!(
            view_bytes,
            encode_reference_resolution_view(&expected_view).unwrap()
        );
        assert_eq!(
            decode_reference_resolution_view(&view_bytes).unwrap(),
            expected_view
        );
    }

    // 2 = Tombstoned after tombstoning card_target
    commit(
        &mut fresh,
        &[Command::TombstoneComponent {
            component_id: card_target,
        }],
    );
    assert_eq!(
        fresh
            .generic_reference_state(resolved_link, "pointer")
            .unwrap(),
        Some(ReferenceResolutionState::Tombstoned)
    );
    let tomb_bytes = fresh
        .read_query(&query_for(resolved_link, "pointer"))
        .unwrap();
    assert_eq!(
        decode_reference_resolution_view(&tomb_bytes).unwrap(),
        ReferenceResolutionView::Set {
            state: ReferenceResolutionState::Tombstoned,
            target_scope_id: scope,
            target_component_id: card_target,
        }
    );

    // Refusals: unknown component, unknown field, non-reference field.
    for bad in [
        query_for(ComponentId::from_bytes([0xab; 16]), "pointer"),
        query_for(resolved_link, "nonexistent"),
        query_for(card_target, "title"),
    ] {
        assert_eq!(
            fresh.read_query(&bad).unwrap_err(),
            CollabError::InvalidRange
        );
    }
    assert_eq!(fresh.read(&[0x81, 0x09]).unwrap(), vec![0xf6]);
    assert!(fresh.read(&[0x81, 0x0a]).is_err());
}
