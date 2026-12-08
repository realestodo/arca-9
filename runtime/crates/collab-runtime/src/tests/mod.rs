//! Runtime tests split by theme (RM4.2 item 1). Helpers live here; test bodies are verbatim.

pub(super) use super::*;
use crate::document::DocumentRuntime;
pub(super) use crate::sugar::{self, TextBlockKind};
use collab_snapshot::kernel::{dataset_cell_key, DATASET_CELLS};
use collab_types::ActorId;
pub(super) use collab_types::DatasetField;

mod blocks;
mod causal;
mod comments;
mod dataset;
mod generic;
mod inlines;
mod marks;
mod misc;
mod p3_cost;
mod p3_differential;
mod p5_staging;
mod reference;
mod remote;
mod rtext_order;
mod scope_policy;
mod snapshot;
mod successor;
mod text;
mod transactions;
mod undo;
mod undo_stack;

/// Test-side calls that build generic commands for the official components (RM4.5 R5). The runtime
/// itself executes generic commands only; these drive the host-side sugar of `crate::sugar`.
pub(crate) trait Sugar {
    /// One change that creates a text block and places it at `block_index` (two generic steps).
    fn transact_block(&mut self, kind: TextBlockKind, block_index: usize) -> Result<CommitResult>;
    /// Like `transact_block`, for the deferred-hash commit path.
    fn transact_block_deferred(
        &mut self,
        kind: TextBlockKind,
        block_index: usize,
    ) -> Result<DeferredCommitResult>;
    fn dataset_command(&self, fields: &[DatasetField]) -> Command;
    fn table_view_command(&self, dataset_id: ComponentId) -> Command;
    fn chart_view_command(&self, dataset_id: ComponentId, label: &str, value: &str) -> Command;
}

impl Sugar for DocumentRuntime {
    fn transact_block(&mut self, kind: TextBlockKind, block_index: usize) -> Result<CommitResult> {
        sugar::transact_text_block(self, TransactionMetadata::default(), kind, block_index)
    }

    fn transact_block_deferred(
        &mut self,
        kind: TextBlockKind,
        block_index: usize,
    ) -> Result<DeferredCommitResult> {
        let mut placer = sugar::BlockPlacer::new(self)?;
        let handle = self.begin_transaction(TransactionMetadata::default())?;
        if let Err(error) = placer.place_text_block(self, handle, kind, block_index) {
            self.abort(handle)?;
            return Err(error);
        }
        self.commit_deferred_hash(handle)
    }

    fn dataset_command(&self, fields: &[DatasetField]) -> Command {
        sugar::create_dataset_command(self, fields).unwrap()
    }

    fn table_view_command(&self, dataset_id: ComponentId) -> Command {
        sugar::create_table_view_command(self, dataset_id).unwrap()
    }

    fn chart_view_command(&self, dataset_id: ComponentId, label: &str, value: &str) -> Command {
        sugar::create_chart_view_command(self, dataset_id, label, value).unwrap()
    }
}

pub(crate) fn actor(hex: &str) -> ActorId {
    ActorId::from_hex(hex).unwrap()
}

/// The root text that a commit created (ADR-0022 decision 2.3, RT1): the host never chooses a text
/// identity, it reads the one that the creating operation 36 derived.
pub(crate) fn created_root_text_of(result: &CommitResult) -> TextId {
    match result.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text creation reports exactly one root text, got {other:?}"),
    }
}

/// Creates a root text holding `text` (the operation 36 and its first insert, one change) and
/// returns the identity that it derived.
pub(crate) fn seed_root(runtime: &mut DocumentRuntime, text: &str) -> TextId {
    created_root_text_of(&runtime.seed_root_text(text).unwrap())
}

/// The root text that the first operation of the next change of `runtime` will derive (ADR-0022
/// rule I4): a host that puts `CreateRootText` first in a change may name the text in that change.
pub(crate) fn predicted_root_text(runtime: &DocumentRuntime) -> TextId {
    collab_history::root_text_id_for_create(
        OperationId::new(runtime.actor_id(), runtime.next_sequence, 0).unwrap(),
    )
    .unwrap()
}

/// Steps a `CreateRootText` inside the open transaction `handle` and returns the identity that the
/// step reported (rule I4).
pub(crate) fn step_root_text(runtime: &mut DocumentRuntime, handle: TransactionHandle) -> TextId {
    let result = runtime.execute(handle, Command::CreateRootText).unwrap();
    match result.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text step reports exactly one root text, got {other:?}"),
    }
}

/// The root text that the operation 36 at (`actor`, `sequence`, `index`) derives, for a test that
/// builds a change body by hand (rule I4).
pub(crate) fn root_text_of(actor: ActorId, sequence: u64, index: u32) -> TextId {
    collab_history::root_text_id_for_create(OperationId::new(actor, sequence, index).unwrap())
        .unwrap()
}

/// Creates an empty root text in its own change and returns the identity that it derived.
pub(crate) fn create_root(runtime: &mut DocumentRuntime) -> TextId {
    created_root_text_of(
        &runtime
            .transact(TransactionMetadata::default(), &[Command::CreateRootText])
            .unwrap(),
    )
}

/// The identity of the component that a command result reports first (ADR-0022 decision 2.1).
pub(crate) fn created_component_of(result: &CommandResult) -> ComponentId {
    match result.created.first() {
        Some(CreatedIdentity::Component(component_id)) => *component_id,
        other => panic!("a creating command reports its component first, got {other:?}"),
    }
}

/// A dataset (`name` text, `score` int) with a table and a chart view over it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DatasetIds {
    pub(crate) dataset: ComponentId,
    pub(crate) table: ComponentId,
    pub(crate) chart: ComponentId,
}

/// Creates a dataset, a table view, and a chart view, and writes `cells`, in one transaction that
/// is executed step by step: the views and the cells name the dataset by the identity that the
/// step result reports (RM4.5 R2c).
pub(crate) fn create_dataset_with_views(
    runtime: &mut DocumentRuntime,
    cells: &[(&str, &str, DatasetCellValue)],
) -> (DatasetIds, CommitResult) {
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let create = sugar::create_dataset_command(runtime, &dataset_fields()).unwrap();
    let dataset = created_component_of(&runtime.execute(handle, create).unwrap());
    let create = sugar::create_table_view_command(runtime, dataset).unwrap();
    let table = created_component_of(&runtime.execute(handle, create).unwrap());
    let create = sugar::create_chart_view_command(runtime, dataset, "name", "score").unwrap();
    let chart = created_component_of(&runtime.execute(handle, create).unwrap());
    for (row_id, field_id, value) in cells {
        let write = sugar::set_dataset_cell_command(dataset, row_id, field_id, value).unwrap();
        runtime.execute(handle, write).unwrap();
    }
    let result = runtime.commit(handle).unwrap();
    (
        DatasetIds {
            dataset,
            table,
            chart,
        },
        result,
    )
}

/// Creates a dataset with the fields of `dataset_fields` and returns its derived identity.
pub(crate) fn create_dataset(runtime: &mut DocumentRuntime) -> ComponentId {
    let create = sugar::create_dataset_command(runtime, &dataset_fields()).unwrap();
    let result = runtime
        .transact(TransactionMetadata::default(), &[create])
        .unwrap();
    created_component_of_commit(&result)
}

pub(crate) fn created_component_of_commit(result: &CommitResult) -> ComponentId {
    match result.created.first() {
        Some(CreatedIdentity::Component(component_id)) => *component_id,
        other => panic!("a creating command reports its component first, got {other:?}"),
    }
}

/// An operation 130 that writes an int cell of `dataset_id` (the lowering of SetDatasetCell), for
/// the hand-built changes of the tests.
pub(crate) fn cell_write_operation(
    dataset_id: ComponentId,
    row: &str,
    field: &str,
    value: i64,
) -> Operation {
    Operation::ComponentSetField(ComponentSetField {
        component_id: dataset_id,
        field: "cells".into(),
        key: Some(collab_snapshot::kernel::dataset_cell_key(row, field).unwrap()),
        value: MarkValue::Set(collab_types::CanonicalValue::Int(i128::from(value))),
    })
}

/// A command that lowers and is refused while it applies: a table view whose strong_local source
/// does not exist (ADR-0022 rule C5). The failure surfaces in the kernel, after lowering.
pub(crate) fn command_refused_during_apply(scope_id: ScopeId) -> Command {
    let definition_hash = collab_snapshot::kernel::ComponentRegistry::official()
        .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
            type_id: "core.table-view".into(),
            schema_version: 1,
        })
        .unwrap()
        .hash();
    Command::CreateComponent {
        definition: collab_types::PinnedDefinitionKey {
            type_id: "core.table-view".into(),
            schema_version: 1,
            definition_hash,
        },
        initial_fields: BTreeMap::new(),
        references: BTreeMap::from([(
            "source".to_owned(),
            collab_types::ComponentReference {
                target_scope: scope_id,
                target_component: ComponentId::from_bytes([0x7e; 16]),
            },
        )]),
    }
}

/// A write of an int cell.
pub(crate) fn set_int_cell(
    dataset_id: ComponentId,
    row_id: &str,
    field_id: &str,
    value: i64,
) -> Command {
    sugar::set_dataset_cell_command(dataset_id, row_id, field_id, &DatasetCellValue::Int(value))
        .unwrap()
}

/// The patch of a visible change of one dataset cell (ADR-0022 decision 9, rule P-C).
pub(crate) fn cell_changed(component_id: ComponentId, row_id: &str, field_id: &str) -> Patch {
    Patch::ComponentChanged {
        component_id,
        field_paths: vec![(
            DATASET_CELLS.to_owned(),
            Some(dataset_cell_key(row_id, field_id).unwrap()),
        )],
    }
}

/// The patch of a changed projection (ADR-0022 decision 9, rule P-D).
pub(crate) fn derived_changed(component_id: ComponentId) -> Patch {
    Patch::DerivedChanged { component_id }
}

/// The derived-projection patches of `ids`, in the order of a patch list: by component identity.
pub(crate) fn derived_in_order(ids: &[ComponentId]) -> Vec<Patch> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids.into_iter().map(derived_changed).collect()
}

/// `ComponentChanged` patches in the order of a patch list: by component identity.
pub(crate) fn changed_in_order(mut patches: Vec<Patch>) -> Vec<Patch> {
    patches.sort_by_key(|patch| match patch {
        Patch::ComponentChanged { component_id, .. } => *component_id,
        other => panic!("a ComponentChanged patch was expected, got {other:?}"),
    });
    patches
}

/// The visible `cells` keys that a write of every listed `(row, field)` changes, then the
/// `columns` field, as the field paths of a created dataset.
pub(crate) fn created_dataset_paths(cells: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
    let mut paths: Vec<(String, Option<String>)> = cells
        .iter()
        .map(|(row, field)| {
            (
                DATASET_CELLS.to_owned(),
                Some(dataset_cell_key(row, field).unwrap()),
            )
        })
        .collect();
    paths.sort();
    paths.push(("columns".to_owned(), None));
    paths
}

pub(crate) fn apply_text_patches(mut text: String, patches: &[Patch]) -> String {
    for patch in patches {
        match patch {
            Patch::TextInserted {
                range,
                text: inserted,
                ..
            } => {
                let start = byte_index_for_utf16_offset(&text, range.start);
                text.insert_str(start, inserted);
            }
            Patch::TextDeleted { range, .. } => {
                let start = byte_index_for_utf16_offset(&text, range.start);
                let end = byte_index_for_utf16_offset(&text, range.end());
                text.replace_range(start..end, "");
            }
            Patch::MarksChanged { .. }
            | Patch::InlineChanged { .. }
            | Patch::CommentChanged { .. }
            | Patch::ComponentInserted { .. }
            | Patch::ComponentRemoved { .. }
            | Patch::ComponentMoved { .. }
            | Patch::ComponentChanged { .. }
            | Patch::DerivedChanged { .. }
            | Patch::RegistryChanged { .. }
            | Patch::Unrecognized { .. } => {}
        }
    }
    text
}

pub(crate) fn byte_index_for_utf16_offset(text: &str, offset: usize) -> usize {
    let mut utf16 = 0usize;
    for (byte_index, scalar) in text.char_indices() {
        if utf16 == offset {
            return byte_index;
        }
        utf16 += scalar.len_utf16();
    }
    assert_eq!(utf16, offset);
    text.len()
}

pub(crate) fn dataset_fields() -> Vec<DatasetField> {
    vec![
        DatasetField {
            field_id: "name".into(),
            field_type: DatasetFieldType::Text,
        },
        DatasetField {
            field_id: "score".into(),
            field_type: DatasetFieldType::Int,
        },
    ]
}

/// The identity of the comment that a commit created (ADR-0022 decision 2.1).
pub(crate) fn created_comment(result: &CommitResult) -> CommentId {
    result
        .created
        .iter()
        .find_map(|identity| match identity {
            CreatedIdentity::Comment(comment_id) => Some(*comment_id),
            _ => None,
        })
        .expect("a comment creation reports its identity")
}

pub(crate) fn collapsed_comment(text_id: TextId, at: usize) -> Command {
    Command::CreateTextComment {
        text_id,
        start_scalar: at,
        end_scalar: at,
        body: "Caret note".into(),
        created_by: MetadataValue::Text("alice".into()),
        quoted_context: None,
    }
}

/// A full `from_parts` rebuild of the runtime's state: the reference
/// encoding the incremental (shared, primed) snapshot must match byte for
/// byte.
pub(crate) fn rebuilt_snapshot(runtime: &DocumentRuntime) -> Snapshot {
    Snapshot::from_parts(
        runtime.document_id,
        runtime.scope_id,
        &runtime.graph,
        runtime.snapshot_materialized_refs(),
        runtime.component_kernel.clone(),
    )
}

/// Asserts the primed incremental snapshot encoding (shared maps, shared
/// actor clock, spliced wrapper-entry fragments) is byte-identical to a
/// full rebuild, for both the nested canonical state and the blob, and
/// that the emitted blob survives strict canonical decoding.
pub(crate) fn assert_incremental_encoding_matches_rebuild(runtime: &DocumentRuntime) {
    let primed = runtime.current_snapshot();
    let primed_state = primed.canonical_state_bytes().unwrap();
    let primed_blob = primed.snapshot_blob_bytes().unwrap();
    let rebuilt = rebuilt_snapshot(runtime);
    assert_eq!(
        rebuilt.canonical_state_bytes().unwrap(),
        primed_state,
        "incremental canonical-state bytes must equal a full rebuild"
    );
    assert_eq!(
        rebuilt.snapshot_blob_bytes().unwrap(),
        primed_blob,
        "incremental snapshot blob bytes must equal a full rebuild"
    );
    assert_eq!(rebuilt.state_hash().unwrap(), primed.state_hash().unwrap());
    assert_eq!(
        rebuilt.snapshot_blob_hash().unwrap(),
        primed.snapshot_blob_hash().unwrap()
    );
    let decoded = Snapshot::decode_canonical(&primed_blob).unwrap();
    assert_eq!(decoded.state_hash().unwrap(), primed.state_hash().unwrap());
}

/// Rewrites a canonical change body so its dependency array is reversed
/// and its first dependency is repeated. The bytes stay a decodable
/// change-body v1 with a new `ChangeId`; the runtime must normalize the
/// dependency set internally and keep every snapshot encoding canonical.
pub(crate) fn reverse_and_duplicate_dependencies(change: &[u8]) -> Vec<u8> {
    let decoded = collab_codec::decode_canonical(change).unwrap();
    let collab_codec::CborValue::Array(mut items) = decoded else {
        panic!("change body must decode to an array");
    };
    let collab_codec::CborValue::Array(dependencies) = items[5].clone() else {
        panic!("change-body dependencies must be an array");
    };
    assert!(
        dependencies.len() >= 2,
        "need at least two dependencies to build a non-canonical order"
    );
    let mut reordered: Vec<_> = dependencies.into_iter().rev().collect();
    assert!(
        reordered.windows(2).any(|pair| {
            collab_codec::encode(&pair[0]).unwrap() > collab_codec::encode(&pair[1]).unwrap()
        }),
        "reversed dependency list must actually be descending somewhere"
    );
    reordered.push(reordered[0].clone());
    items[5] = collab_codec::CborValue::Array(reordered);
    collab_codec::encode(&collab_codec::CborValue::Array(items)).unwrap()
}
