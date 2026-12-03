//! RM4.6 P3 (BK5): the differential proof of the incremental validation. The production path
//! (staged overlay, incremental validation) and the reference path (the removed clone-and-full-
//! validate path of `tests/reference.rs`) run the same steps and must produce the same accept or
//! reject decision, the same error class, the same patches, the same created identities, and the
//! same state hash after every step, and after every rejection the production state must be
//! byte-identical to the state before the attempt.
//!
//! The steps are local commands, multi-step transactions, undos, remote changes, forged changes
//! (invalid at every operation index of a multi-operation change, with a missing creator, a wrong
//! creator, a bad register write, and a bad placement), and out-of-order deliveries that end in a
//! promotion or in a quarantine.

use super::*;
use crate::counters;
use collab_history::{ChangeBody, ChangeBodyInit, ChangeRecord};
use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
use collab_types::{
    AtomId, AtomInterval, AtomRef, CanonicalValue, CommentCreate, CommentMessage, CommentStatus,
    ComponentCreate, MarkBoundaryMode, MetadataValue, PinnedDefinitionKey, RegistryAppend,
    TextInsertRun,
};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

// ---- a seeded generator ------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn percent(&mut self, p: u64) -> bool {
        self.next() % 100 < p
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            None
        } else {
            Some(&items[self.below(items.len())])
        }
    }
}

// ---- what a step reports -----------------------------------------------------------------------

/// What one step reports, compared between the two paths.
#[derive(Debug, Clone, PartialEq)]
struct Summary {
    change: Option<ChangeId>,
    patches: Vec<Patch>,
    created: Vec<CreatedIdentity>,
    accepted: usize,
    pending: usize,
    hash: KernelStateHash,
    /// The result of every step of a transaction script.
    steps: Vec<StepResult>,
}

/// The patches and created identities of one step of a transaction script, or its refusal.
type StepResult = std::result::Result<(Vec<Patch>, Vec<CreatedIdentity>), CollabError>;

/// The observable state of a runtime, byte for byte.
#[derive(Debug, Clone, PartialEq)]
struct Observed {
    hash: KernelStateHash,
    blob: Vec<u8>,
    accepted: usize,
    pending: usize,
    quarantined: usize,
    revision: u64,
    next_sequence: u64,
    placement_log: Vec<OperationId>,
}

fn observe(runtime: &DocumentRuntime) -> Observed {
    Observed {
        hash: runtime.state_hash().unwrap(),
        blob: runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
        accepted: runtime.graph().accepted().len(),
        pending: runtime.graph().pending().len(),
        quarantined: runtime.graph().quarantined().len(),
        revision: runtime.revision,
        next_sequence: runtime.next_sequence,
        placement_log: runtime
            .component_kernel
            .explicit_placement_operation_ids()
            .collect(),
    }
}

// ---- the steps ---------------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum ScriptCmd {
    Cmd(Command),
    NewBlock(TextBlockKind, usize),
    NewDataset(i64),
}

#[derive(Clone, Debug)]
enum Action {
    /// `transact` over commands: one change, or nothing.
    Transact(Vec<Command>),
    /// A transaction driven step by step: a failing step is reported and the script continues, and
    /// the end is a commit or an abort.
    Script(Vec<ScriptCmd>, bool),
    Undo(ChangeId),
    Apply(Vec<u8>),
    Silent(Vec<u8>),
    Batch(Vec<Vec<u8>>),
}

impl Action {
    fn kind(&self) -> &'static str {
        match self {
            Action::Transact(commands) if commands.len() == 1 => "local single command",
            Action::Transact(_) => "local transact",
            Action::Script(_, true) => "transaction script commit",
            Action::Script(_, false) => "transaction script abort",
            Action::Undo(_) => "undo",
            Action::Apply(_) => "remote apply with patches",
            Action::Silent(_) => "remote silent apply",
            Action::Batch(_) => "remote silent batch",
        }
    }
}

fn summary_of_commit(result: CommitResult) -> Summary {
    Summary {
        change: Some(result.change_id),
        patches: result.patches,
        created: result.created,
        accepted: 0,
        pending: 0,
        hash: result.state_hash,
        steps: Vec::new(),
    }
}

fn summary_of_apply(result: ApplyResult) -> Summary {
    Summary {
        change: None,
        patches: result.patches,
        created: Vec::new(),
        accepted: result.accepted_changes,
        pending: result.pending_changes,
        hash: result.state_hash,
        steps: Vec::new(),
    }
}

/// Runs one step on `runtime`, through the production entry or through the reference path.
fn run(runtime: &mut DocumentRuntime, reference: bool, action: &Action) -> Result<Summary> {
    let metadata = TransactionMetadata::default();
    match action {
        Action::Transact(commands) => {
            if reference {
                runtime
                    .reference_step(|candidate| candidate.transact(metadata, commands))
                    .map(summary_of_commit)
            } else {
                runtime.transact(metadata, commands).map(summary_of_commit)
            }
        }
        Action::Script(script, commit) => run_script(runtime, reference, script, *commit),
        Action::Undo(target) => {
            if reference {
                runtime
                    .reference_step(|candidate| candidate.undo_change(*target, metadata))
                    .map(summary_of_commit)
            } else {
                runtime
                    .undo_change(*target, metadata)
                    .map(summary_of_commit)
            }
        }
        Action::Apply(bytes) => {
            if reference {
                runtime
                    .reference_step(|candidate| candidate.apply_change(bytes))
                    .map(summary_of_apply)
            } else {
                runtime.apply_change(bytes).map(summary_of_apply)
            }
        }
        Action::Silent(bytes) => {
            let result = if reference {
                runtime
                    .reference_step(|candidate| candidate.apply_change_silent_deferred_hash(bytes))
            } else {
                runtime.apply_change_silent_deferred_hash(bytes)
            }?;
            Ok(Summary {
                change: None,
                patches: Vec::new(),
                created: Vec::new(),
                accepted: result.accepted_changes,
                pending: result.pending_changes,
                hash: runtime.state_hash()?,
                steps: Vec::new(),
            })
        }
        Action::Batch(changes) => {
            let batch = |candidate: &mut DocumentRuntime| -> Result<(usize, usize)> {
                let mut batch = candidate.begin_silent_record_batch();
                let mut accepted = 0;
                let mut pending = 0;
                for bytes in changes {
                    let record = ChangeRecord::decode(bytes)?;
                    let result = batch.apply(Arc::new(record))?;
                    accepted += result.accepted_changes;
                    pending = result.pending_changes;
                }
                batch.commit();
                Ok((accepted, pending))
            };
            let (accepted, pending) = if reference {
                runtime.reference_step(batch)
            } else {
                batch(runtime)
            }?;
            Ok(Summary {
                change: None,
                patches: Vec::new(),
                created: Vec::new(),
                accepted,
                pending,
                hash: runtime.state_hash()?,
                steps: Vec::new(),
            })
        }
    }
}

fn run_script(
    runtime: &mut DocumentRuntime,
    reference: bool,
    script: &[ScriptCmd],
    commit: bool,
) -> Result<Summary> {
    let handle = runtime.begin_transaction(TransactionMetadata::default())?;
    let mut placer = sugar::BlockPlacer::new(runtime)?;
    let mut steps = Vec::new();
    for step in script {
        let result = match step {
            ScriptCmd::Cmd(command) => runtime
                .execute(handle, command.clone())
                .map(|result| (result.patches, result.created)),
            ScriptCmd::NewBlock(kind, index) => placer
                .place_text_block(runtime, handle, *kind, *index)
                .map(|result| (result.patches, result.created)),
            ScriptCmd::NewDataset(value) => (|| {
                let create = sugar::create_dataset_command(runtime, &dataset_fields())?;
                let created = runtime.execute(handle, create)?;
                let dataset = sugar::created_component(&created.created)?;
                let write = sugar::set_dataset_cell_command(
                    dataset,
                    "row",
                    "score",
                    &DatasetCellValue::Int(*value),
                )?;
                let written = runtime.execute(handle, write)?;
                let mut patches = created.patches;
                patches.extend(written.patches);
                Ok((patches, created.created))
            })(),
        };
        steps.push(result);
    }
    if !commit {
        runtime.abort(handle)?;
        return Ok(Summary {
            change: None,
            patches: Vec::new(),
            created: Vec::new(),
            accepted: 0,
            pending: 0,
            hash: runtime.state_hash()?,
            steps,
        });
    }
    let result = if reference {
        runtime.reference_step(|candidate| candidate.commit(handle))
    } else {
        runtime.commit(handle)
    }?;
    let mut summary = summary_of_commit(result);
    summary.steps = steps;
    Ok(summary)
}

// ---- the two paths side by side ----------------------------------------------------------------

/// What the sequences saw: a step count per kind, the decisions, and the failures.
#[derive(Default, Debug)]
struct Report {
    sequences: usize,
    steps: usize,
    accepted: usize,
    rejected: usize,
    by_kind: BTreeMap<&'static str, (usize, usize)>,
    rejection_classes: BTreeMap<String, usize>,
    forged_rejections: BTreeMap<(usize, &'static str), usize>,
    promotions: usize,
    quarantines: usize,
    patches_compared: usize,
    mismatches: Vec<String>,
    cost_violations: Vec<String>,
}

impl Report {
    fn class_of(error: &CollabError) -> String {
        let text = format!("{error:?}");
        text.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect()
    }
}

struct Pair {
    /// The production path.
    p: DocumentRuntime,
    /// The reference path.
    r: DocumentRuntime,
}

impl Pair {
    fn new(runtime: DocumentRuntime) -> Self {
        Self {
            r: runtime.clone(),
            p: runtime,
        }
    }

    /// Runs `action` on both paths, compares everything, and records the decision. Returns what the
    /// production path decided.
    fn step(&mut self, label: &str, action: &Action, report: &mut Report) -> Result<Summary> {
        report.steps += 1;
        let before = observe(&self.p);
        counters::reset();
        let production = run(&mut self.p, false, action);
        let counts = counters::read();
        let reference = run(&mut self.r, true, action);
        // The production path clones no runtime and validates no snapshot in full.
        if counts.runtime_clones != 0 || counts.full_snapshot_validations != 0 {
            report.cost_violations.push(format!(
                "{label} ({}): {} runtime clones, {} full snapshot validations",
                action.kind(),
                counts.runtime_clones,
                counts.full_snapshot_validations
            ));
        }
        let entry = report.by_kind.entry(action.kind()).or_default();
        match (&production, &reference) {
            (Ok(left), Ok(right)) => {
                if left != right {
                    report.mismatches.push(format!(
                        "{label} ({}): accepted by both with different results\n  production {left:?}\n  reference  {right:?}",
                        action.kind()
                    ));
                }
                report.accepted += 1;
                entry.0 += 1;
                report.patches_compared += left.patches.len();
                if left.accepted > 1 {
                    report.promotions += 1;
                }
            }
            (Err(left), Err(right)) => {
                if left != right {
                    report.mismatches.push(format!(
                        "{label} ({}): rejected by both with different errors\n  production {left:?}\n  reference  {right:?}",
                        action.kind()
                    ));
                }
                report.rejected += 1;
                entry.1 += 1;
                *report
                    .rejection_classes
                    .entry(Report::class_of(left))
                    .or_default() += 1;
                // A rejection leaves the production state byte-identical.
                let after = observe(&self.p);
                if after != before {
                    report.mismatches.push(format!(
                        "{label} ({}): the production state changed across a rejection ({left:?})",
                        action.kind()
                    ));
                }
            }
            (left, right) => report.mismatches.push(format!(
                "{label} ({}): the paths decided differently\n  production {left:?}\n  reference  {right:?}",
                action.kind()
            )),
        }
        let after_p = observe(&self.p);
        let after_r = observe(&self.r);
        if after_p != after_r {
            report.mismatches.push(format!(
                "{label} ({}): the states differ after the step (hash {:?} vs {:?}, {} vs {} accepted, {} vs {} pending)",
                action.kind(),
                after_p.hash,
                after_r.hash,
                after_p.accepted,
                after_r.accepted,
                after_p.pending,
                after_r.pending
            ));
        }
        if self.p.graph().quarantined().len() > before.quarantined {
            report.quarantines += 1;
        }
        production
    }
}

// ---- a document and the forged changes ---------------------------------------------------------

/// A document with three paragraphs, a root text, a dataset, and a heading.
pub(super) fn base_document(actor_hex: &str) -> DocumentRuntime {
    let mut runtime =
        DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(actor_hex));
    for (index, word) in ["aaa", "bbb", "ccc"].into_iter().enumerate() {
        let created = runtime
            .transact_block(TextBlockKind::Paragraph, index)
            .unwrap();
        let text = match created.created.as_slice() {
            [CreatedIdentity::Component(_), CreatedIdentity::Text(text)] => *text,
            other => panic!("a block reports a component and a text, got {other:?}"),
        };
        runtime
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: text,
                    scalar_index: 0,
                    text: word.into(),
                }],
            )
            .unwrap();
    }
    seed_root(&mut runtime, "root");
    create_dataset(&mut runtime);
    runtime
}

fn root_texts(runtime: &DocumentRuntime) -> Vec<TextId> {
    runtime
        .component_kernel
        .root_texts()
        .map(|(text, _)| text)
        .collect()
}

pub(super) fn owned_texts(runtime: &DocumentRuntime) -> Vec<TextId> {
    runtime
        .component_kernel
        .generic_components()
        .flat_map(|component| component.owned_resources().values().copied())
        .collect()
}

fn components_of(runtime: &DocumentRuntime, type_id: &str) -> Vec<ComponentId> {
    runtime
        .component_kernel
        .generic_components()
        .filter(|component| component.definition().type_id == type_id)
        .map(|component| component.component_id())
        .collect()
}

pub(super) fn body_of(record_bytes: &[u8]) -> ChangeBodyInit {
    let record = ChangeRecord::decode(record_bytes).unwrap();
    let body = record.body();
    ChangeBodyInit {
        document_id: body.document_id(),
        scope_id: body.scope_id(),
        actor_id: body.actor_id(),
        actor_sequence: body.actor_sequence(),
        dependencies: body.dependencies().to_vec(),
        transaction_id: body.transaction_id(),
        metadata: body.metadata().clone(),
        operations: body.operations().to_vec(),
    }
}

pub(super) fn bytes_of(init: ChangeBodyInit) -> Vec<u8> {
    ChangeBody::new(init).unwrap().canonical_bytes().unwrap()
}

/// The invalid operations, each of which every receiver refuses, whatever its position.
pub(super) fn invalid_operation(
    kind: usize,
    runtime: &DocumentRuntime,
    forger: ActorId,
) -> (&'static str, Operation) {
    let unknown_text = TextId::from_bytes([0xee; 16]);
    let unknown_component = ComponentId::from_bytes([0xdd; 16]);
    let known_text = owned_texts(runtime)[0];
    let heading = sugar::pinned_definition(runtime, "core.heading").unwrap();
    match kind {
        0 => (
            "an insert into a text that no operation created",
            Operation::TextInsertRun(TextInsertRun {
                text_id: unknown_text,
                left_origin: AtomRef::Start,
                right_origin: AtomRef::End,
                utf8: b"x".to_vec(),
            }),
        ),
        1 => (
            "a delete of an atom that no run created",
            Operation::TextDeleteAtoms(collab_types::TextDeleteAtoms {
                text_id: known_text,
                intervals: vec![AtomInterval {
                    run_id: OperationId::new(forger, 9, 0).unwrap(),
                    start_scalar: 0,
                    scalar_count: 1,
                }],
            }),
        ),
        2 => (
            "a register write on an unknown component",
            Operation::ComponentSetField(ComponentSetField {
                component_id: unknown_component,
                field: "level".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Int(2)),
            }),
        ),
        3 => (
            "a register write of a value that is not of the field's type",
            Operation::ComponentSetField(ComponentSetField {
                component_id: components_of(runtime, "core.dataset")[0],
                field: "cells".into(),
                key: Some("not-a-cell-key".into()),
                value: MarkValue::Set(CanonicalValue::Text("x".into())),
            }),
        ),
        4 => (
            "a placement of an unknown component",
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: unknown_component,
                action: PlacementAction::Detach,
            }),
        ),
        5 => (
            "a creation under a definition that the registry does not hold",
            Operation::ComponentCreate(ComponentCreate {
                definition: PinnedDefinitionKey {
                    type_id: heading.type_id.clone(),
                    schema_version: heading.schema_version,
                    definition_hash: [0x5a; 32],
                },
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }),
        ),
        6 => (
            "a comment on a text that does not exist",
            Operation::CommentCreate(CommentCreate {
                anchor: TextRange {
                    start: collab_text::ProductionTextState::new(unknown_text)
                        .anchor_at(0, AnchorAssociation::AfterConcurrent)
                        .unwrap(),
                    end: collab_text::ProductionTextState::new(unknown_text)
                        .anchor_at(0, AnchorAssociation::AfterConcurrent)
                        .unwrap(),
                },
                status: CommentStatus::Open,
                message: CommentMessage {
                    author: MetadataValue::Text("mallory".into()),
                    body: "forged".into(),
                },
                quoted_context: None,
                created_by: MetadataValue::Text("mallory".into()),
            }),
        ),
        7 => (
            "a registry append of a definition that is not one",
            Operation::RegistryAppend(RegistryAppend {
                definitions: vec![CanonicalValue::Map(vec![(
                    CanonicalValue::Text("type_id".into()),
                    CanonicalValue::Text("x.incomplete".into()),
                )])],
            }),
        ),
        8 => (
            "an insert whose origin atom does not exist",
            Operation::TextInsertRun(TextInsertRun {
                text_id: known_text,
                left_origin: AtomRef::Atom(AtomId {
                    run_id: OperationId::new(forger, 77, 0).unwrap(),
                    scalar_offset: 0,
                }),
                right_origin: AtomRef::End,
                utf8: b"x".to_vec(),
            }),
        ),
        _ => unreachable!("there are nine invalid kinds"),
    }
}

pub(super) const INVALID_KINDS: usize = 9;

// ---- the deterministic cases -------------------------------------------------------------------

/// A multi-operation change whose operations are independent, authored by a donor replica: an
/// insert into a block text, an insert into the root text, a cell write, and a move of a block
/// (operation 128). `placement_first` puts the move first, so a later failure follows a placement
/// of the same change.
pub(super) fn template_change(base: &DocumentRuntime, placement_first: bool) -> Vec<u8> {
    let mut donor = base.clone();
    donor.set_actor(actor("00000000000000000000000000000d0d"));
    let blocks = donor.text_block_order().unwrap();
    let dataset = components_of(&donor, "core.dataset")[0];
    let move_block = Command::MoveComponent {
        component_id: blocks[2],
        target: PlacementTarget::ScopeRoot,
        before: BlockRef::Start,
        after: BlockRef::Component(blocks[0]),
    };
    let insert_block = Command::InsertText {
        text_id: owned_texts(&donor)[0],
        scalar_index: 1,
        text: "x".into(),
    };
    let insert_root = Command::InsertText {
        text_id: root_texts(&donor)[0],
        scalar_index: 0,
        text: "y".into(),
    };
    let write = set_int_cell(dataset, "row", "score", 5);
    let commands = if placement_first {
        vec![move_block, insert_block, insert_root, write]
    } else {
        vec![insert_block, insert_root, write, move_block]
    };
    donor
        .transact(TransactionMetadata::default(), &commands)
        .unwrap()
        .outbound_change
}

#[test]
fn rejection_at_every_operation_index_leaves_the_state_unchanged_on_both_paths() {
    let base = base_document("0000000000000000000000000000000a");
    let mut report = Report::default();
    for placement_first in [false, true] {
        let template = template_change(&base, placement_first);
        let init = body_of(&template);
        assert_eq!(init.operations.len(), 4, "the template has four operations");
        let forger = init.actor_id;
        // The control: the change as authored applies on both paths.
        let mut control = Pair::new(base.clone());
        control
            .step("control", &Action::Apply(template.clone()), &mut report)
            .expect("the authored change is valid");
        // The same change with one operation replaced by an invalid one, at every index, and with an
        // invalid operation appended after the valid ones (index 4).
        for index in 0..=4 {
            for kind in 0..INVALID_KINDS {
                let (name, invalid) = invalid_operation(kind, &base, forger);
                let mut forged = init.clone();
                forged.metadata = collab_types::ChangeMetadata::default();
                if index < 4 {
                    forged.operations[index] = invalid;
                } else {
                    forged.operations.push(invalid);
                }
                let mut pair = Pair::new(base.clone());
                let outcome = pair.step(
                    &format!("forged: {name} at index {index}"),
                    &Action::Apply(bytes_of(forged)),
                    &mut report,
                );
                let error = outcome.expect_err("a forged operation is refused");
                *report.forged_rejections.entry((index, name)).or_default() += 1;
                let _ = error;
            }
        }
    }
    println!("{report:#?}");
    assert!(report.mismatches.is_empty(), "{:#?}", report.mismatches);
    assert!(
        report.cost_violations.is_empty(),
        "{:#?}",
        report.cost_violations
    );
    // Every kind was refused at every index.
    assert_eq!(report.forged_rejections.len(), 5 * INVALID_KINDS);
    assert_eq!(report.rejected, 2 * 5 * INVALID_KINDS);
}

/// A change by `actor` that depends on `dependencies` and holds `operations`.
fn forged_change(
    base: &DocumentRuntime,
    actor_id: ActorId,
    dependencies: Vec<ChangeId>,
    operations: Vec<Operation>,
) -> Vec<u8> {
    bytes_of(ChangeBodyInit {
        document_id: base.document_id(),
        scope_id: base.scope_id(),
        actor_id,
        actor_sequence: 1,
        dependencies,
        transaction_id: TransactionId::default(),
        metadata: collab_types::ChangeMetadata::default(),
        operations,
    })
}

#[test]
fn promotion_and_quarantine_decide_alike_on_both_paths() {
    let base = base_document("0000000000000000000000000000000a");
    let mut report = Report::default();
    let blocks = base.text_block_order().unwrap();
    let block_text = owned_texts(&base)[0];

    // A donor authors two dependent valid changes.
    let mut donor = base.clone();
    donor.set_actor(actor("00000000000000000000000000000d0d"));
    let first = donor
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: block_text,
                scalar_index: 0,
                text: "one".into(),
            }],
        )
        .unwrap();
    let second = donor
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: block_text,
                scalar_index: 0,
                text: "two".into(),
            }],
        )
        .unwrap();
    let first_id = first.change_id;

    // Out of order: the second is pending, the first promotes it.
    let mut pair = Pair::new(base.clone());
    let pending = pair
        .step(
            "second first",
            &Action::Apply(second.outbound_change.clone()),
            &mut report,
        )
        .unwrap();
    assert_eq!(pending.pending, 1);
    let promoted = pair
        .step(
            "then the first",
            &Action::Apply(first.outbound_change.clone()),
            &mut report,
        )
        .unwrap();
    assert_eq!(promoted.accepted, 2, "the first promotes the second");
    assert_eq!(promoted.pending, 0);

    // The same through the silent path and through a batch.
    let mut pair = Pair::new(base.clone());
    pair.step(
        "silent second",
        &Action::Silent(second.outbound_change.clone()),
        &mut report,
    )
    .unwrap();
    pair.step(
        "silent first",
        &Action::Silent(first.outbound_change.clone()),
        &mut report,
    )
    .unwrap();
    let mut pair = Pair::new(base.clone());
    pair.step(
        "batch out of order",
        &Action::Batch(vec![
            second.outbound_change.clone(),
            first.outbound_change.clone(),
        ]),
        &mut report,
    )
    .unwrap();

    // A forged change that waits on the first: pending, then promoted into a refusal and a
    // quarantine, on the patch path, the silent path, and a batch.
    for kind in 0..INVALID_KINDS {
        let forger = ActorId::from_bytes([0xf0 + (kind as u8 % 8); 16]);
        let (name, invalid) = invalid_operation(kind, &base, forger);
        let waiting = forged_change(&base, forger, vec![first_id], vec![invalid]);
        for (path, make) in [
            (
                "patch",
                (|bytes: Vec<u8>| Action::Apply(bytes)) as fn(Vec<u8>) -> Action,
            ),
            ("silent", |bytes: Vec<u8>| Action::Silent(bytes)),
        ] {
            let mut pair = Pair::new(base.clone());
            let held = pair
                .step(
                    &format!("{name}: waiting ({path})"),
                    &make(waiting.clone()),
                    &mut report,
                )
                .unwrap();
            let _ = held;
            assert_eq!(pair.p.graph().pending().len(), 1);
            let released = pair
                .step(
                    &format!("{name}: released ({path})"),
                    &make(first.outbound_change.clone()),
                    &mut report,
                )
                .unwrap();
            let _ = released;
            assert_eq!(
                pair.p.graph().quarantined().len(),
                1,
                "{name}: the promoted forgery is quarantined ({path})"
            );
            assert_eq!(
                pair.p.visible_text(block_text),
                format!("one{}", base.visible_text(block_text))
            );
        }
        let mut pair = Pair::new(base.clone());
        pair.step(
            &format!("{name}: waiting (batch)"),
            &Action::Batch(vec![waiting.clone()]),
            &mut report,
        )
        .unwrap();
        pair.step(
            &format!("{name}: released (batch)"),
            &Action::Batch(vec![first.outbound_change.clone()]),
            &mut report,
        )
        .unwrap();
        assert_eq!(pair.p.graph().quarantined().len(), 1);
    }
    let _ = blocks;
    println!("{report:#?}");
    assert!(report.mismatches.is_empty(), "{:#?}", report.mismatches);
    assert!(
        report.cost_violations.is_empty(),
        "{:#?}",
        report.cost_violations
    );
    assert!(report.promotions >= 1, "a promotion never occurred");
    assert!(
        report.quarantines >= 3 * INVALID_KINDS,
        "a quarantine never occurred"
    );
}

#[test]
fn forged_changes_naming_a_concurrent_creation_decide_alike_on_both_paths() {
    let base = base_document("0000000000000000000000000000000a");
    let mut report = Report::default();
    // C creates a root text, a heading, and a dataset in one change.
    let mut creator = base.clone();
    creator.set_actor(actor("0000000000000000000000000000000c"));
    let commands = [
        Command::CreateRootText,
        sugar::create_text_block_command(&creator, TextBlockKind::Heading { level: 1 }).unwrap(),
        sugar::create_dataset_command(&creator, &dataset_fields()).unwrap(),
    ];
    let created = creator
        .transact(TransactionMetadata::default(), &commands)
        .unwrap();
    let (root, heading, heading_text, dataset) = match created.created.as_slice() {
        [CreatedIdentity::RootText(root), CreatedIdentity::Component(heading), CreatedIdentity::Text(text), CreatedIdentity::Component(dataset)] => {
            (*root, *heading, *text, *dataset)
        }
        other => panic!("unexpected created identities {other:?}"),
    };
    let creation = created.outbound_change.clone();
    let creation_id = created.change_id;
    let table = sugar::pinned_definition(&base, "core.table-view").unwrap();
    let heads: Vec<ChangeId> = base.graph().version().heads.into_iter().collect();

    let forged: Vec<(&str, Operation)> = vec![
        (
            "an insert into a root text that a concurrent change created",
            Operation::TextInsertRun(TextInsertRun {
                text_id: root,
                left_origin: AtomRef::Start,
                right_origin: AtomRef::End,
                utf8: b"x".to_vec(),
            }),
        ),
        (
            "an insert into an owned text that a concurrent change created",
            Operation::TextInsertRun(TextInsertRun {
                text_id: heading_text,
                left_origin: AtomRef::Start,
                right_origin: AtomRef::End,
                utf8: b"x".to_vec(),
            }),
        ),
        (
            "a register write on a component that a concurrent change created",
            Operation::ComponentSetField(ComponentSetField {
                component_id: dataset,
                field: "cells".into(),
                key: Some(collab_snapshot::kernel::dataset_cell_key("row", "score").unwrap()),
                value: MarkValue::Set(CanonicalValue::Int(1)),
            }),
        ),
        (
            "a placement of a component that a concurrent change created",
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: heading,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            }),
        ),
        (
            "a creation that references a component that a concurrent change created",
            Operation::ComponentCreate(ComponentCreate {
                definition: table,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::from([(
                    "source".to_owned(),
                    collab_types::ComponentReference {
                        target_scope: base.scope_id(),
                        target_component: dataset,
                    },
                )]),
            }),
        ),
    ];
    for (index, (name, operation)) in forged.iter().enumerate() {
        let forger = ActorId::from_bytes([0xe0 + index as u8; 16]);
        // Not in the causal past of the creation: refused on both paths, in both arrival orders.
        let unaware = forged_change(&base, forger, heads.clone(), vec![operation.clone()]);
        for creation_first in [true, false] {
            let mut pair = Pair::new(base.clone());
            let mut outcomes = Vec::new();
            let order: Vec<&Vec<u8>> = if creation_first {
                vec![&creation, &unaware]
            } else {
                vec![&unaware, &creation]
            };
            for bytes in order {
                outcomes.push(pair.step(name, &Action::Apply(bytes.clone()), &mut report));
            }
            let refused = outcomes.iter().filter(|outcome| outcome.is_err()).count();
            assert_eq!(
                refused, 1,
                "{name}: exactly the forgery is refused ({creation_first})"
            );
        }
        // In its causal past: accepted on both paths.
        let mut with_past = heads.clone();
        with_past.push(creation_id);
        let aware = forged_change(&base, forger, with_past, vec![operation.clone()]);
        let mut pair = Pair::new(base.clone());
        pair.step(name, &Action::Apply(creation.clone()), &mut report)
            .unwrap();
        pair.step(name, &Action::Apply(aware), &mut report)
            .unwrap_or_else(|error| panic!("{name}: the aware change is valid, got {error:?}"));
    }
    println!("{report:#?}");
    assert!(report.mismatches.is_empty(), "{:#?}", report.mismatches);
    assert!(
        report.cost_violations.is_empty(),
        "{:#?}",
        report.cost_violations
    );
    assert!(report.rejected >= 2 * forged.len());
}

// ---- the seeded sequences ----------------------------------------------------------------------

fn texts_of(runtime: &DocumentRuntime) -> Vec<TextId> {
    runtime.texts.keys().copied().collect()
}

fn scalar_len(runtime: &DocumentRuntime, text: TextId) -> usize {
    runtime.visible_text(text).chars().count()
}

/// One generated command (or block step) over the current state of `runtime`. Some are invalid on
/// purpose: both paths must refuse them alike.
fn generate_command(rng: &mut Rng, runtime: &DocumentRuntime, custom: &mut u32) -> ScriptCmd {
    let texts = texts_of(runtime);
    let blocks = runtime.text_block_order().unwrap_or_default();
    let components: Vec<ComponentId> = runtime
        .component_kernel
        .generic_components()
        .map(|component| component.component_id())
        .collect();
    let words = ["a", "bc", "é", "😀", "line"];
    match rng.below(16) {
        0..=3 => {
            let Some(&text) = rng.pick(&texts) else {
                return ScriptCmd::Cmd(Command::CreateRootText);
            };
            let at = rng.below(scalar_len(runtime, text) + 1);
            ScriptCmd::Cmd(Command::InsertText {
                text_id: text,
                scalar_index: at,
                text: (*rng.pick(&words).unwrap()).into(),
            })
        }
        4 => {
            let Some(&text) = rng.pick(&texts) else {
                return ScriptCmd::Cmd(Command::CreateRootText);
            };
            let len = scalar_len(runtime, text);
            if len == 0 {
                return ScriptCmd::Cmd(Command::CreateRootText);
            }
            let start = rng.below(len);
            let end = start + 1 + rng.below(len - start);
            ScriptCmd::Cmd(Command::DeleteText {
                text_id: text,
                start_scalar: start,
                end_scalar: end,
            })
        }
        5 => {
            let Some(&text) = rng.pick(&texts) else {
                return ScriptCmd::Cmd(Command::CreateRootText);
            };
            let len = scalar_len(runtime, text);
            let start = rng.below(len + 1);
            let end = start + rng.below(len - start + 1);
            ScriptCmd::Cmd(Command::SetMark {
                text_id: text,
                start_scalar: start,
                end_scalar: end,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            })
        }
        6 => {
            let Some(&text) = rng.pick(&texts) else {
                return ScriptCmd::Cmd(Command::CreateRootText);
            };
            let len = scalar_len(runtime, text);
            let start = rng.below(len + 1);
            let end = start + rng.below(len - start + 1);
            ScriptCmd::Cmd(Command::CreateTextComment {
                text_id: text,
                start_scalar: start,
                end_scalar: end,
                body: "note".into(),
                created_by: MetadataValue::Text("alice".into()),
                quoted_context: None,
            })
        }
        7 => ScriptCmd::Cmd(Command::CreateRootText),
        8 => ScriptCmd::NewBlock(
            if rng.percent(30) {
                TextBlockKind::Heading {
                    level: 1 + rng.below(3) as u8,
                }
            } else {
                TextBlockKind::Paragraph
            },
            rng.below(blocks.len() + 2),
        ),
        9 => ScriptCmd::NewDataset(rng.below(100) as i64),
        10 => {
            let Some(&block) = rng.pick(&blocks) else {
                return ScriptCmd::NewDataset(1);
            };
            let others: Vec<ComponentId> =
                blocks.iter().copied().filter(|id| *id != block).collect();
            let before = if others.is_empty() || rng.percent(40) {
                BlockRef::Start
            } else {
                BlockRef::Component(*rng.pick(&others).unwrap())
            };
            let after = if others.is_empty() || rng.percent(40) {
                BlockRef::End
            } else {
                BlockRef::Component(*rng.pick(&others).unwrap())
            };
            ScriptCmd::Cmd(Command::MoveComponent {
                component_id: block,
                target: PlacementTarget::ScopeRoot,
                before,
                after,
            })
        }
        11 => {
            let Some(&component) = rng.pick(&components) else {
                return ScriptCmd::NewDataset(1);
            };
            ScriptCmd::Cmd(match rng.below(4) {
                0 => Command::DetachComponent {
                    component_id: component,
                },
                1 => Command::TombstoneComponent {
                    component_id: component,
                },
                2 => Command::RestoreComponent {
                    component_id: component,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
                _ => Command::AttachComponent {
                    component_id: component,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            })
        }
        12 => {
            let datasets = components_of(runtime, "core.dataset");
            let Some(&dataset) = rng.pick(&datasets) else {
                return ScriptCmd::NewDataset(2);
            };
            ScriptCmd::Cmd(set_int_cell(
                dataset,
                if rng.percent(50) { "row" } else { "other" },
                "score",
                rng.below(1000) as i64,
            ))
        }
        13 => {
            *custom += 1;
            let mut manifest = ComponentRegistry::official()
                .definition(&ComponentDefinitionKey {
                    type_id: "core.dataset".into(),
                    schema_version: 1,
                })
                .unwrap()
                .manifest()
                .unwrap();
            let CanonicalValue::Map(entries) = &mut manifest else {
                panic!("official manifests are maps")
            };
            for (key, value) in entries.iter_mut() {
                if key == &CanonicalValue::Text("type_id".into()) {
                    *value = CanonicalValue::Text(format!("x.custom.{custom}"));
                }
            }
            ScriptCmd::Cmd(Command::AppendRegistryDefinitions {
                definitions: vec![manifest],
            })
        }
        14 => ScriptCmd::Cmd(Command::InsertText {
            text_id: TextId::from_bytes([0xab; 16]),
            scalar_index: 0,
            text: "ghost".into(),
        }),
        _ => {
            let Some(&text) = rng.pick(&texts) else {
                return ScriptCmd::Cmd(Command::CreateRootText);
            };
            ScriptCmd::Cmd(Command::DeleteText {
                text_id: text,
                start_scalar: 0,
                end_scalar: scalar_len(runtime, text) + 3,
            })
        }
    }
}

fn generate_script(rng: &mut Rng, runtime: &DocumentRuntime, custom: &mut u32) -> Vec<ScriptCmd> {
    (0..1 + rng.below(3))
        .map(|_| generate_command(rng, runtime, custom))
        .collect()
}

/// A single forged operation over the state of `runtime`, authored by a fresh actor that depends on
/// the current heads. Most are refused; a placement among the existing blocks is accepted with a
/// diagnostic or refused, and both are decided alike.
fn forged_remote(rng: &mut Rng, runtime: &DocumentRuntime, counter: u8) -> Vec<u8> {
    let forger = ActorId::from_bytes([0xc0 + counter; 16]);
    let operation = if rng.percent(60) {
        invalid_operation(rng.below(INVALID_KINDS), runtime, forger).1
    } else {
        let components: Vec<ComponentId> = runtime
            .component_kernel
            .generic_components()
            .map(|component| component.component_id())
            .collect();
        let component = *rng.pick(&components).unwrap();
        let other = *rng.pick(&components).unwrap();
        let action = match rng.below(5) {
            0 => PlacementAction::Detach,
            1 => PlacementAction::Tombstone,
            2 => PlacementAction::Attach {
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(other),
                after: BlockRef::End,
            },
            3 => PlacementAction::Move {
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::Component(other),
            },
            _ => PlacementAction::Restore {
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        };
        Operation::ComponentPlacement(ComponentPlacementOp {
            component_id: component,
            action,
        })
    };
    forged_change(
        runtime,
        forger,
        runtime.graph().version().heads.into_iter().collect(),
        vec![operation],
    )
}

/// One sequence: `steps` steps over a pair of runtimes and a peer that authors remote changes.
fn run_sequence(seed: u64, steps: usize, report: &mut Report) {
    let mut rng = Rng::new(seed);
    let mut custom = 0u32;
    let mut pair = Pair::new(base_document("0000000000000000000000000000000a"));
    let mut peer = pair.p.clone();
    peer.set_actor(actor("0000000000000000000000000000000b"));
    // Changes the peer authored, in authoring order, not yet delivered to the pair.
    let mut to_pair: VecDeque<Vec<u8>> = VecDeque::new();
    // Local changes of the pair that can be undone.
    let mut undoable: Vec<ChangeId> = Vec::new();
    let mut forged = 0u8;
    report.sequences += 1;
    for index in 0..steps {
        let label = format!("seed {seed} step {index}");
        match rng.below(100) {
            0..=24 => {
                let script = generate_script(&mut rng, &pair.p, &mut custom);
                let commands: Vec<Command> = script
                    .iter()
                    .filter_map(|step| match step {
                        ScriptCmd::Cmd(command) => Some(command.clone()),
                        _ => None,
                    })
                    .collect();
                if commands.is_empty() {
                    continue;
                }
                let only_inserts = commands
                    .iter()
                    .all(|command| matches!(command, Command::InsertText { .. }));
                if let Ok(summary) = pair.step(&label, &Action::Transact(commands), report) {
                    if let (true, Some(change)) = (only_inserts, summary.change) {
                        undoable.push(change);
                    }
                }
            }
            25..=39 => {
                let script = generate_script(&mut rng, &pair.p, &mut custom);
                let commit = rng.percent(85);
                let _ = pair.step(&label, &Action::Script(script, commit), report);
            }
            40..=47 => {
                let Some(&target) = rng.pick(&undoable) else {
                    continue;
                };
                let _ = pair.step(&label, &Action::Undo(target), report);
            }
            48..=67 => {
                // The peer authors a change over its own state.
                let script = generate_script(&mut rng, &peer, &mut custom);
                let commands: Vec<Command> = script
                    .iter()
                    .filter_map(|step| match step {
                        ScriptCmd::Cmd(command) => Some(command.clone()),
                        _ => None,
                    })
                    .collect();
                if commands.is_empty() {
                    continue;
                }
                if let Ok(result) =
                    peer.transact_deferred_hash(TransactionMetadata::default(), &commands)
                {
                    to_pair.push_back(result.outbound_change);
                }
            }
            68..=86 => {
                if to_pair.is_empty() {
                    continue;
                }
                // Mostly in order, sometimes the second first (the pair holds it pending), and the
                // silent and batch entries as well.
                let skip = usize::from(to_pair.len() > 1 && rng.percent(30));
                let change = to_pair.remove(skip).unwrap();
                match rng.below(4) {
                    0 => {
                        let _ = pair.step(&label, &Action::Silent(change), report);
                    }
                    1 if !to_pair.is_empty() => {
                        let second = to_pair.pop_front().unwrap();
                        let _ = pair.step(&label, &Action::Batch(vec![change, second]), report);
                    }
                    _ => {
                        let _ = pair.step(&label, &Action::Apply(change), report);
                    }
                }
            }
            87..=93 => {
                forged = forged.wrapping_add(1);
                let change = forged_remote(&mut rng, &pair.p, forged % 60);
                let _ = pair.step(&label, &Action::Apply(change), report);
            }
            94..=96 => {
                // A forgery that waits for the oldest undelivered change of the peer: it is pending
                // until that change arrives, and then its promotion is refused and quarantined.
                let Some(front) = to_pair.pop_front() else {
                    continue;
                };
                forged = forged.wrapping_add(1);
                let dependency = ChangeRecord::decode(&front).unwrap().id();
                let forger = ActorId::from_bytes([0xa0 + forged % 16; 16]);
                let (_, invalid) = invalid_operation(rng.below(INVALID_KINDS), &pair.p, forger);
                let mut dependencies: Vec<ChangeId> =
                    pair.p.graph().version().heads.into_iter().collect();
                dependencies.push(dependency);
                let waiting = forged_change(&pair.p, forger, dependencies, vec![invalid]);
                let _ = pair.step(&label, &Action::Apply(waiting), report);
                let _ = pair.step(&label, &Action::Apply(front), report);
            }
            _ => {
                // The pair's accepted changes reach the peer, so its next change depends on them.
                let known: Vec<ChangeId> = pair.p.graph().accepted().keys().copied().collect();
                for id in known {
                    if let Some(record) = pair.p.graph().record(&id) {
                        let _ = peer.apply_change(record.canonical_bytes());
                    }
                }
            }
        }
    }
    // Everything the peer authored reaches the pair at the end, in order.
    while let Some(change) = to_pair.pop_front() {
        let _ = pair.step(
            &format!("seed {seed} drain"),
            &Action::Apply(change),
            report,
        );
    }
}

#[test]
fn seeded_sequences_decide_alike_on_both_paths() {
    let mut report = Report::default();
    for seed in 1..=64 {
        run_sequence(seed, 48, &mut report);
    }
    println!("{report:#?}");
    assert!(report.mismatches.is_empty(), "{:#?}", report.mismatches);
    assert!(
        report.cost_violations.is_empty(),
        "the production path must clone no runtime and validate no snapshot in full: {:#?}",
        report.cost_violations
    );
    // The sequences cover what they claim to cover.
    for kind in [
        "local single command",
        "local transact",
        "transaction script commit",
        "undo",
        "remote apply with patches",
        "remote silent apply",
    ] {
        let (accepted, _) = report.by_kind.get(kind).copied().unwrap_or_default();
        assert!(accepted > 0, "no {kind} was ever accepted");
    }
    assert!(report.rejected > 0, "no step was ever rejected");
    assert!(report.promotions > 0, "no promotion ever occurred");
    assert!(report.quarantines > 0, "no quarantine ever occurred");
    assert!(
        report.patches_compared > 100,
        "too few patches were compared"
    );
}

#[test]
fn fork_replacement_and_pending_forks_decide_alike_on_both_paths() {
    // Two changes of one actor and sequence are a fork. The lower identity wins: when it is ready it
    // replaces the accepted winner (the stores are rebuilt from the graph), and when it waits for a
    // dependency it is pending while it has already quarantined the winner, and the dependency later
    // promotes it. Every path (patches, silent, batch) decides alike on both sides.
    let document_id = DocumentId::from_bytes([0x47; 16]);
    let scope_id = ScopeId::from_bytes([0x48; 16]);
    let fork_actor = actor("0000000000000000000000000000004a");
    let dependency_actor = actor("0000000000000000000000000000004b");
    let mut base = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000001"),
    );
    let created = base
        .transact(
            TransactionMetadata::default(),
            &[base.dataset_command(&dataset_fields())],
        )
        .unwrap();
    let dataset_id = created_component_of_commit(&created);
    let create_id = created.change_id;
    let dependency = bytes_of(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: dependency_actor,
        actor_sequence: 1,
        dependencies: vec![create_id],
        transaction_id: TransactionId::from_bytes([0xd0; 16]),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![Operation::MergeBarrier],
    });
    let dependency_id = ChangeRecord::decode(&dependency).unwrap().id();
    let make_fork = |nonce: u8, value: i64, waits: bool| {
        let mut dependencies = vec![create_id];
        if waits {
            dependencies.push(dependency_id);
        }
        let bytes = bytes_of(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id: fork_actor,
            actor_sequence: 1,
            dependencies,
            transaction_id: TransactionId::from_bytes([nonce; 16]),
            metadata: collab_types::ChangeMetadata::default(),
            operations: vec![cell_write_operation(dataset_id, "row", "score", value)],
        });
        (ChangeRecord::decode(&bytes).unwrap().id(), bytes)
    };
    let high = (1u8..=64)
        .map(|nonce| make_fork(nonce, 9, false))
        .max_by_key(|candidate| candidate.0)
        .unwrap();
    let low_ready = (65u8..=128)
        .map(|nonce| make_fork(nonce, 2, false))
        .min_by_key(|candidate| candidate.0)
        .unwrap();
    let low_waiting = (129u8..=192)
        .map(|nonce| make_fork(nonce, 3, true))
        .min_by_key(|candidate| candidate.0)
        .unwrap();
    assert!(
        low_ready.0 < high.0 && low_waiting.0 < high.0,
        "the forks must replace"
    );

    let mut report = Report::default();
    type Make = fn(Vec<u8>) -> Action;
    let paths: [(&str, Make); 3] = [
        ("patch", Action::Apply),
        ("silent", Action::Silent),
        ("batch", |bytes| Action::Batch(vec![bytes])),
    ];
    for (name, make) in paths {
        // A ready lower fork replaces the accepted winner.
        let mut pair = Pair::new(base.clone());
        pair.step(&format!("{name}: high"), &make(high.1.clone()), &mut report)
            .unwrap();
        pair.step(
            &format!("{name}: ready low"),
            &make(low_ready.1.clone()),
            &mut report,
        )
        .unwrap();
        assert_eq!(
            pair.p
                .dataset(dataset_id)
                .unwrap()
                .visible_cell("row", "score"),
            Some(DatasetCellValue::Int(2)),
            "{name}: the lower fork won"
        );
        // A waiting lower fork has already quarantined the winner, and its dependency promotes it.
        let mut pair = Pair::new(base.clone());
        pair.step(&format!("{name}: high"), &make(high.1.clone()), &mut report)
            .unwrap();
        let waiting = pair
            .step(
                &format!("{name}: waiting low"),
                &make(low_waiting.1.clone()),
                &mut report,
            )
            .unwrap();
        assert_eq!(waiting.pending, 1, "{name}: the lower fork waits");
        let step = pair
            .step(
                &format!("{name}: dependency"),
                &make(dependency.clone()),
                &mut report,
            )
            .unwrap();
        eprintln!(
            "DEBUG {name}: step {step:?} accepted {} pending {} quarantined {} cell p {:?} r {:?}",
            pair.p.graph().accepted().len(),
            pair.p.graph().pending().len(),
            pair.p.graph().quarantined().len(),
            pair.p
                .dataset(dataset_id)
                .unwrap()
                .visible_cell("row", "score"),
            pair.r
                .dataset(dataset_id)
                .unwrap()
                .visible_cell("row", "score")
        );
        assert_eq!(
            pair.p
                .dataset(dataset_id)
                .unwrap()
                .visible_cell("row", "score"),
            Some(DatasetCellValue::Int(3)),
            "{name}: the promoted lower fork won"
        );
    }
    println!("{report:#?}");
    assert!(report.mismatches.is_empty(), "{:#?}", report.mismatches);
    assert!(
        report.cost_violations.is_empty(),
        "{:#?}",
        report.cost_violations
    );
}
