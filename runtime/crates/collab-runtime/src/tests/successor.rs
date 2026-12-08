//! Red-first TDD tests for `ADR-0026` / `RM10a`:
//! 1. Local `DocumentRuntime` sealing across all 6 hard budget limits and zero-side-effect
//!    rejection of every local/projected/undo/redo mutation path.
//! 2. Deterministic clean-genesis `seed_successor` and `seed_successor_from_snapshot` over a
//!    full Plate-parity document (custom 131 definitions, `core.table` column/cell remapping,
//!    `Detached` and `Tombstoned` `StrongLocal` dataset targets, multi-chunk UTF-8 + literal
//!    `U+FFFC` + inline atoms, mark boundary modes, and multi-message comments with distinct
//!    `created_by` vs `messages[0].author`), plus empty predecessor seeding.
//! 3. `plan_refused_changes_reapplication`, `plan_refused_commands_reapplication`,
//!    `apply_reapply_plan`, and `apply_reapply_plan_gated_deferred_hash` across concurrent edits
//!    in both predecessor and successor, already-accepted prefixes (`NoOp`), `TargetTombstoned`
//!    isolation, explicit `RestoreComponent`, custom definition auto-carry, and atomic undo/redo.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use collab_history::{
    comment_id_for_create, decode_successor_reapply_plan, encode_host_command,
    encode_successor_reapply_plan, ChangeBody, ChangeBodyInit, ChangeRecord, HostCommand,
    ReapplySkipReason,
};
use collab_snapshot::kernel::{
    budget_override, dataset_cell_key, Budgets, ComponentDefinition, ComponentDefinitionKey,
    ComponentRegistry, DATASET_CELLS,
};
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    ActorId, AnchorAssociation, AnchoredTextCommand, BlockRef, CanonicalValue, ChangeMetadata,
    CollabError, Command, CommentCreate, CommentMessage, CommentStatus, ComponentLifecycleState,
    CreatedIdentity, DatasetCellValue, DatasetField, DatasetFieldType, DocumentId, DocumentSeal,
    MarkBoundaryMode, MarkValue, MetadataValue, Operation, OperationId, PinnedDefinitionKey,
    PlacementTarget, PredecessorLink, ReferenceResolutionState, RuntimeConfig, ScopeId, TextRange,
    TransactionMetadata, MAX_INSERT_RUN_BYTES_V1,
};

use super::{actor, Sugar, TextBlockKind};
use crate::{
    derive_successor_seed_actor, plan_refused_changes_reapplication,
    plan_refused_commands_reapplication, seed_successor_from_snapshot, BudgetLimit,
    DocumentRuntime, ProjectionCommand, Snapshot, StagedCommitError,
};

fn doc_id(byte: u8) -> DocumentId {
    DocumentId::from_bytes([byte; 16])
}

fn scope_id(byte: u8) -> ScopeId {
    ScopeId::from_bytes([byte; 16])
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

fn cv_map(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
    let mut mapped: Vec<(CanonicalValue, CanonicalValue)> = entries
        .into_iter()
        .map(|(k, v)| (CanonicalValue::Text(k.to_owned()), v))
        .collect();
    mapped.sort_by(|(a, _), (b, _)| match (a, b) {
        (CanonicalValue::Text(sa), CanonicalValue::Text(sb)) => sa
            .len()
            .cmp(&sb.len())
            .then_with(|| sa.as_bytes().cmp(sb.as_bytes())),
        _ => std::cmp::Ordering::Equal,
    });
    CanonicalValue::Map(mapped)
}

fn custom_callout_manifest(type_id: &str) -> (CanonicalValue, PinnedDefinitionKey) {
    let manifest = cv_map(vec![
        ("manifest_format", CanonicalValue::Int(1)),
        ("type_id", CanonicalValue::Text(type_id.to_owned())),
        ("schema_version", CanonicalValue::Int(1)),
        (
            "state_profile",
            CanonicalValue::Text("core.generic.v1".into()),
        ),
        (
            "fields",
            cv_map(vec![
                (
                    "tone",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_state".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        ("required", CanonicalValue::Bool(true)),
                        ("immutable", CanonicalValue::Bool(true)),
                        (
                            "value_schema",
                            cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                (
                                    "enum",
                                    CanonicalValue::Array(vec![
                                        CanonicalValue::Text("info".into()),
                                        CanonicalValue::Text("warn".into()),
                                    ]),
                                ),
                            ]),
                        ),
                    ]),
                ),
                (
                    "subtitle",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_state".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        ("required", CanonicalValue::Bool(false)),
                        ("immutable", CanonicalValue::Bool(false)),
                        (
                            "value_schema",
                            cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                ("max_bytes", CanonicalValue::Int(4096)),
                            ]),
                        ),
                    ]),
                ),
                (
                    "tags",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_map".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        ("required", CanonicalValue::Bool(false)),
                        (
                            "key_schema",
                            cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                ("max_bytes", CanonicalValue::Int(64)),
                            ]),
                        ),
                        (
                            "value_schema",
                            cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                ("max_bytes", CanonicalValue::Int(256)),
                            ]),
                        ),
                    ]),
                ),
                (
                    "body",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("owned_resource".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        ("required", CanonicalValue::Bool(true)),
                        ("primitive", CanonicalValue::Text("RText".into())),
                        ("text_policy", CanonicalValue::Text("rich".into())),
                    ]),
                ),
            ]),
        ),
        ("slots", cv_map(vec![])),
        ("commands", CanonicalValue::Array(vec![])),
        ("anchors", CanonicalValue::Array(vec![])),
        ("capabilities", CanonicalValue::Array(vec![])),
        (
            "migration_policy",
            CanonicalValue::Text("explicit_only".into()),
        ),
    ]);
    let def = ComponentDefinition::from_manifest(manifest.clone()).unwrap();
    let key = PinnedDefinitionKey {
        type_id: type_id.to_owned(),
        schema_version: 1,
        definition_hash: def.hash(),
    };
    (manifest, key)
}

fn assert_sealed_error(err: CollabError, expected_doc: DocumentId, expected_scope: ScopeId) {
    assert!(!err.is_retryable(), "DocumentSealed must not be retryable");
    assert_eq!(
        err,
        CollabError::DocumentSealed {
            successor_document_id: expected_doc,
            successor_scope_id: expected_scope,
        }
    );
}

#[test]
fn seal_blocks_every_mutation_surface_without_side_effects_and_recovers_all_six_hard_limits() {
    let pred_doc = doc_id(0x11);
    let pred_scope = scope_id(0x12);
    let succ_doc = doc_id(0x21);
    let succ_scope = scope_id(0x22);
    let other_doc = doc_id(0x31);
    let other_scope = scope_id(0x32);
    let local = actor("00000000000000000000000000000001");
    let peer = actor("00000000000000000000000000000002");

    // 1. Self-link rejection, open-transaction rejection, idempotent seal, conflicting seal,
    //    prepared-before-seal fail-closed, and both non-empty & empty undo/redo stack preservation.
    let mut rt = DocumentRuntime::new(pred_doc, pred_scope, local);
    let root_text = super::seed_root(&mut rt, "hello");
    let undoable = TransactionMetadata {
        undoable: true,
        ..TransactionMetadata::default()
    };
    let c1 = rt
        .transact(
            undoable.clone(),
            &[Command::InsertText {
                text_id: root_text,
                scalar_index: 5,
                text: " world".into(),
            }],
        )
        .unwrap();
    rt.close_undo_group();
    let c2 = rt
        .transact(
            undoable.clone(),
            &[Command::InsertText {
                text_id: root_text,
                scalar_index: 11,
                text: "!".into(),
            }],
        )
        .unwrap();
    // Undo `c2` so BOTH `undo` stack (holding `c1`) and `redo` stack (holding `c2`) are non-empty!
    assert!(rt.undo().unwrap().is_some());
    assert!(rt.can_undo());
    assert!(rt.can_redo());

    // Self-link is rejected with InvalidRange.
    assert_eq!(
        rt.seal(pred_doc, pred_scope).unwrap_err(),
        CollabError::InvalidRange
    );
    assert!(!rt.is_sealed());
    assert!(rt.seal_info().is_none());

    // Open live transaction prevents sealing with StaleTransaction.
    let open_tx = rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    assert_eq!(
        rt.seal(succ_doc, succ_scope).unwrap_err(),
        CollabError::StaleTransaction
    );
    rt.abort(open_tx).unwrap();

    // Prepare a projected candidate BEFORE sealing so we can verify `install_prepared_projection`
    // fails closed with `DocumentSealed` if `seal()` runs between prepare and install!
    let cursor_before = rt.projection_cursor();
    let prepared_before_seal = rt
        .prepare_projected(
            TransactionMetadata::default(),
            &[ProjectionCommand::AtRevision {
                cursor: cursor_before.clone(),
                command: Command::InsertText {
                    text_id: root_text,
                    scalar_index: 0,
                    text: "pre ".into(),
                },
            }],
        )
        .unwrap();

    let expected_hash = rt.state_hash().unwrap();
    let expected_heads = rt.graph().version().heads.clone();
    let seal = rt.seal(succ_doc, succ_scope).unwrap();
    assert!(rt.is_sealed());
    assert_eq!(
        seal,
        DocumentSeal {
            successor_document_id: succ_doc,
            successor_scope_id: succ_scope,
            sealed_state_hash: expected_hash,
            sealed_heads: expected_heads,
        }
    );
    assert_eq!(rt.seal_info(), Some(&seal));

    // Idempotent seal to same target returns identical DocumentSeal; different target fails with DocumentSealed.
    assert_eq!(rt.seal(succ_doc, succ_scope).unwrap(), seal);
    assert_sealed_error(
        rt.seal(other_doc, other_scope).unwrap_err(),
        succ_doc,
        succ_scope,
    );

    // Clone and into_fresh_projection preserve seal state.
    let cloned = rt.clone();
    assert_eq!(cloned.seal_info(), Some(&seal));
    let fresh_proj = rt.clone().into_fresh_projection();
    assert_eq!(fresh_proj.seal_info(), Some(&seal));

    let seq_before = rt.next_sequence;
    let handle_before = rt.next_transaction_handle;
    let rev_before = rt.revision;
    assert!(rt.can_undo() && rt.can_redo());

    // Every mutation path fails with DocumentSealed and leaves counters/stacks untouched!
    assert_sealed_error(
        rt.transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: root_text,
                scalar_index: 0,
                text: "x".into(),
            }],
        )
        .unwrap_err(),
        succ_doc,
        succ_scope,
    );
    assert_sealed_error(
        rt.transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
            .unwrap_err(),
        succ_doc,
        succ_scope,
    );
    match rt.transact_gated::<()>(
        TransactionMetadata::default(),
        &[Command::CreateRootText],
        BudgetLimit::Hard,
        false,
        |_| Ok(()),
    ) {
        Err(StagedCommitError::Runtime(err)) => assert_sealed_error(err, succ_doc, succ_scope),
        other => panic!("expected StagedCommitError::Runtime(DocumentSealed), got {other:?}"),
    }
    assert_sealed_error(
        rt.begin_transaction(TransactionMetadata::default())
            .unwrap_err(),
        succ_doc,
        succ_scope,
    );
    assert_sealed_error(
        rt.begin_transaction_with_budget(TransactionMetadata::default(), BudgetLimit::Hard)
            .unwrap_err(),
        succ_doc,
        succ_scope,
    );
    assert_sealed_error(rt.undo().unwrap_err(), succ_doc, succ_scope);
    assert_sealed_error(rt.redo().unwrap_err(), succ_doc, succ_scope);
    match rt.undo_gated::<()>(BudgetLimit::Hard, false, |_| Ok(())) {
        Err(StagedCommitError::Runtime(err)) => assert_sealed_error(err, succ_doc, succ_scope),
        other => panic!("expected DocumentSealed on undo_gated, got {other:?}"),
    }
    match rt.redo_gated::<()>(BudgetLimit::Hard, false, |_| Ok(())) {
        Err(StagedCommitError::Runtime(err)) => assert_sealed_error(err, succ_doc, succ_scope),
        other => panic!("expected DocumentSealed on redo_gated, got {other:?}"),
    }
    assert_sealed_error(
        rt.undo_change(c1.change_id, TransactionMetadata::default())
            .unwrap_err(),
        succ_doc,
        succ_scope,
    );
    assert_sealed_error(
        rt.prepare_projected(
            TransactionMetadata::default(),
            &[ProjectionCommand::AtRevision {
                cursor: cursor_before,
                command: Command::CreateRootText,
            }],
        )
        .unwrap_err(),
        succ_doc,
        succ_scope,
    );
    assert_sealed_error(
        rt.install_prepared_projection(prepared_before_seal)
            .unwrap_err(),
        succ_doc,
        succ_scope,
    );
    assert_eq!(rt.next_sequence, seq_before);
    assert_eq!(rt.next_transaction_handle, handle_before);
    assert_eq!(rt.revision, rev_before);
    assert!(rt.can_undo() && rt.can_redo());
    assert_eq!(rt.state_hash().unwrap(), expected_hash);
    let _ = c2;

    // Empty undo/redo stacks on a sealed runtime ALSO return DocumentSealed (not Ok(None))!
    let mut empty_sealed = DocumentRuntime::new(pred_doc, pred_scope, local);
    empty_sealed.seal(succ_doc, succ_scope).unwrap();
    assert_sealed_error(empty_sealed.undo().unwrap_err(), succ_doc, succ_scope);
    assert_sealed_error(empty_sealed.redo().unwrap_err(), succ_doc, succ_scope);

    // Read, snapshot, state_hash, and seed_successor continue working on a sealed runtime!
    assert_eq!(rt.visible_text(root_text), "hello world");
    let snap = rt.current_snapshot();
    assert_eq!(snap.state_hash().unwrap(), expected_hash);
    let seeded_basic = rt
        .seed_successor(
            succ_doc,
            succ_scope,
            actor("00000000000000000000000000000099"),
        )
        .unwrap();
    assert_eq!(
        seeded_basic
            .runtime
            .visible_text(seeded_basic.id_map.texts[&root_text]),
        "hello world"
    );

    // 2. Hard-limit recovery across all 6 limit classes:
    //    (a) TombstonedComponents at 100% hard limit (2 tombstoned + 1 live).
    {
        let mut peer_writer = DocumentRuntime::new(pred_doc, pred_scope, peer);
        let p_live = match peer_writer
            .transact_block(TextBlockKind::Paragraph, 0)
            .unwrap()
            .created
            .into_iter()
            .next()
            .unwrap()
        {
            CreatedIdentity::Component(id) => id,
            other => panic!("expected component: {other:?}"),
        };
        let p_dead_1 = match peer_writer
            .transact_block(TextBlockKind::Paragraph, 1)
            .unwrap()
            .created
            .into_iter()
            .next()
            .unwrap()
        {
            CreatedIdentity::Component(id) => id,
            other => panic!("expected component: {other:?}"),
        };
        let p_dead_2 = match peer_writer
            .transact_block(TextBlockKind::Paragraph, 2)
            .unwrap()
            .created
            .into_iter()
            .next()
            .unwrap()
        {
            CreatedIdentity::Component(id) => id,
            other => panic!("expected component: {other:?}"),
        };
        peer_writer
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::TombstoneComponent {
                        component_id: p_dead_1,
                    },
                    Command::TombstoneComponent {
                        component_id: p_dead_2,
                    },
                ],
            )
            .unwrap();
        let changes: Vec<Vec<u8>> = peer_writer
            .graph()
            .replay_order()
            .into_iter()
            .map(|id| {
                peer_writer
                    .graph()
                    .record(&id)
                    .unwrap()
                    .canonical_bytes()
                    .to_vec()
            })
            .collect();

        let _guard = budget_override(Budgets {
            tombstoned_components: 2,
            ..Budgets::HARD
        });
        let mut capped = DocumentRuntime::new(pred_doc, pred_scope, local);
        for ch in &changes {
            capped.apply_change_deferred_hash(ch).unwrap();
        }
        assert!(capped.check_budget(BudgetLimit::Hard).is_ok());
        capped.seal(succ_doc, succ_scope).unwrap();
        let seeded = capped.seed_successor(succ_doc, succ_scope, local).unwrap();
        assert_eq!(seeded.runtime.budget_usage().tombstoned_components, 0);
        assert_eq!(seeded.runtime.budget_usage().live_components, 1);
        assert!(seeded.id_map.components.contains_key(&p_live));
        assert!(!seeded.id_map.components.contains_key(&p_dead_1));
    }

    //    (b) LiveComponents at 100% hard limit with orphaned detached cascade garbage!
    {
        let mut peer_writer = DocumentRuntime::new(pred_doc, pred_scope, peer);
        let kept = match peer_writer
            .transact_block(TextBlockKind::Paragraph, 0)
            .unwrap()
            .created
            .into_iter()
            .next()
            .unwrap()
        {
            CreatedIdentity::Component(id) => id,
            other => panic!("expected component: {other:?}"),
        };
        let detached_1 = match peer_writer
            .transact_block(TextBlockKind::Paragraph, 1)
            .unwrap()
            .created
            .into_iter()
            .next()
            .unwrap()
        {
            CreatedIdentity::Component(id) => id,
            other => panic!("expected component: {other:?}"),
        };
        let detached_2 = match peer_writer
            .transact_block(TextBlockKind::Paragraph, 2)
            .unwrap()
            .created
            .into_iter()
            .next()
            .unwrap()
        {
            CreatedIdentity::Component(id) => id,
            other => panic!("expected component: {other:?}"),
        };
        peer_writer
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::DetachComponent {
                        component_id: detached_1,
                    },
                    Command::DetachComponent {
                        component_id: detached_2,
                    },
                ],
            )
            .unwrap();
        let changes: Vec<Vec<u8>> = peer_writer
            .graph()
            .replay_order()
            .into_iter()
            .map(|id| {
                peer_writer
                    .graph()
                    .record(&id)
                    .unwrap()
                    .canonical_bytes()
                    .to_vec()
            })
            .collect();

        let _guard = budget_override(Budgets {
            live_components: 3,
            ..Budgets::HARD
        });
        let mut capped = DocumentRuntime::new(pred_doc, pred_scope, local);
        for ch in &changes {
            capped.apply_change_deferred_hash(ch).unwrap();
        }
        assert_eq!(capped.budget_usage().live_components, 3);
        capped.seal(succ_doc, succ_scope).unwrap();
        let seeded = capped.seed_successor(succ_doc, succ_scope, local).unwrap();
        assert_eq!(seeded.runtime.budget_usage().live_components, 1);
        assert!(seeded.id_map.components.contains_key(&kept));
        assert!(!seeded.id_map.components.contains_key(&detached_1));
        assert!(!seeded.id_map.components.contains_key(&detached_2));
    }

    //    (c) ComponentDefinitions at 100% hard limit: default seeding preserves all custom
    //        definitions, while opt-in `prune_unused_definitions: true` reclaims unused ones!
    {
        let official_count = ComponentRegistry::official().definitions().count();
        let (unused_a, _) = custom_callout_manifest("app.unused-a");
        let (unused_b, _) = custom_callout_manifest("app.unused-b");
        let (used_c, used_key) = custom_callout_manifest("app.used-c");
        let mut peer_writer = DocumentRuntime::new(pred_doc, pred_scope, peer);
        peer_writer
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![unused_a, unused_b, used_c],
                }],
            )
            .unwrap();
        let created_c = peer_writer
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: used_key.clone(),
                    initial_fields: BTreeMap::from([(
                        "tone".to_owned(),
                        CanonicalValue::Text("info".into()),
                    )]),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap()
            .created
            .into_iter()
            .next()
            .unwrap();
        let CreatedIdentity::Component(comp_c) = created_c else {
            panic!("expected component");
        };
        peer_writer
            .transact(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: comp_c,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        let changes: Vec<Vec<u8>> = peer_writer
            .graph()
            .replay_order()
            .into_iter()
            .map(|id| {
                peer_writer
                    .graph()
                    .record(&id)
                    .unwrap()
                    .canonical_bytes()
                    .to_vec()
            })
            .collect();

        let _guard = budget_override(Budgets {
            definitions: official_count + 3,
            ..Budgets::HARD
        });
        let mut capped = DocumentRuntime::new(pred_doc, pred_scope, local);
        for ch in &changes {
            capped.apply_change_deferred_hash(ch).unwrap();
        }
        assert_eq!(capped.budget_usage().definitions, official_count + 3);
        capped.seal(succ_doc, succ_scope).unwrap();
        let seeded_default = capped.seed_successor(succ_doc, succ_scope, local).unwrap();
        assert_eq!(
            seeded_default.runtime.budget_usage().definitions,
            official_count + 3,
            "default seed_successor must preserve all predecessor custom definitions"
        );
        let seeded_pruned = capped
            .seed_successor_with_options(
                succ_doc,
                succ_scope,
                local,
                None,
                crate::SeedSuccessorOptions {
                    prune_unused_definitions: true,
                },
            )
            .unwrap();
        assert_eq!(
            seeded_pruned.runtime.budget_usage().definitions,
            official_count + 1,
            "opt-in prune_unused_definitions must reclaim unused custom definitions"
        );
    }

    //    (d) FrontierHeads at 100% hard limit collapsed to 1 clean head in successor!
    {
        let cfg = RuntimeConfig {
            max_frontier_heads: 3,
            ..RuntimeConfig::default()
        };
        let mut capped = DocumentRuntime::new(pred_doc, pred_scope, local).with_config(cfg);
        for b in [0x41u8, 0x42u8, 0x43u8] {
            let mut concurrent =
                DocumentRuntime::new(pred_doc, pred_scope, ActorId::from_bytes([b; 16]));
            let c = concurrent
                .transact(TransactionMetadata::default(), &[Command::CreateRootText])
                .unwrap();
            capped
                .apply_change_deferred_hash(&c.outbound_change)
                .unwrap();
        }
        assert_eq!(capped.graph().head_count(), 3);
        capped.seal(succ_doc, succ_scope).unwrap();
        let seeded = capped.seed_successor(succ_doc, succ_scope, local).unwrap();
        assert_eq!(seeded.runtime.graph().head_count(), 1);
    }

    //    (e) SnapshotBytes & (f) SnapshotValues at 100% hard limits (exact measure via deletion
    //        history overhead that clean-genesis seeding compacts away!).
    {
        let mut peer_writer = DocumentRuntime::new(pred_doc, pred_scope, peer);
        let root = super::seed_root(&mut peer_writer, &"a".repeat(2048));
        for extra in ["b", "c", "d", "e", "f"] {
            let cur_len = peer_writer.text(root).unwrap().scalar_len();
            peer_writer
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: root,
                        scalar_index: cur_len,
                        text: extra.repeat(128),
                    }],
                )
                .unwrap();
        }
        let full_len = peer_writer.text(root).unwrap().scalar_len();
        peer_writer
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::SetMark {
                        text_id: root,
                        start_scalar: 0,
                        end_scalar: 8,
                        key: "core.bold".into(),
                        value: CanonicalValue::Bool(true),
                        boundary_mode: MarkBoundaryMode::Fixed,
                    },
                    Command::ClearMark {
                        text_id: root,
                        start_scalar: 0,
                        end_scalar: 8,
                        key: "core.bold".into(),
                        boundary_mode: MarkBoundaryMode::Fixed,
                    },
                    Command::DeleteText {
                        text_id: root,
                        start_scalar: 16,
                        end_scalar: full_len,
                    },
                ],
            )
            .unwrap();
        let changes: Vec<Vec<u8>> = peer_writer
            .graph()
            .replay_order()
            .into_iter()
            .map(|id| {
                peer_writer
                    .graph()
                    .record(&id)
                    .unwrap()
                    .canonical_bytes()
                    .to_vec()
            })
            .collect();
        let measure = peer_writer.current_snapshot().budget_measure().unwrap();

        // Exact 100% SnapshotBytes hard limit:
        {
            let _guard = budget_override(Budgets {
                bytes: measure.bytes,
                ..Budgets::HARD
            });
            let mut byte_capped = DocumentRuntime::new(pred_doc, pred_scope, local);
            for ch in &changes {
                byte_capped.apply_change_deferred_hash(ch).unwrap();
            }
            assert!(byte_capped.check_budget(BudgetLimit::Hard).is_ok());
            byte_capped.seal(succ_doc, succ_scope).unwrap();
            let seeded = byte_capped
                .seed_successor(succ_doc, succ_scope, local)
                .unwrap();
            let succ_measure = seeded.runtime.current_snapshot().budget_measure().unwrap();
            assert!(
                succ_measure.bytes < measure.bytes,
                "clean genesis drops deleted-run overhead ({} < {})",
                succ_measure.bytes,
                measure.bytes
            );
        }

        // Exact 100% SnapshotValues hard limit:
        {
            let _guard = budget_override(Budgets {
                values: measure.values,
                ..Budgets::HARD
            });
            let mut val_capped = DocumentRuntime::new(pred_doc, pred_scope, local);
            for ch in &changes {
                val_capped.apply_change_deferred_hash(ch).unwrap();
            }
            assert!(val_capped.check_budget(BudgetLimit::Hard).is_ok());
            val_capped.seal(succ_doc, succ_scope).unwrap();
            let seeded = val_capped
                .seed_successor(succ_doc, succ_scope, local)
                .unwrap();
            let succ_measure = seeded.runtime.current_snapshot().budget_measure().unwrap();
            assert!(
                succ_measure.values < measure.values,
                "clean genesis drops historical value overhead ({} < {})",
                succ_measure.values,
                measure.values
            );
        }
    }
}

#[test]
fn seed_successor_preserves_full_plate_parity_document_and_empty_predecessor_lineage() {
    let pred_doc = doc_id(0x51);
    let pred_scope = scope_id(0x52);
    let succ_doc = doc_id(0x61);
    let succ_scope = scope_id(0x62);
    let author_a = actor("0000000000000000000000000000000a");
    let author_b = actor("0000000000000000000000000000000b");
    let succ_actor = actor("0000000000000000000000000000000c");

    // Empty predecessor case: sequence 1 exists with MergeBarrier + predecessor lineage!
    {
        let empty = DocumentRuntime::new(pred_doc, pred_scope, author_a);
        assert_eq!(empty.genesis_predecessor_link(), None);
        let seeded_empty = empty
            .seed_successor(succ_doc, succ_scope, succ_actor)
            .unwrap();
        assert_eq!(seeded_empty.seed_changes.len(), 1);
        assert_eq!(
            seeded_empty.seed_changes[0].body().operations(),
            &[Operation::MergeBarrier]
        );
        assert_eq!(
            seeded_empty.runtime.genesis_predecessor_link(),
            Some(PredecessorLink {
                predecessor_document_id: pred_doc,
                predecessor_scope_id: pred_scope,
                predecessor_state_hash: empty.state_hash().unwrap(),
                predecessor_heads: BTreeSet::new(),
            })
        );
        let snap_frag = seeded_empty
            .runtime
            .current_snapshot()
            .snapshot_blob_fragment()
            .unwrap();
        Snapshot::decode_canonical(snap_frag.as_bytes()).unwrap();
    }

    // Full Plate-parity predecessor document:
    let mut pred = DocumentRuntime::new(pred_doc, pred_scope, author_a);

    // 1. Custom 131 definitions: `app.callout-card` (live) and `app.unused-widget` (uninstantiated -> preserved by default).
    let (live_manifest, live_def_key) = custom_callout_manifest("app.callout-card");
    let (unused_manifest, _unused_def_key) = custom_callout_manifest("app.unused-widget");
    pred.transact(
        TransactionMetadata::default(),
        &[Command::AppendRegistryDefinitions {
            definitions: vec![live_manifest, unused_manifest],
        }],
    )
    .unwrap();

    // 2. Root text with multi-chunk UTF-8 (> 262,144 bytes, multi-byte 'é' straddling boundary),
    //    literal U+FFFC scalar in ordinary text, AND InlineKind::Mention + InlineKind::Date!
    let chunk_a = format!("{}é", "x".repeat(MAX_INSERT_RUN_BYTES_V1 - 1)); // 262,145 bytes -> > 1 chunk when combined!
    let chunk_b = " tail with literal \u{FFFC} object char and marks";
    let root_text = super::seed_root(&mut pred, &chunk_a[..140_000]);
    pred.transact(
        TransactionMetadata::default(),
        &[Command::InsertText {
            text_id: root_text,
            scalar_index: 140_000,
            text: format!("{}{}", &chunk_a[140_000..], chunk_b),
        }],
    )
    .unwrap();
    let root_len_before_inlines = pred.text(root_text).unwrap().scalar_len();
    pred.transact(
        TransactionMetadata::default(),
        &[
            Command::InsertInline {
                text_id: root_text,
                scalar_index: 2,
                kind: InlineKind::Mention,
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("ref".into()),
                    CanonicalValue::Text("user:ana".into()),
                )]),
            },
            Command::InsertInline {
                text_id: root_text,
                scalar_index: root_len_before_inlines + 1,
                kind: InlineKind::Date,
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("value".into()),
                    CanonicalValue::Text("2026-11-23".into()),
                )]),
            },
        ],
    )
    .unwrap();

    // 3. Custom component `app.callout-card` attached at ScopeRoot with required+immutable `tone`,
    //    optional `subtitle`, `profile_map` `tags`, and rich owned text `body` carrying Expanding,
    //    Fixed, and Explicit marks!
    let callout_commit = pred
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: live_def_key.clone(),
                initial_fields: BTreeMap::from([
                    ("tone".to_owned(), CanonicalValue::Text("warn".into())),
                    (
                        "subtitle".to_owned(),
                        CanonicalValue::Text("Important notice".into()),
                    ),
                ]),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let callout_id = match &callout_commit.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected component: {other:?}"),
    };
    let callout_body = match &callout_commit.created[1] {
        CreatedIdentity::Text(id) => *id,
        other => panic!("expected owned text: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[
            Command::AttachComponent {
                component_id: callout_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
            Command::SetField {
                component_id: callout_id,
                field: "tags".into(),
                key: Some("priority".into()),
                value: MarkValue::Set(CanonicalValue::Text("p0".into())),
            },
            Command::InsertText {
                text_id: callout_body,
                scalar_index: 0,
                text: "alpha beta gamma delta".into(),
            },
            // Expanding on "alpha" [0, 5)
            Command::SetMark {
                text_id: callout_body,
                start_scalar: 0,
                end_scalar: 5,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Expanding,
            },
            // Fixed on "beta" [6, 10)
            Command::SetMark {
                text_id: callout_body,
                start_scalar: 6,
                end_scalar: 10,
                key: "core.italic".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        ],
    )
    .unwrap();
    // Explicit (BeforeConcurrent, BeforeConcurrent) on "gamma" [11, 16) via AnchoredTextCommand!
    let explicit_start = pred
        .anchor_at(callout_body, 11, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    let explicit_end = pred
        .anchor_at(callout_body, 16, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    pred.transact(
        TransactionMetadata::default(),
        &[Command::AnchoredText(Box::new(
            AnchoredTextCommand::SetMark {
                range: TextRange {
                    start: explicit_start,
                    end: explicit_end,
                },
                key: "core.underline".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Explicit,
            },
        ))],
    )
    .unwrap();

    // 4. `core.table` with 3 columns (`col_a`, `col_b`, `col_deleted`), 1 row with `cell_attributes`
    //    for all 3 columns (then `col_deleted` is tombstoned!), and paragraphs inside `cell:<col_a>`
    //    and `cell:<col_b>`!
    let create_official =
        |type_id: &str, fields: Vec<(&str, CanonicalValue)>| Command::CreateComponent {
            definition: official_pinned(type_id),
            initial_fields: fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            references: BTreeMap::new(),
        };
    let table_id = match pred
        .transact(
            TransactionMetadata::default(),
            &[create_official(
                "core.table",
                vec![("margin_left", CanonicalValue::Text("0".into()))],
            )],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected table: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[Command::AttachComponent {
            component_id: table_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(callout_id),
            after: BlockRef::End,
        }],
    )
    .unwrap();

    let col_a = match pred
        .transact(
            TransactionMetadata::default(),
            &[create_official(
                "core.table-column",
                vec![("width", CanonicalValue::Text("120".into()))],
            )],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected col_a: {other:?}"),
    };
    let col_b = match pred
        .transact(
            TransactionMetadata::default(),
            &[create_official("core.table-column", vec![])],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected col_b: {other:?}"),
    };
    let col_deleted = match pred
        .transact(
            TransactionMetadata::default(),
            &[create_official("core.table-column", vec![])],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected col_deleted: {other:?}"),
    };
    let cols_slot = PlacementTarget::ComponentSlot {
        parent: table_id,
        slot: "columns".into(),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[
            Command::AttachComponent {
                component_id: col_a,
                target: cols_slot.clone(),
                before: BlockRef::Start,
                after: BlockRef::End,
            },
            Command::AttachComponent {
                component_id: col_b,
                target: cols_slot.clone(),
                before: BlockRef::Component(col_a),
                after: BlockRef::End,
            },
            Command::AttachComponent {
                component_id: col_deleted,
                target: cols_slot,
                before: BlockRef::Component(col_b),
                after: BlockRef::End,
            },
        ],
    )
    .unwrap();

    let row_id = match pred
        .transact(
            TransactionMetadata::default(),
            &[create_official(
                "core.table-row",
                vec![("height", CanonicalValue::Text("28".into()))],
            )],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected row: {other:?}"),
    };
    let cell_para_commit = pred
        .transact(
            TransactionMetadata::default(),
            &[create_official("core.paragraph", vec![])],
        )
        .unwrap();
    let cell_para = match &cell_para_commit.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected cell para: {other:?}"),
    };
    let cell_para_text = match &cell_para_commit.created[1] {
        CreatedIdentity::Text(id) => *id,
        other => panic!("expected cell para text: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[
            Command::AttachComponent {
                component_id: row_id,
                target: PlacementTarget::ComponentSlot {
                    parent: table_id,
                    slot: "rows".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
            Command::AttachComponent {
                component_id: cell_para,
                target: PlacementTarget::ComponentSlot {
                    parent: row_id,
                    slot: format!("cell:{}", col_a.to_hex()),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
            Command::InsertText {
                text_id: cell_para_text,
                scalar_index: 0,
                text: "cell A1".into(),
            },
            Command::SetField {
                component_id: row_id,
                field: "cell_attributes".into(),
                key: Some(col_a.to_hex()),
                value: MarkValue::Set(CanonicalValue::Map(vec![(
                    CanonicalValue::Text("header".into()),
                    CanonicalValue::Bool(true),
                )])),
            },
            Command::SetField {
                component_id: row_id,
                field: "cell_attributes".into(),
                key: Some(col_deleted.to_hex()),
                value: MarkValue::Set(CanonicalValue::Map(vec![(
                    CanonicalValue::Text("header".into()),
                    CanonicalValue::Bool(false),
                )])),
            },
            // Now tombstone `col_deleted` so `row_id`'s `cell_attributes` has a stale deleted-column key!
            Command::TombstoneComponent {
                component_id: col_deleted,
            },
        ],
    )
    .unwrap();

    // 5. Datasets + StrongLocal views:
    //    - `detached_dataset`: Detached `core.dataset` referenced by Attached `core.table-view`.
    //    - `tombstoned_dataset`: Tombstoned `core.dataset` referenced by Attached `core.chart-view`.
    //    - `unreferenced_detached` & `unreferenced_tombstoned`: garbage-collected!
    let fields = vec![
        DatasetField {
            field_id: "label".into(),
            field_type: DatasetFieldType::Text,
        },
        DatasetField {
            field_id: "score".into(),
            field_type: DatasetFieldType::Int,
        },
    ];
    let detached_dataset = match pred
        .transact(
            TransactionMetadata::default(),
            &[pred.dataset_command(&fields)],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected dataset: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[
            Command::SetField {
                component_id: detached_dataset,
                field: DATASET_CELLS.into(),
                key: Some(dataset_cell_key("r1", "label").unwrap()),
                value: MarkValue::Set(CanonicalValue::Text("Q1".into())),
            },
            Command::SetField {
                component_id: detached_dataset,
                field: DATASET_CELLS.into(),
                key: Some(dataset_cell_key("r1", "score").unwrap()),
                value: MarkValue::Set(CanonicalValue::Int(42)),
            },
        ],
    )
    .unwrap();
    let table_view_id = match pred
        .transact(
            TransactionMetadata::default(),
            &[pred.table_view_command(detached_dataset)],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected table_view: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[Command::AttachComponent {
            component_id: table_view_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(table_id),
            after: BlockRef::End,
        }],
    )
    .unwrap();

    let tombstoned_dataset = match pred
        .transact(
            TransactionMetadata::default(),
            &[pred.dataset_command(&fields)],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected dataset: {other:?}"),
    };
    let chart_view_id = match pred
        .transact(
            TransactionMetadata::default(),
            &[pred.chart_view_command(tombstoned_dataset, "label", "score")],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected chart_view: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[
            Command::AttachComponent {
                component_id: tombstoned_dataset,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(table_view_id),
                after: BlockRef::End,
            },
            Command::TombstoneComponent {
                component_id: tombstoned_dataset,
            },
            Command::AttachComponent {
                component_id: chart_view_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(table_view_id),
                after: BlockRef::End,
            },
        ],
    )
    .unwrap();

    // Unreferenced detached & tombstoned blocks (must be dropped by seed_successor).
    let unreferenced_detached = match pred
        .transact(
            TransactionMetadata::default(),
            &[create_official("core.paragraph", vec![])],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected para: {other:?}"),
    };
    let unreferenced_tombstoned = match pred
        .transact_block(TextBlockKind::Paragraph, 0)
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Component(id) => id,
        other => panic!("expected para: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent {
            component_id: unreferenced_tombstoned,
        }],
    )
    .unwrap();

    // 6. Comment threads:
    //    - Thread 1 (`open`): authored via remote `ChangeRecord` where `created_by != messages[0].author`,
    //      plus a reply from `author_a`!
    //    - Thread 2 (`resolved`): created via `Command::CreateComment`, replied to, and resolved!
    let start_anchor = pred
        .anchor_at(callout_body, 0, AnchorAssociation::AfterConcurrent)
        .unwrap();
    let end_anchor = pred
        .anchor_at(callout_body, 5, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    let b_op = OperationId::new(author_b, 1, 0).unwrap();
    let distinct_comment_id = comment_id_for_create(b_op).unwrap();
    let b_body = ChangeBody::new(ChangeBodyInit {
        document_id: pred_doc,
        scope_id: pred_scope,
        actor_id: author_b,
        actor_sequence: 1,
        dependencies: pred.graph().version().heads.iter().copied().collect(),
        transaction_id: collab_types::TransactionId::from_bytes([0x77; 16]),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::CommentCreate(CommentCreate {
            anchor: TextRange {
                start: start_anchor,
                end: end_anchor,
            },
            status: CommentStatus::Open,
            message: CommentMessage {
                author: MetadataValue::Text("imported-writer".into()),
                body: "First message from imported writer".into(),
            },
            quoted_context: Some("alpha".into()),
            created_by: MetadataValue::Text("thread-moderator".into()),
        })],
    })
    .unwrap();
    let b_rec = ChangeRecord::from_body(b_body).unwrap();
    pred.apply_change(b_rec.canonical_bytes()).unwrap();
    pred.transact(
        TransactionMetadata::default(),
        &[Command::AppendComment {
            comment_id: distinct_comment_id,
            body: "Follow-up reply".into(),
            author: MetadataValue::Text("ana".into()),
        }],
    )
    .unwrap();

    let resolved_comment_id = match pred
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateTextComment {
                text_id: callout_body,
                start_scalar: 6,
                end_scalar: 10,
                body: "Check beta".into(),
                created_by: MetadataValue::Text("ana".into()),
                quoted_context: None,
            }],
        )
        .unwrap()
        .created
        .into_iter()
        .next()
        .unwrap()
    {
        CreatedIdentity::Comment(id) => id,
        other => panic!("expected comment: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[Command::SetCommentStatus {
            comment_id: resolved_comment_id,
            status: CommentStatus::Resolved,
        }],
    )
    .unwrap();

    // Seal predecessor and seed successor via BOTH `DocumentRuntime::seed_successor` and
    // `seed_successor_from_snapshot`!
    pred.seal(succ_doc, succ_scope).unwrap();
    let pred_snapshot = pred.current_snapshot();
    let seeded = pred
        .seed_successor(succ_doc, succ_scope, succ_actor)
        .unwrap();
    let seeded_from_snap =
        seed_successor_from_snapshot(&pred_snapshot, succ_doc, succ_scope, succ_actor).unwrap();

    assert_eq!(
        seeded.seed_actor_id,
        derive_successor_seed_actor(
            pred_doc,
            pred_scope,
            pred.state_hash().unwrap(),
            succ_doc,
            succ_scope
        )
    );
    assert_eq!(
        seeded
            .seed_changes
            .iter()
            .map(ChangeRecord::id)
            .collect::<Vec<_>>(),
        seeded_from_snap
            .seed_changes
            .iter()
            .map(ChangeRecord::id)
            .collect::<Vec<_>>(),
        "seed_successor and seed_successor_from_snapshot must emit identical deterministic seed changes"
    );
    assert_eq!(
        seeded.runtime.state_hash().unwrap(),
        seeded_from_snap.runtime.state_hash().unwrap()
    );
    assert_eq!(
        seeded.runtime.genesis_predecessor_link(),
        Some(seeded.predecessor.clone())
    );
    Snapshot::decode_canonical(
        seeded
            .runtime
            .current_snapshot()
            .snapshot_blob_fragment()
            .unwrap()
            .as_bytes(),
    )
    .unwrap();

    // Both custom definitions are carried forward by default; unreferenced detached/tombstoned blocks were dropped!
    let official_count = ComponentRegistry::official().definitions().count();
    assert_eq!(
        seeded.runtime.budget_usage().definitions,
        official_count + 2
    );
    assert!(!seeded.id_map.components.contains_key(&col_deleted));
    assert!(!seeded
        .id_map
        .components
        .contains_key(&unreferenced_detached));
    assert!(!seeded
        .id_map
        .components
        .contains_key(&unreferenced_tombstoned));

    // Detached StrongLocal dataset stays Detached and its table_projection matches!
    let new_detached_ds = seeded.id_map.components[&detached_dataset];
    let new_table_view = seeded.id_map.components[&table_view_id];
    assert_eq!(
        seeded
            .runtime
            .component_view(new_detached_ds)
            .unwrap()
            .lifecycle,
        ComponentLifecycleState::Detached
    );
    let pred_proj = pred.table_projection(table_view_id).unwrap();
    let succ_proj = seeded.runtime.table_projection(new_table_view).unwrap();
    assert_eq!(succ_proj.fields, pred_proj.fields);
    assert_eq!(succ_proj.rows, pred_proj.rows);
    assert_eq!(
        succ_proj.rows[0]
            .cells
            .iter()
            .find_map(|(k, v)| (k == "score").then_some(v.clone()))
            .flatten(),
        Some(DatasetCellValue::Int(42))
    );

    // Tombstoned StrongLocal dataset stays Tombstoned in successor so StrongLocal holds!
    let new_tombstoned_ds = seeded.id_map.components[&tombstoned_dataset];
    let new_chart_view = seeded.id_map.components[&chart_view_id];
    assert_eq!(
        seeded
            .runtime
            .component_view(new_tombstoned_ds)
            .unwrap()
            .lifecycle,
        ComponentLifecycleState::Tombstoned
    );
    assert_eq!(
        seeded
            .runtime
            .generic_reference_state(new_chart_view, "source")
            .unwrap(),
        Some(ReferenceResolutionState::Tombstoned)
    );

    // Table columns, cell:<col_hex> slot family, and row cell_attributes remapping + stale-key drop!
    let new_table = seeded.id_map.components[&table_id];
    let new_col_a = seeded.id_map.components[&col_a];
    let new_col_b = seeded.id_map.components[&col_b];
    let new_row = seeded.id_map.components[&row_id];
    let new_cell_para = seeded.id_map.components[&cell_para];
    assert_eq!(
        seeded
            .runtime
            .children_view(&PlacementTarget::ComponentSlot {
                parent: new_table,
                slot: "columns".into(),
            })
            .unwrap(),
        vec![new_col_a, new_col_b]
    );
    assert_eq!(
        seeded
            .runtime
            .children_view(&PlacementTarget::ComponentSlot {
                parent: new_row,
                slot: format!("cell:{}", new_col_a.to_hex()),
            })
            .unwrap(),
        vec![new_cell_para]
    );
    let row_comp = seeded.runtime.generic_component(new_row).unwrap();
    assert!(row_comp
        .visible_map_value("cell_attributes", &new_col_a.to_hex())
        .is_some());
    assert!(
        row_comp
            .visible_map_value("cell_attributes", &col_deleted.to_hex())
            .is_none(),
        "stale deleted column key must be dropped from cell_attributes"
    );

    // Multi-chunk root text, literal U+FFFC, and inline atoms match identically!
    let new_root_text = seeded.id_map.texts[&root_text];
    let pred_root_view = pred.text_view(root_text).unwrap();
    let succ_root_view = seeded.runtime.text_view(new_root_text).unwrap();
    assert_eq!(succ_root_view.visible, pred_root_view.visible);
    assert_eq!(succ_root_view.inlines, pred_root_view.inlines);
    assert_eq!(succ_root_view.inlines.len(), 2);

    // Comment views preserve created_by != messages[0].author, quoted_context, status, and K6 order!
    let new_distinct_comment = seeded.id_map.comments[&distinct_comment_id];
    let pred_c1 = pred.comment_view(distinct_comment_id).unwrap();
    let succ_c1 = seeded.runtime.comment_view(new_distinct_comment).unwrap();
    assert_eq!(
        succ_c1.created_by,
        MetadataValue::Text("thread-moderator".into())
    );
    assert_eq!(
        succ_c1.messages[0].1.author,
        MetadataValue::Text("imported-writer".into())
    );
    assert_eq!(succ_c1.messages.len(), 2);
    assert_eq!(
        succ_c1
            .messages
            .iter()
            .map(|(_, m)| m.clone())
            .collect::<Vec<_>>(),
        pred_c1
            .messages
            .iter()
            .map(|(_, m)| m.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(succ_c1.quoted_context, pred_c1.quoted_context);
    assert_eq!((succ_c1.start, succ_c1.end), (pred_c1.start, pred_c1.end));

    let new_resolved_comment = seeded.id_map.comments[&resolved_comment_id];
    assert_eq!(
        seeded
            .runtime
            .comment_view(new_resolved_comment)
            .unwrap()
            .status,
        CommentStatus::Resolved
    );

    // Mark boundary associations (`Expanding`, `Fixed`, `Explicit`) behave identically when
    // inserting at boundaries in successor!
    let new_callout_body = seeded.id_map.texts[&callout_body];
    let mut succ_probe = seeded.runtime.clone().into_fresh_projection();
    // Insert "X" at 0 (start of Expanding bold [0,5)), "Y" at 6+1=7 (start of Fixed italic),
    // and "Z" at 11+2=13 (start of Explicit BeforeConcurrent underline) + "W" at end of Explicit!
    succ_probe
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: new_callout_body,
                scalar_index: 0,
                text: "X".into(),
            }],
        )
        .unwrap();
    // Expanding [0,5) -> now covers [0,6) ("Xalpha")!
    assert_eq!(
        succ_probe
            .projected_mark_ranges(new_callout_body, "core.bold")
            .unwrap(),
        vec![(0, 6, CanonicalValue::Bool(true))]
    );
    // Insert "Y" at start of Fixed italic (currently [7, 11)): Fixed does NOT expand left -> [8, 12)!
    succ_probe
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: new_callout_body,
                scalar_index: 7,
                text: "Y".into(),
            }],
        )
        .unwrap();
    assert_eq!(
        succ_probe
            .projected_mark_ranges(new_callout_body, "core.italic")
            .unwrap(),
        vec![(8, 12, CanonicalValue::Bool(true))]
    );
    // Explicit (BeforeConcurrent, BeforeConcurrent) on "gamma" (currently [13, 18)):
    // typing at 13 expands left -> [13, 19); typing at 19 stays outside right -> still [13, 19)!
    succ_probe
        .transact(
            TransactionMetadata::default(),
            &[
                Command::InsertText {
                    text_id: new_callout_body,
                    scalar_index: 13,
                    text: "L".into(),
                },
                Command::InsertText {
                    text_id: new_callout_body,
                    scalar_index: 19,
                    text: "R".into(),
                },
            ],
        )
        .unwrap();
    assert_eq!(
        succ_probe
            .projected_mark_ranges(new_callout_body, "core.underline")
            .unwrap(),
        vec![(13, 19, CanonicalValue::Bool(true))]
    );
}

#[test]
fn plan_and_apply_refused_changes_and_commands_preserve_intent_across_concurrent_edits_and_undo() {
    let pred_doc = doc_id(0x71);
    let pred_scope = scope_id(0x72);
    let succ_doc = doc_id(0x81);
    let succ_scope = scope_id(0x82);
    let alice = actor("000000000000000000000000000000a1");
    let bob = actor("000000000000000000000000000000b2");
    let carol = actor("000000000000000000000000000000c3");
    let alice_succ = actor("000000000000000000000000000000a2");

    // Base state shared by Alice and Bob (`S_base`):
    // - `unused_callout_def` appended in predecessor registry, 0 live instances in `S_sealed`!
    // - `p_main`: paragraph `"Hello world"`
    // - `p_victim`: paragraph that Bob will tombstone before sealing (`TargetTombstoned` test)
    // - `p_restore`: paragraph that Bob tombstones in `S_base` and Alice explicitly `Restore`s!
    let (unused_manifest, unused_def_key) = custom_callout_manifest("app.unused-callout");
    let mut base = DocumentRuntime::new(pred_doc, pred_scope, bob);
    base.transact(
        TransactionMetadata::default(),
        &[Command::AppendRegistryDefinitions {
            definitions: vec![unused_manifest],
        }],
    )
    .unwrap();
    let p_main_commit = base.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let p_main = match &p_main_commit.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected component: {other:?}"),
    };
    let p_main_text = match &p_main_commit.created[1] {
        CreatedIdentity::Text(id) => *id,
        other => panic!("expected text: {other:?}"),
    };
    base.transact(
        TransactionMetadata::default(),
        &[Command::InsertText {
            text_id: p_main_text,
            scalar_index: 0,
            text: "Hello world".into(),
        }],
    )
    .unwrap();

    let p_victim_commit = base.transact_block(TextBlockKind::Paragraph, 1).unwrap();
    let p_victim = match &p_victim_commit.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected component: {other:?}"),
    };
    let p_victim_text = match &p_victim_commit.created[1] {
        CreatedIdentity::Text(id) => *id,
        other => panic!("expected text: {other:?}"),
    };
    base.transact(
        TransactionMetadata::default(),
        &[Command::InsertText {
            text_id: p_victim_text,
            scalar_index: 0,
            text: "victim".into(),
        }],
    )
    .unwrap();

    let p_restore_commit = base.transact_block(TextBlockKind::Paragraph, 2).unwrap();
    let p_restore = match &p_restore_commit.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected component: {other:?}"),
    };
    let p_restore_text = match &p_restore_commit.created[1] {
        CreatedIdentity::Text(id) => *id,
        other => panic!("expected text: {other:?}"),
    };
    base.transact(
        TransactionMetadata::default(),
        &[
            Command::InsertText {
                text_id: p_restore_text,
                scalar_index: 0,
                text: "restored block".into(),
            },
            Command::TombstoneComponent {
                component_id: p_restore,
            },
        ],
    )
    .unwrap();

    // Alice syncs `S_base` and commits `c1_accepted` (which reaches `S_sealed` before sealing!),
    // then goes offline and authors refused changes `c2..c6`!
    let mut alice_local =
        DocumentRuntime::from_snapshot(base.current_snapshot().validate().unwrap(), alice).unwrap();
    let c1_accepted = alice_local
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: p_main_text,
                scalar_index: 11,
                text: "!".into(),
            }],
        )
        .unwrap();
    base.apply_change(&c1_accepted.outbound_change).unwrap();

    // Concurrent peer edits in predecessor (`S_base -> S_sealed`):
    // Bob prepends `"BOB_PRE: "` at scalar 0 of `p_main_text` AND tombstones `p_victim`, then seals!
    base.transact(
        TransactionMetadata::default(),
        &[
            Command::InsertText {
                text_id: p_main_text,
                scalar_index: 0,
                text: "BOB_PRE: ".into(),
            },
            Command::TombstoneComponent {
                component_id: p_victim,
            },
        ],
    )
    .unwrap();
    base.seal(succ_doc, succ_scope).unwrap();
    let sealed_snapshot = base.current_snapshot();

    // Meanwhile Alice (still at `Hello world!` without Bob's `"BOB_PRE: "` or `p_victim` tombstone):
    // - `c2`: types `'a'`, `'b'`, `'c'` at index 5 (right after `"Hello"`), then backspaces `'b'` -> `"ac"`!
    let c2_a = alice_local
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: p_main_text,
                scalar_index: 5,
                text: "a".into(),
            }],
        )
        .unwrap();
    let c2_b = alice_local
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: p_main_text,
                scalar_index: 6,
                text: "b".into(),
            }],
        )
        .unwrap();
    let c2_c = alice_local
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: p_main_text,
                scalar_index: 7,
                text: "c".into(),
            }],
        )
        .unwrap();
    let c2_bs = alice_local
        .transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id: p_main_text,
                start_scalar: 6,
                end_scalar: 7,
            }],
        )
        .unwrap();
    assert_eq!(alice_local.visible_text(p_main_text), "Helloac world!");

    // - `c3`: inserts inline Mention after `"ac"` (index 7), marks `"world"` (`[8, 13)` -> now `[9, 14)` after inline) bold,
    //         and creates + replies + resolves a comment on `"Hello"` (`[0, 5)`), WHILE ALSO trying to edit `p_victim`
    //         (which Bob tombstoned in `S_sealed` -> `TargetTombstoned` in `skipped`, sibling edits preserved!).
    let c3 = alice_local
        .transact(
            TransactionMetadata::default(),
            &[
                Command::InsertInline {
                    text_id: p_main_text,
                    scalar_index: 7,
                    kind: InlineKind::Mention,
                    value: CanonicalValue::Map(vec![(
                        CanonicalValue::Text("ref".into()),
                        CanonicalValue::Text("user:alice".into()),
                    )]),
                },
                Command::SetMark {
                    text_id: p_main_text,
                    start_scalar: 9,
                    end_scalar: 14,
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Fixed,
                },
                Command::CreateTextComment {
                    text_id: p_main_text,
                    start_scalar: 0,
                    end_scalar: 5,
                    body: "Greeting comment".into(),
                    created_by: MetadataValue::Text("alice".into()),
                    quoted_context: Some("Hello".into()),
                },
                Command::InsertText {
                    text_id: p_victim_text,
                    scalar_index: 6,
                    text: " lost".into(),
                },
            ],
        )
        .unwrap();
    let alice_comment = match &c3.created[0] {
        CreatedIdentity::Comment(id) => *id,
        other => panic!("expected comment: {other:?}"),
    };
    let c4 = alice_local
        .transact(
            TransactionMetadata::default(),
            &[
                Command::AppendComment {
                    comment_id: alice_comment,
                    body: "Confirmed".into(),
                    author: MetadataValue::Text("alice".into()),
                },
                Command::SetCommentStatus {
                    comment_id: alice_comment,
                    status: CommentStatus::Resolved,
                },
            ],
        )
        .unwrap();

    // - `c5`: instantiates `unused_def_key` (`app.unused-callout`, which had 0 live instances in `S_sealed`!),
    //         attaches it after `p_main`, writes its owned text, AND explicitly `RestoreComponent`s `p_restore`!
    let c5_create = alice_local
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: unused_def_key.clone(),
                initial_fields: BTreeMap::from([(
                    "tone".to_owned(),
                    CanonicalValue::Text("info".into()),
                )]),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let new_callout = match &c5_create.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected component: {other:?}"),
    };
    let new_callout_text = match &c5_create.created[1] {
        CreatedIdentity::Text(id) => *id,
        other => panic!("expected text: {other:?}"),
    };
    let c5_place = alice_local
        .transact(
            TransactionMetadata::default(),
            &[
                Command::AttachComponent {
                    component_id: new_callout,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(p_main),
                    after: BlockRef::Component(p_victim),
                },
                Command::InsertText {
                    text_id: new_callout_text,
                    scalar_index: 0,
                    text: "offline callout body".into(),
                },
                Command::RestoreComponent {
                    component_id: p_restore,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(new_callout),
                    after: BlockRef::Component(p_victim),
                },
            ],
        )
        .unwrap();

    // Compile refused changes — INCLUDING already-accepted `c1_accepted` at index 0!
    let refused_batch = vec![
        c1_accepted.outbound_change.clone(),
        c2_a.outbound_change.clone(),
        c2_b.outbound_change.clone(),
        c2_c.outbound_change.clone(),
        c2_bs.outbound_change.clone(),
        c3.outbound_change.clone(),
        c4.outbound_change.clone(),
        c5_create.outbound_change.clone(),
        c5_place.outbound_change.clone(),
    ];
    let plan =
        plan_refused_changes_reapplication(&sealed_snapshot, succ_doc, succ_scope, &refused_batch)
            .unwrap();

    // `c1_accepted` was skipped as `NoOp` (not in `source_change_ids`), and `p_victim` edit was skipped as `TargetTombstoned`!
    assert!(!plan.source_change_ids.contains(&c1_accepted.change_id));
    assert!(plan
        .skipped
        .iter()
        .any(|s| { s.source_index == 0 && s.reason == ReapplySkipReason::NoOp }));
    assert!(plan
        .skipped
        .iter()
        .any(|s| { s.reason == ReapplySkipReason::TargetTombstoned }));

    // Canonical CBOR round-trip of the compiled plan!
    let encoded_plan = encode_successor_reapply_plan(&plan).unwrap();
    let decoded_plan = decode_successor_reapply_plan(&encoded_plan).unwrap();
    assert_eq!(decoded_plan, plan);

    // Seed successor `S_succ` from `sealed_snapshot`, THEN apply a concurrent peer edit in successor
    // (`S_succ -> S_succ'`: Carol prepends `"CAROL_SUCC: "` at index 0 of `succ_main_text`!) BEFORE
    // Alice applies `decoded_plan`!
    let seeded =
        seed_successor_from_snapshot(&sealed_snapshot, succ_doc, succ_scope, alice_succ).unwrap();
    let succ_main_text = seeded.id_map.texts[&p_main_text];
    let mut succ = seeded.runtime;

    let mut carol_succ =
        DocumentRuntime::from_snapshot(succ.current_snapshot().validate().unwrap(), carol).unwrap();
    let carol_edit = carol_succ
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: succ_main_text,
                scalar_index: 0,
                text: "CAROL_SUCC: ".into(),
            }],
        )
        .unwrap();
    succ.apply_change(&carol_edit.outbound_change).unwrap();
    assert_eq!(
        succ.visible_text(succ_main_text),
        "CAROL_SUCC: BOB_PRE: Hello world!"
    );
    let hash_before_reapply = succ.state_hash().unwrap();

    // Wrong target document/scope is rejected with InvalidRange.
    let mut wrong_runtime = DocumentRuntime::new(doc_id(0x99), succ_scope, alice_succ);
    assert_eq!(
        wrong_runtime
            .apply_reapply_plan(&decoded_plan, TransactionMetadata::default())
            .unwrap_err(),
        CollabError::InvalidRange
    );

    // Apply `decoded_plan` on `succ` as an undoable atomic transaction (< 512 steps -> 1 commit)!
    let outcomes = succ
        .apply_reapply_plan(
            &decoded_plan,
            TransactionMetadata {
                undoable: true,
                ..TransactionMetadata::default()
            },
        )
        .unwrap();
    assert_eq!(
        outcomes.len(),
        1,
        "< 512 steps must execute as one single atomic transaction"
    );

    // Verify SeedAnchor prevented ALL offset drift across BOTH Bob's predecessor insert AND Carol's successor insert!
    // "CAROL_SUCC: BOB_PRE: Hello" + "ac" + "\u{FFFC}" + " world!" (with single '!' — `c1_accepted` not duplicated!)
    assert_eq!(
        succ.visible_text(succ_main_text),
        "CAROL_SUCC: BOB_PRE: Helloac\u{FFFC} world!"
    );
    // Bold mark stayed on "world" (starts right after "CAROL_SUCC: BOB_PRE: Helloac\u{FFFC} " = 30..35)!
    let bold_ranges = succ
        .projected_mark_ranges(succ_main_text, "core.bold")
        .unwrap();
    assert_eq!(bold_ranges, vec![(30, 35, CanonicalValue::Bool(true))]);

    // Comment stayed anchored on "Hello" (`21..26`), with reply and `Resolved` status!
    let comment_ids: Vec<_> = succ.comments.keys().copied().collect();
    assert_eq!(comment_ids.len(), 1);
    let cview = succ.comment_view(comment_ids[0]).unwrap();
    assert_eq!((cview.start, cview.end), (21, 26));
    assert_eq!(cview.status, CommentStatus::Resolved);
    assert_eq!(cview.messages.len(), 2);

    // ScopeRoot now holds `[p_main_succ, new_callout_succ, p_restore_succ]`!
    let root_children = succ.children_view(&PlacementTarget::ScopeRoot).unwrap();
    assert_eq!(root_children.len(), 3);
    assert_eq!(root_children[0], seeded.id_map.components[&p_main]);
    let callout_view = succ.component_view(root_children[1]).unwrap();
    assert_eq!(callout_view.definition.type_id, "app.unused-callout");
    let restored_view = succ.component_view(root_children[2]).unwrap();
    assert_eq!(restored_view.definition.type_id, "core.paragraph");
    let collab_history::FieldView::OwnedText(restored_text_id) = restored_view.fields["text"]
    else {
        panic!("expected owned text on restored paragraph");
    };
    assert_eq!(succ.visible_text(restored_text_id), "restored block");

    let hash_after_reapply = succ.state_hash().unwrap();

    // Undo and redo on successor cleanly revert and reapply the plan!
    assert!(succ.undo().unwrap().is_some());
    assert_eq!(
        succ.visible_text(succ_main_text),
        "CAROL_SUCC: BOB_PRE: Hello world!"
    );
    assert_eq!(
        succ.children_view(&PlacementTarget::ScopeRoot).unwrap(),
        vec![seeded.id_map.components[&p_main]]
    );
    assert!(succ.redo().unwrap().is_some());
    assert_eq!(
        succ.visible_text(succ_main_text),
        "CAROL_SUCC: BOB_PRE: Helloac\u{FFFC} world!"
    );
    assert_eq!(
        succ.projected_mark_ranges(succ_main_text, "core.bold")
            .unwrap(),
        vec![(30, 35, CanonicalValue::Bool(true))]
    );
    assert_eq!(
        succ.children_view(&PlacementTarget::ScopeRoot).unwrap(),
        root_children
    );
    let _ = (hash_before_reapply, hash_after_reapply);

    // Now verify `plan_refused_commands_reapplication` + `apply_reapply_plan_gated_deferred_hash`!
    let cmd_valid = encode_host_command(&HostCommand::Transaction(vec![Command::InsertText {
        text_id: p_main_text,
        scalar_index: 9, // right after `"BOB_PRE: "` in `base` (`S_sealed`)!
        text: "CMD_OK ".into(),
    }]))
    .unwrap();
    let cmd_tombstoned = encode_host_command(&HostCommand::Step(Command::InsertText {
        text_id: p_victim_text,
        scalar_index: 0,
        text: "dead".into(),
    }))
    .unwrap();
    let cmd_malformed = vec![0xff, 0x00, 0x01];

    let cmd_plan = plan_refused_commands_reapplication(
        &base,
        succ_doc,
        succ_scope,
        &[cmd_malformed, cmd_tombstoned, cmd_valid],
    )
    .unwrap();
    assert!(cmd_plan
        .skipped
        .iter()
        .any(|s| s.source_index == 0 && s.reason == ReapplySkipReason::InvalidInput));
    assert!(cmd_plan
        .skipped
        .iter()
        .any(|s| s.source_index == 1 && s.reason == ReapplySkipReason::TargetTombstoned));
    assert!(!cmd_plan.steps.is_empty());

    let mut persisted_records = Vec::new();
    let gated_outcomes = succ
        .apply_reapply_plan_gated_deferred_hash::<()>(
            &cmd_plan,
            TransactionMetadata::default(),
            BudgetLimit::Hard,
            false,
            |recs: &[Arc<ChangeRecord>]| {
                persisted_records.extend(recs.iter().map(|r| r.id()));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(gated_outcomes.len(), 1);
    assert_eq!(persisted_records, vec![gated_outcomes[0].change_id]);
    assert_eq!(
        succ.visible_text(succ_main_text),
        "CAROL_SUCC: BOB_PRE: CMD_OK Helloac\u{FFFC} world!"
    );
}

#[test]
fn reapply_plan_preserves_intra_gap_subrange_marks_comments_and_explicit_boundary_parity() {
    let pred_doc = doc_id(0x71);
    let pred_scope = scope_id(0x72);
    let succ_doc = doc_id(0x73);
    let succ_scope = scope_id(0x74);
    let author = actor("0000000000000000000000000000007a");
    let offline_actor = actor("0000000000000000000000000000007b");
    let peer_actor = actor("0000000000000000000000000000007c");
    let apply_actor = actor("0000000000000000000000000000007d");

    // Part 1 (B1): Empty seeded paragraph T_old -> T_new, concurrent peer inserts "PEER" at 0 on
    // T_new, refused offline changes insert "Red " + mention + " Blue" at 0 of T_old, set
    // core.color = "red" on 0..3 and "blue" on 6..10, and create a comment on 6..10.
    let mut pred = DocumentRuntime::new(pred_doc, pred_scope, author);
    let created = pred
        .transact_block(TextBlockKind::Paragraph, 0)
        .unwrap()
        .created;
    let t_old = match created
        .iter()
        .find(|c| matches!(c, CreatedIdentity::Text(_)))
    {
        Some(CreatedIdentity::Text(id)) => *id,
        other => panic!("expected paragraph owned text, got {other:?}"),
    };
    let sealed_snap = pred.current_snapshot();

    let mut offline =
        DocumentRuntime::from_snapshot(sealed_snap.clone().validate().unwrap(), offline_actor)
            .unwrap();
    let refused = vec![
        offline
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: t_old,
                    scalar_index: 0,
                    text: "Red ".into(),
                }],
            )
            .unwrap()
            .outbound_change,
        offline
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertInline {
                    text_id: t_old,
                    scalar_index: 4,
                    kind: InlineKind::Mention,
                    value: cv_map(vec![("ref", CanonicalValue::Text("user:red".into()))]),
                }],
            )
            .unwrap()
            .outbound_change,
        offline
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::InsertText {
                        text_id: t_old,
                        scalar_index: 5,
                        text: " Blue".into(),
                    },
                    Command::SetMark {
                        text_id: t_old,
                        start_scalar: 0,
                        end_scalar: 3,
                        key: "core.color".into(),
                        value: CanonicalValue::Text("red".into()),
                        boundary_mode: MarkBoundaryMode::Fixed,
                    },
                    Command::SetMark {
                        text_id: t_old,
                        start_scalar: 6,
                        end_scalar: 10,
                        key: "core.color".into(),
                        value: CanonicalValue::Text("blue".into()),
                        boundary_mode: MarkBoundaryMode::Fixed,
                    },
                    Command::CreateTextComment {
                        text_id: t_old,
                        start_scalar: 6,
                        end_scalar: 10,
                        body: "Blue range only".into(),
                        created_by: MetadataValue::Text("alice".into()),
                        quoted_context: Some("Blue".into()),
                    },
                ],
            )
            .unwrap()
            .outbound_change,
    ];

    let plan =
        plan_refused_changes_reapplication(&sealed_snap, succ_doc, succ_scope, &refused).unwrap();
    let plan =
        decode_successor_reapply_plan(&encode_successor_reapply_plan(&plan).unwrap()).unwrap();

    let seeded =
        seed_successor_from_snapshot(&sealed_snap, succ_doc, succ_scope, apply_actor).unwrap();
    let t_new = seeded.id_map.texts[&t_old];
    let mut succ = seeded.runtime;

    let mut peer =
        DocumentRuntime::from_snapshot(succ.current_snapshot().validate().unwrap(), peer_actor)
            .unwrap();
    let peer_insert = peer
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: t_new,
                scalar_index: 0,
                text: "PEER".into(),
            }],
        )
        .unwrap();
    succ.apply_change(&peer_insert.outbound_change).unwrap();
    assert_eq!(succ.visible_text(t_new), "PEER");

    succ.apply_reapply_plan(&plan, TransactionMetadata::default())
        .unwrap();
    assert_eq!(succ.visible_text(t_new), "Red \u{FFFC} BluePEER");
    assert_eq!(
        succ.projected_mark_ranges(t_new, "core.color").unwrap(),
        vec![
            (0, 3, CanonicalValue::Text("red".into())),
            (6, 10, CanonicalValue::Text("blue".into())),
        ]
    );
    let comment_ids: Vec<_> = succ.comments.keys().copied().collect();
    assert_eq!(comment_ids.len(), 1);
    let cview = succ.comment_view(comment_ids[0]).unwrap();
    assert_eq!((cview.start, cview.end), (6, 10));

    // Part 2 (B4): Explicit mark boundary parity between DocumentRuntime::apply_reapply_plan and
    // HostCommand::Step(Command::SetMark / Command::ClearMark) execution.
    let mut pred2 = DocumentRuntime::new(pred_doc, pred_scope, author);
    let root2 = super::seed_root(&mut pred2, "Hello world");
    let snap2 = pred2.current_snapshot();

    let mut offline2 =
        DocumentRuntime::from_snapshot(snap2.clone().validate().unwrap(), offline_actor).unwrap();
    let start_explicit = offline2
        .text(root2)
        .unwrap()
        .anchor_at(0, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    let end_explicit = offline2
        .text(root2)
        .unwrap()
        .anchor_at(5, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    let explicit_change = offline2
        .transact(
            TransactionMetadata::default(),
            &[Command::AnchoredText(Box::new(
                AnchoredTextCommand::SetMark {
                    range: TextRange {
                        start: start_explicit,
                        end: end_explicit,
                    },
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Explicit,
                },
            ))],
        )
        .unwrap()
        .outbound_change;

    let explicit_plan =
        plan_refused_changes_reapplication(&snap2, succ_doc, succ_scope, &[explicit_change])
            .unwrap();
    assert!(explicit_plan.steps.iter().any(|step| matches!(
        step,
        collab_history::ReapplyStep::SetMark {
            boundary_mode: MarkBoundaryMode::Explicit,
            ..
        }
    )));

    let seeded2 = seed_successor_from_snapshot(&snap2, succ_doc, succ_scope, apply_actor).unwrap();
    let new_root2 = seeded2.id_map.texts[&root2];
    let mut replica_plan = seeded2.runtime.clone();
    let mut replica_host = seeded2.runtime;

    let plan_commits = replica_plan
        .apply_reapply_plan(&explicit_plan, TransactionMetadata::default())
        .unwrap();
    assert_eq!(plan_commits.len(), 1);

    let host_commit = replica_host
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id: new_root2,
                start_scalar: 0,
                end_scalar: 5,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Explicit,
            }],
        )
        .unwrap();
    assert_eq!(plan_commits[0].change_id, host_commit.change_id);
    assert_eq!(
        replica_plan.state_hash().unwrap(),
        replica_host.state_hash().unwrap()
    );

    // Also verify ClearMark with MarkBoundaryMode::Explicit lowers identically!
    let clear_plan = collab_history::SuccessorReapplyPlan {
        plan_format_version: collab_history::SUCCESSOR_REAPPLY_PLAN_VERSION,
        predecessor_document_id: pred_doc,
        predecessor_scope_id: pred_scope,
        predecessor_state_hash: snap2.state_hash().unwrap(),
        successor_document_id: succ_doc,
        successor_scope_id: succ_scope,
        source_change_ids: Vec::new(),
        steps: vec![collab_history::ReapplyStep::ClearMark {
            text: collab_history::ReapplyIdRef::from_text(new_root2),
            span: explicit_plan
                .steps
                .iter()
                .find_map(|s| match s {
                    collab_history::ReapplyStep::SetMark { span, .. } => Some(span.clone()),
                    _ => None,
                })
                .unwrap(),
            key: "core.bold".into(),
            boundary_mode: MarkBoundaryMode::Explicit,
        }],
        skipped: Vec::new(),
    };
    let clear_plan_commits = replica_plan
        .apply_reapply_plan(&clear_plan, TransactionMetadata::default())
        .unwrap();
    let clear_host_commit = replica_host
        .transact(
            TransactionMetadata::default(),
            &[Command::ClearMark {
                text_id: new_root2,
                start_scalar: 0,
                end_scalar: 5,
                key: "core.bold".into(),
                boundary_mode: MarkBoundaryMode::Explicit,
            }],
        )
        .unwrap();
    assert_eq!(clear_plan_commits[0].change_id, clear_host_commit.change_id);
    assert_eq!(
        replica_plan.state_hash().unwrap(),
        replica_host.state_hash().unwrap()
    );
}

#[test]
fn multi_chunk_reapply_plan_is_all_or_nothing_on_failure() {
    let pred_doc = doc_id(0x81);
    let pred_scope = scope_id(0x82);
    let succ_doc = doc_id(0x83);
    let succ_scope = scope_id(0x84);
    let local = actor("0000000000000000000000000000008a");
    let peer_actor = actor("0000000000000000000000000000008b");

    let mut pred = DocumentRuntime::new(pred_doc, pred_scope, local);
    let pred_root = super::seed_root(&mut pred, "Seed");
    let pred_hash = pred.state_hash().unwrap();
    let seeded = pred.seed_successor(succ_doc, succ_scope, local).unwrap();
    let succ_root = seeded.id_map.texts[&pred_root];
    let mut succ = seeded.runtime;

    let mut peer =
        DocumentRuntime::from_snapshot(succ.current_snapshot().validate().unwrap(), peer_actor)
            .unwrap();

    // Commit one undoable edit on `succ` so undo_stack, state_hash, next_sequence, and root_texts
    // have non-trivial baseline values before the failing multi-chunk plan.
    let c_init = succ
        .transact(
            TransactionMetadata {
                undoable: true,
                ..TransactionMetadata::default()
            },
            &[Command::InsertText {
                text_id: succ_root,
                scalar_index: 4,
                text: " base".into(),
            }],
        )
        .unwrap();
    peer.apply_change(&c_init.outbound_change).unwrap();

    let hash_before = succ.state_hash().unwrap();
    let roots_before = succ.component_kernel.root_texts().count();
    let seq_before = succ.next_sequence;
    let handle_before = succ.next_transaction_handle;
    let rev_before = succ.revision;
    assert!(succ.can_undo());

    // Build 513-step plan: steps 0..512 = CreateRootText, step 512 = out-of-range DeleteText [0, 10]
    // on { step_index: 0, slot: 0 }.
    let mut steps: Vec<collab_history::ReapplyStep> = (0..512)
        .map(|_| collab_history::ReapplyStep::CreateRootText)
        .collect();
    steps.push(collab_history::ReapplyStep::DeleteText {
        text: collab_history::ReapplyIdRef::Created {
            step_index: 0,
            slot: 0,
        },
        span: collab_history::ReapplyTextSpan {
            start: collab_history::ReapplyTextPos::Scalar(0),
            end: collab_history::ReapplyTextPos::Scalar(10),
        },
    });
    let bad_plan = collab_history::SuccessorReapplyPlan {
        plan_format_version: collab_history::SUCCESSOR_REAPPLY_PLAN_VERSION,
        predecessor_document_id: pred_doc,
        predecessor_scope_id: pred_scope,
        predecessor_state_hash: pred_hash,
        successor_document_id: succ_doc,
        successor_scope_id: succ_scope,
        source_change_ids: Vec::new(),
        steps,
        skipped: Vec::new(),
    };
    let bad_plan =
        decode_successor_reapply_plan(&encode_successor_reapply_plan(&bad_plan).unwrap()).unwrap();

    let err = succ
        .apply_reapply_plan(
            &bad_plan,
            TransactionMetadata {
                undoable: true,
                ..TransactionMetadata::default()
            },
        )
        .unwrap_err();
    assert_eq!(err, CollabError::InvalidRange);
    assert_eq!(succ.state_hash().unwrap(), hash_before);
    assert_eq!(succ.component_kernel.root_texts().count(), roots_before);
    assert_eq!(succ.next_sequence, seq_before);
    assert_eq!(succ.next_transaction_handle, handle_before);
    assert_eq!(succ.revision, rev_before);
    assert!(succ.can_undo());

    // Also verify gated persist_batch is NEVER invoked when chunk 2 fails, and when persist_batch
    // returns Err on a valid 513-step plan, `*self` remains 100% untouched!
    let mut persist_invocations = 0usize;
    let gated_err = succ
        .apply_reapply_plan_gated_deferred_hash::<&'static str>(
            &bad_plan,
            TransactionMetadata::default(),
            BudgetLimit::Hard,
            false,
            |_recs| {
                persist_invocations += 1;
                Ok(())
            },
        )
        .unwrap_err();
    assert_eq!(
        gated_err,
        StagedCommitError::Runtime(CollabError::InvalidRange)
    );
    assert_eq!(persist_invocations, 0);

    let valid_513_plan = collab_history::SuccessorReapplyPlan {
        steps: (0..513)
            .map(|_| collab_history::ReapplyStep::CreateRootText)
            .collect(),
        ..bad_plan.clone()
    };
    let mut observed_batch_len = 0usize;
    let persist_err = succ
        .apply_reapply_plan_gated_deferred_hash::<&'static str>(
            &valid_513_plan,
            TransactionMetadata::default(),
            BudgetLimit::Hard,
            false,
            |recs| {
                observed_batch_len = recs.len();
                Err("disk full")
            },
        )
        .unwrap_err();
    assert_eq!(persist_err, StagedCommitError::Persist("disk full"));
    assert_eq!(observed_batch_len, 2);
    assert_eq!(succ.state_hash().unwrap(), hash_before);
    assert_eq!(succ.component_kernel.root_texts().count(), roots_before);
    assert_eq!(succ.next_sequence, seq_before);
    assert!(succ.can_undo());

    // Subsequent valid commit must NOT skip actor_sequence or leave peer with PendingDependencies!
    let c_after = succ
        .transact(
            TransactionMetadata {
                undoable: true,
                ..TransactionMetadata::default()
            },
            &[Command::InsertText {
                text_id: succ_root,
                scalar_index: 9,
                text: "!".into(),
            }],
        )
        .unwrap();
    let apply_res = peer.apply_change(&c_after.outbound_change).unwrap();
    assert_eq!(apply_res.accepted_changes, 1);
    assert_eq!(apply_res.pending_changes, 0);
    assert_eq!(peer.state_hash().unwrap(), succ.state_hash().unwrap());
    assert_eq!(peer.visible_text(succ_root), "Seed base!");
}

#[test]
fn restoring_seeded_tombstoned_strong_local_target_preserves_owned_text_and_fields() {
    let pred_doc = doc_id(0x91);
    let pred_scope = scope_id(0x92);
    let succ_doc = doc_id(0x93);
    let succ_scope = scope_id(0x94);
    let author = actor("0000000000000000000000000000009a");
    let offline_actor = actor("0000000000000000000000000000009b");
    let apply_actor = actor("0000000000000000000000000000009c");

    let target_manifest = cv_map(vec![
        ("manifest_format", CanonicalValue::Int(1)),
        ("type_id", CanonicalValue::Text("app.note-target".into())),
        ("schema_version", CanonicalValue::Int(1)),
        (
            "state_profile",
            CanonicalValue::Text("core.generic.v1".into()),
        ),
        (
            "fields",
            cv_map(vec![
                (
                    "label",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_state".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        ("required", CanonicalValue::Bool(false)),
                        ("immutable", CanonicalValue::Bool(false)),
                        (
                            "value_schema",
                            cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                ("max_bytes", CanonicalValue::Int(4096)),
                            ]),
                        ),
                    ]),
                ),
                (
                    "body",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("owned_resource".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        ("required", CanonicalValue::Bool(true)),
                        ("primitive", CanonicalValue::Text("RText".into())),
                        ("text_policy", CanonicalValue::Text("rich".into())),
                    ]),
                ),
            ]),
        ),
        ("slots", cv_map(vec![])),
        ("commands", CanonicalValue::Array(vec![])),
        ("anchors", CanonicalValue::Array(vec![])),
        ("capabilities", CanonicalValue::Array(vec![])),
        (
            "migration_policy",
            CanonicalValue::Text("explicit_only".into()),
        ),
    ]);
    let target_def = ComponentDefinition::from_manifest(target_manifest.clone()).unwrap();
    let target_pinned = PinnedDefinitionKey {
        type_id: "app.note-target".into(),
        schema_version: 1,
        definition_hash: target_def.hash(),
    };

    let ref_manifest = cv_map(vec![
        ("manifest_format", CanonicalValue::Int(1)),
        ("type_id", CanonicalValue::Text("app.note-ref".into())),
        ("schema_version", CanonicalValue::Int(1)),
        (
            "state_profile",
            CanonicalValue::Text("core.generic.v1".into()),
        ),
        (
            "fields",
            cv_map(vec![(
                "target",
                cv_map(vec![
                    ("kind", CanonicalValue::Text("reference".into())),
                    ("state_class", CanonicalValue::Text("replicated".into())),
                    ("required", CanonicalValue::Bool(true)),
                    (
                        "target_definitions",
                        CanonicalValue::Array(vec![cv_map(vec![
                            ("type_id", CanonicalValue::Text("app.note-target".into())),
                            ("schema_version", CanonicalValue::Int(1)),
                        ])]),
                    ),
                    ("integrity", CanonicalValue::Text("strong_local".into())),
                    ("scope_policy", CanonicalValue::Text("same_scope".into())),
                    ("immutable", CanonicalValue::Bool(true)),
                ]),
            )]),
        ),
        ("slots", cv_map(vec![])),
        ("commands", CanonicalValue::Array(vec![])),
        ("anchors", CanonicalValue::Array(vec![])),
        ("capabilities", CanonicalValue::Array(vec![])),
        (
            "migration_policy",
            CanonicalValue::Text("explicit_only".into()),
        ),
    ]);
    let ref_def = ComponentDefinition::from_manifest(ref_manifest.clone()).unwrap();
    let ref_pinned = PinnedDefinitionKey {
        type_id: "app.note-ref".into(),
        schema_version: 1,
        definition_hash: ref_def.hash(),
    };

    let mut pred = DocumentRuntime::new(pred_doc, pred_scope, author);
    pred.transact(
        TransactionMetadata::default(),
        &[Command::AppendRegistryDefinitions {
            definitions: vec![target_manifest, ref_manifest],
        }],
    )
    .unwrap();

    let create_d = pred
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: target_pinned,
                initial_fields: BTreeMap::from([(
                    "label".to_owned(),
                    CanonicalValue::Text("initial".into()),
                )]),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let d_id = match create_d.created[0] {
        CreatedIdentity::Component(id) => id,
        ref other => panic!("expected component: {other:?}"),
    };
    let d_text = match create_d.created[1] {
        CreatedIdentity::Text(id) => id,
        ref other => panic!("expected owned text: {other:?}"),
    };

    let create_v = pred
        .transact(
            TransactionMetadata::default(),
            &[
                Command::AttachComponent {
                    component_id: d_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
                Command::InsertText {
                    text_id: d_text,
                    scalar_index: 0,
                    text: "seed body".into(),
                },
                Command::CreateComponent {
                    definition: ref_pinned,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::from([(
                        "target".to_owned(),
                        collab_types::ComponentReference {
                            target_scope: pred_scope,
                            target_component: d_id,
                        },
                    )]),
                },
            ],
        )
        .unwrap();
    let v_id = match create_v.created[0] {
        CreatedIdentity::Component(id) => id,
        ref other => panic!("expected referrer component: {other:?}"),
    };
    pred.transact(
        TransactionMetadata::default(),
        &[
            Command::AttachComponent {
                component_id: v_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(d_id),
                after: BlockRef::End,
            },
            Command::TombstoneComponent { component_id: d_id },
        ],
    )
    .unwrap();

    let snap_before_seal = pred.current_snapshot();
    let mut offline =
        DocumentRuntime::from_snapshot(snap_before_seal.clone().validate().unwrap(), offline_actor)
            .unwrap();
    let refused_change = offline
        .transact(
            TransactionMetadata::default(),
            &[
                Command::RestoreComponent {
                    component_id: d_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(v_id),
                    after: BlockRef::End,
                },
                Command::SetField {
                    component_id: d_id,
                    field: "label".into(),
                    key: None,
                    value: MarkValue::Set(CanonicalValue::Text("restored".into())),
                },
                Command::InsertText {
                    text_id: d_text,
                    scalar_index: 9,
                    text: "!".into(),
                },
            ],
        )
        .unwrap()
        .outbound_change;

    pred.seal(succ_doc, succ_scope).unwrap();
    let sealed_snap = pred.current_snapshot();
    let plan =
        plan_refused_changes_reapplication(&sealed_snap, succ_doc, succ_scope, &[refused_change])
            .unwrap();
    let plan =
        decode_successor_reapply_plan(&encode_successor_reapply_plan(&plan).unwrap()).unwrap();
    assert!(
        plan.skipped.is_empty(),
        "expected 0 skipped ops, got {:?}",
        plan.skipped
    );

    let seeded =
        seed_successor_from_snapshot(&sealed_snap, succ_doc, succ_scope, apply_actor).unwrap();
    let new_d = seeded.id_map.components[&d_id];
    let new_v = seeded.id_map.components[&v_id];
    let new_d_text = *seeded
        .id_map
        .texts
        .get(&d_text)
        .expect("seeded tombstoned StrongLocal target must record owned text in id_map.texts");
    let mut succ = seeded.runtime;

    succ.apply_reapply_plan(&plan, TransactionMetadata::default())
        .unwrap();

    assert_eq!(
        succ.component_kernel.placement_lifecycle(new_d),
        Some(ComponentLifecycleState::Attached {
            target: PlacementTarget::ScopeRoot,
            index: 1,
        })
    );
    assert_eq!(
        succ.component_kernel
            .placement_children(&PlacementTarget::ScopeRoot),
        Some(&[new_v, new_d][..])
    );
    assert_eq!(
        succ.component_kernel
            .generic_component(new_d)
            .unwrap()
            .visible_value("label"),
        Some(&CanonicalValue::Text("restored".into()))
    );
    assert_eq!(succ.visible_text(new_d_text), "seed body!");
}

#[test]
fn per_manifest_registry_append_splits_across_chunks_when_definitions_exceed_max_change_bytes() {
    let pred_doc = doc_id(0xa1);
    let pred_scope = scope_id(0xa2);
    let succ_doc = doc_id(0xa3);
    let succ_scope = scope_id(0xa4);
    let author = actor("000000000000000000000000000000aa");
    let offline_actor = actor("000000000000000000000000000000ab");
    let apply_actor = actor("000000000000000000000000000000ac");

    let mut pred = DocumentRuntime::new(pred_doc, pred_scope, author);
    let _ = super::seed_root(&mut pred, "seed");
    let snap_before_seal = pred.current_snapshot();

    let mut offline =
        DocumentRuntime::from_snapshot(snap_before_seal.clone().validate().unwrap(), offline_actor)
            .unwrap();
    let mut refused = Vec::new();
    let mut prev_comp = None;

    // 20 custom 131 manifests of ~56 KiB each (~1.12 MiB total > MAX_CHANGE_BYTES_V1 = 1 MiB).
    for i in 0..20usize {
        let type_id = format!("app.heavy-manifest-{i}");
        let enum_vals: Vec<CanonicalValue> = (0..1000usize)
            .map(|j| CanonicalValue::Text(format!("opt-{i}-{j:048}")))
            .collect();
        let first_val = format!("opt-{i}-{:048}", 0usize);
        let manifest = cv_map(vec![
            ("manifest_format", CanonicalValue::Int(1)),
            ("type_id", CanonicalValue::Text(type_id.clone())),
            ("schema_version", CanonicalValue::Int(1)),
            (
                "state_profile",
                CanonicalValue::Text("core.generic.v1".into()),
            ),
            (
                "fields",
                cv_map(vec![(
                    "choice",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_state".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        ("required", CanonicalValue::Bool(true)),
                        ("immutable", CanonicalValue::Bool(false)),
                        (
                            "value_schema",
                            cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                ("enum", CanonicalValue::Array(enum_vals)),
                            ]),
                        ),
                    ]),
                )]),
            ),
            ("slots", cv_map(vec![])),
            ("commands", CanonicalValue::Array(vec![])),
            ("anchors", CanonicalValue::Array(vec![])),
            ("capabilities", CanonicalValue::Array(vec![])),
            (
                "migration_policy",
                CanonicalValue::Text("explicit_only".into()),
            ),
        ]);
        let def = ComponentDefinition::from_manifest(manifest.clone()).unwrap();
        let pinned = PinnedDefinitionKey {
            type_id,
            schema_version: 1,
            definition_hash: def.hash(),
        };

        let c_reg = offline
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::AppendRegistryDefinitions {
                        definitions: vec![manifest],
                    },
                    Command::CreateComponent {
                        definition: pinned,
                        initial_fields: BTreeMap::from([(
                            "choice".to_owned(),
                            CanonicalValue::Text(first_val),
                        )]),
                        references: BTreeMap::new(),
                    },
                ],
            )
            .unwrap();
        let cid = match c_reg.created[0] {
            CreatedIdentity::Component(id) => id,
            ref other => panic!("expected component: {other:?}"),
        };
        refused.push(c_reg.outbound_change);

        let c_attach = offline
            .transact(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: cid,
                    target: PlacementTarget::ScopeRoot,
                    before: prev_comp.map_or(BlockRef::Start, BlockRef::Component),
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        prev_comp = Some(cid);
        refused.push(c_attach.outbound_change);
    }

    pred.seal(succ_doc, succ_scope).unwrap();
    let sealed_snap = pred.current_snapshot();
    let plan =
        plan_refused_changes_reapplication(&sealed_snap, succ_doc, succ_scope, &refused).unwrap();
    let plan =
        decode_successor_reapply_plan(&encode_successor_reapply_plan(&plan).unwrap()).unwrap();

    let seeded =
        seed_successor_from_snapshot(&sealed_snap, succ_doc, succ_scope, apply_actor).unwrap();
    let mut peer = DocumentRuntime::from_snapshot(
        seeded.runtime.current_snapshot().validate().unwrap(),
        author,
    )
    .unwrap();
    let mut succ = seeded.runtime;
    let commits = succ
        .apply_reapply_plan(&plan, TransactionMetadata::default())
        .unwrap();
    assert!(
        commits.len() >= 3,
        "20 ~56 KiB manifests must split across >= 3 chunks, got {}",
        commits.len()
    );
    for (chunk_idx, commit) in commits.iter().enumerate() {
        assert!(
            commit.outbound_change.len() <= collab_types::MAX_CHANGE_BYTES_V1,
            "chunk {chunk_idx} outbound_change ({} bytes) exceeds MAX_CHANGE_BYTES_V1 ({})",
            commit.outbound_change.len(),
            collab_types::MAX_CHANGE_BYTES_V1
        );
        peer.apply_change(&commit.outbound_change).unwrap();
    }
    assert_eq!(peer.state_hash().unwrap(), succ.state_hash().unwrap());
    assert_eq!(
        succ.component_kernel
            .placement_children(&PlacementTarget::ScopeRoot)
            .unwrap()
            .len(),
        20
    );
}

fn custom_container_manifest(
    type_id: &str,
    allowed_type_ids: &[&str],
    capabilities: &[&str],
) -> (CanonicalValue, PinnedDefinitionKey) {
    let allowed: Vec<CanonicalValue> = allowed_type_ids
        .iter()
        .map(|tid| {
            cv_map(vec![
                ("type_id", CanonicalValue::Text((*tid).to_owned())),
                ("schema_version", CanonicalValue::Int(1)),
            ])
        })
        .collect();
    let slots = if allowed.is_empty() {
        cv_map(vec![])
    } else {
        cv_map(vec![(
            "children",
            cv_map(vec![
                ("allowed_definitions", CanonicalValue::Array(allowed)),
                ("min", CanonicalValue::Int(0)),
                ("max", CanonicalValue::Int(64)),
            ]),
        )])
    };
    let manifest = cv_map(vec![
        ("manifest_format", CanonicalValue::Int(1)),
        ("type_id", CanonicalValue::Text(type_id.to_owned())),
        ("schema_version", CanonicalValue::Int(1)),
        (
            "state_profile",
            CanonicalValue::Text("core.generic.v1".into()),
        ),
        ("fields", cv_map(vec![])),
        ("slots", slots),
        ("commands", CanonicalValue::Array(vec![])),
        ("anchors", CanonicalValue::Array(vec![])),
        (
            "capabilities",
            CanonicalValue::Array(
                capabilities
                    .iter()
                    .map(|c| CanonicalValue::Text((*c).to_owned()))
                    .collect(),
            ),
        ),
        (
            "migration_policy",
            CanonicalValue::Text("explicit_only".into()),
        ),
    ]);
    let def = ComponentDefinition::from_manifest(manifest.clone()).unwrap();
    let key = PinnedDefinitionKey {
        type_id: def.key().type_id.clone(),
        schema_version: def.key().schema_version,
        definition_hash: def.hash(),
    };
    (manifest, key)
}

#[test]
fn seed_successor_carries_full_custom_registry_in_tarjan_scc_topological_order() {
    let pred_doc = doc_id(0x71);
    let pred_scope = scope_id(0x71);
    let succ_doc = doc_id(0x71);
    let succ_scope = scope_id(0x72);
    let restore_scope = scope_id(0x73);
    let author = ActorId::from_bytes([0x71; 16]);

    // 1. Pick a (section, gallery) pair where `section.hash < gallery.hash` so ascending-hash
    //    emission fails `key_visible` when `section` allows `gallery` in its `children` slot!
    let (gallery_manifest, gallery_key, section_manifest, section_key) = (0u32..1000)
        .find_map(|i| {
            let g_tid = format!("com.irrumpe.gallery-{i}");
            let s_tid = format!("com.irrumpe.section-{i}");
            let (gm, gk) = custom_container_manifest(&g_tid, &[], &["core.flow-block"]);
            let (sm, sk) = custom_container_manifest(&s_tid, &[&g_tid], &["core.container"]);
            (sk.definition_hash < gk.definition_hash).then_some((gm, gk, sm, sk))
        })
        .expect("must find hash-order-reversed section < gallery pair");
    assert!(
        section_key.definition_hash < gallery_key.definition_hash,
        "section hash must sort before gallery hash"
    );

    // 2. Uninstantiated custom `core.flow-block` definition (zero component instances).
    let (uninstantiated_flow_manifest, uninstantiated_flow_key) =
        custom_container_manifest("com.irrumpe.unused-flow", &[], &["core.flow-block"]);

    // 3. Mutually recursive custom container definitions (`A` allows `B`, `B` allows `A`).
    let (rec_a_manifest, rec_a_key) = custom_container_manifest(
        "com.irrumpe.recursive-a",
        &["com.irrumpe.recursive-b"],
        &["core.container"],
    );
    let (rec_b_manifest, rec_b_key) = custom_container_manifest(
        "com.irrumpe.recursive-b",
        &["com.irrumpe.recursive-a"],
        &["core.container"],
    );

    let mut pred = DocumentRuntime::new(pred_doc, pred_scope, author);
    pred.transact(
        TransactionMetadata::default(),
        &[Command::AppendRegistryDefinitions {
            definitions: vec![
                gallery_manifest,
                section_manifest,
                uninstantiated_flow_manifest,
                rec_a_manifest,
                rec_b_manifest,
            ],
        }],
    )
    .unwrap();

    // Instantiate ONLY `section` (NOT `gallery`, NOT `unused-flow`, NOT `recursive-a`/`b`).
    let created_section = pred
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: section_key.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }],
        )
        .unwrap()
        .created[0]
        .clone();
    let CreatedIdentity::Component(sec_id) = created_section else {
        panic!("expected component");
    };
    pred.transact(
        TransactionMetadata::default(),
        &[Command::AttachComponent {
            component_id: sec_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        }],
    )
    .unwrap();

    // Both `seed_successor` and checkpoint-restore `seed_successor_from_snapshot_with_restore_metadata`
    // MUST succeed and preserve ALL 5 custom definitions!
    let snap = pred.current_snapshot();
    let seeded_seal = pred
        .seed_successor(succ_doc, succ_scope, author)
        .expect("seed_successor must order gallery before section and carry all custom defs");
    let restore_meta = crate::CheckpointRestoreExtension {
        checkpoint_id: [0x55; 16],
        restored_state_hash: pred.state_hash().unwrap(),
    };
    let seeded_restore = crate::seed_successor_from_snapshot_with_restore_metadata(
        &snap,
        succ_doc,
        restore_scope,
        author,
        Some(restore_meta),
    )
    .expect("checkpoint restore seed_successor must carry all custom defs in SCC order");

    for (label, seeded) in [("seal", &seeded_seal), ("restore", &seeded_restore)] {
        let reg = seeded.runtime.component_registry();
        for key in [
            &gallery_key,
            &section_key,
            &uninstantiated_flow_key,
            &rec_a_key,
            &rec_b_key,
        ] {
            assert!(
                reg.definition_by_hash(&key.definition_hash).is_some(),
                "{label}: missing carried custom definition {}",
                key.type_id
            );
        }

        // Verify RegistryAppend structure: acyclic singletons stay 1-manifest-per-op,
        // while mutually recursive {rec_a, rec_b} are emitted atomically in a single 2-manifest op!
        let reg_ops: Vec<Vec<[u8; 32]>> = seeded
            .seed_changes
            .iter()
            .flat_map(|ch| ch.body().operations().iter())
            .filter_map(|op| match op {
                Operation::RegistryAppend(append) => Some(
                    append
                        .definitions
                        .iter()
                        .map(|m| {
                            ComponentDefinition::from_manifest(m.clone())
                                .unwrap()
                                .hash()
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .collect();
        let gallery_pos = reg_ops
            .iter()
            .position(|batch| batch == &vec![gallery_key.definition_hash])
            .expect("gallery must be emitted as singleton RegistryAppend");
        let section_pos = reg_ops
            .iter()
            .position(|batch| batch == &vec![section_key.definition_hash])
            .expect("section must be emitted as singleton RegistryAppend");
        assert!(
            gallery_pos < section_pos,
            "{label}: gallery must be emitted before section despite section.hash < gallery.hash"
        );
        assert!(
            reg_ops
                .iter()
                .any(|batch| batch == &vec![uninstantiated_flow_key.definition_hash]),
            "{label}: uninstantiated flow block must be emitted as singleton RegistryAppend"
        );
        let mut expected_rec_scc = vec![rec_a_key.definition_hash, rec_b_key.definition_hash];
        expected_rec_scc.sort();
        assert!(
            reg_ops.iter().any(|batch| batch == &expected_rec_scc),
            "{label}: mutually recursive A/B must be emitted atomically in one sorted SCC op"
        );
    }

    // Opt-in `prune_unused_definitions: true` drops `unused-flow` and `rec_a`/`rec_b` while
    // retaining transitive slot dependency `gallery` required by pinned `section` in SCC order!
    let pruned = pred
        .seed_successor_with_options(
            succ_doc,
            scope_id(0x74),
            author,
            None,
            crate::SeedSuccessorOptions {
                prune_unused_definitions: true,
            },
        )
        .expect("pruned seed_successor must keep transitive slot dependency gallery");
    let pruned_reg = pruned.runtime.component_registry();
    assert!(pruned_reg
        .definition_by_hash(&section_key.definition_hash)
        .is_some());
    assert!(
        pruned_reg
            .definition_by_hash(&gallery_key.definition_hash)
            .is_some(),
        "pruned mode must retain gallery because pinned section allows it in its children slot"
    );
    assert!(pruned_reg
        .definition_by_hash(&uninstantiated_flow_key.definition_hash)
        .is_none());
    assert!(pruned_reg
        .definition_by_hash(&rec_a_key.definition_hash)
        .is_none());
    assert!(pruned_reg
        .definition_by_hash(&rec_b_key.definition_hash)
        .is_none());
}
