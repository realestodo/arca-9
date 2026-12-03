//! Host-side builders of generic commands for the official components (RM4.5 R5).
//!
//! The runtime executes generic commands only (ADR-0022 decision 5, remediation decision D2): a
//! creating command is `CreateComponent` of a pinned definition, a field write is `SetField`, and a
//! placement is `AttachComponent`. A host that wants "a paragraph", "a dataset", or "a cell" builds
//! those commands, as the TypeScript and Swift connectors do from the registry keys of the runtime.
//! This module is the Rust host's version of that sugar: every function returns generic commands
//! or runs generic commands, and none of it is runtime semantics.
//!
//! A block is two steps, because the placement names the component that the creation derived
//! (ADR-0022 rule I4): [`BlockPlacer`] steps the creation, reads the created identity, and steps the
//! `AttachComponent` between the neighbors of the block index, including blocks that the same
//! transaction already placed.

use std::collections::BTreeMap;

use collab_snapshot::kernel::{dataset_cell_key, ComponentDefinitionKey};
use collab_types::{
    BlockRef, CanonicalValue, CollabError, Command, CommandResult, ComponentId, ComponentReference,
    CreatedIdentity, DatasetCellValue, DatasetField, DatasetFieldType, MarkValue,
    PinnedDefinitionKey, PlacementTarget, Result, TransactionHandle, TransactionMetadata,
};

use crate::{CommitResult, DocumentRuntime};

/// The kind of a text block: a `core.paragraph@1` or a `core.heading@1` of `level` 1 to 6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextBlockKind {
    Paragraph,
    Heading { level: u8 },
}

/// The definition `type_id@1` of the registry of `runtime`, pinned by content hash (ADR-0022 rule
/// R-c). A key that two registry entries share is a conflict (rule R-e): a host never pins a hash
/// from a key alone, so this refuses it with the registry's own error.
pub fn pinned_definition(runtime: &DocumentRuntime, type_id: &str) -> Result<PinnedDefinitionKey> {
    let key = ComponentDefinitionKey {
        type_id: type_id.to_owned(),
        schema_version: 1,
    };
    let definition_hash = runtime.component_registry().definition(&key)?.hash();
    Ok(PinnedDefinitionKey {
        type_id: key.type_id,
        schema_version: key.schema_version,
        definition_hash,
    })
}

fn create_component(
    definition: PinnedDefinitionKey,
    initial_fields: BTreeMap<String, CanonicalValue>,
    references: BTreeMap<String, ComponentReference>,
) -> Command {
    Command::CreateComponent {
        definition,
        initial_fields,
        references,
    }
}

/// `CreateComponent` of a paragraph or a heading (the heading `level` is a profile-state integer).
pub fn create_text_block_command(
    runtime: &DocumentRuntime,
    kind: TextBlockKind,
) -> Result<Command> {
    Ok(match kind {
        TextBlockKind::Paragraph => create_component(
            pinned_definition(runtime, "core.paragraph")?,
            BTreeMap::new(),
            BTreeMap::new(),
        ),
        TextBlockKind::Heading { level } => create_component(
            pinned_definition(runtime, "core.heading")?,
            BTreeMap::from([("level".to_owned(), CanonicalValue::Int(i128::from(level)))]),
            BTreeMap::new(),
        ),
    })
}

/// The `columns` value of a dataset creation (ADR-0023 rule D1).
pub fn columns_value(fields: &[DatasetField]) -> CanonicalValue {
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

/// The value of a dataset cell (ADR-0023 rule D3).
pub fn cell_value(value: &DatasetCellValue) -> CanonicalValue {
    match value {
        DatasetCellValue::Text(text) => CanonicalValue::Text(text.clone()),
        DatasetCellValue::Int(number) => CanonicalValue::Int(i128::from(*number)),
    }
}

/// `CreateComponent` of a `core.dataset@1` with `fields` as its columns.
pub fn create_dataset_command(
    runtime: &DocumentRuntime,
    fields: &[DatasetField],
) -> Result<Command> {
    Ok(create_component(
        pinned_definition(runtime, "core.dataset")?,
        BTreeMap::from([("columns".to_owned(), columns_value(fields))]),
        BTreeMap::new(),
    ))
}

/// `SetField` on the `cells` map of a dataset (ADR-0023 rules D2 and D3).
pub fn set_dataset_cell_command(
    dataset_id: ComponentId,
    row_id: &str,
    field_id: &str,
    value: &DatasetCellValue,
) -> Result<Command> {
    Ok(Command::SetField {
        component_id: dataset_id,
        field: "cells".to_owned(),
        key: Some(dataset_cell_key(row_id, field_id)?),
        value: MarkValue::Set(cell_value(value)),
    })
}

/// The `source` reference of a view to its dataset in the scope of `runtime` (ADR-0023 rule V1).
fn source_reference(runtime: &DocumentRuntime, dataset_id: ComponentId) -> ComponentReference {
    ComponentReference {
        target_scope: runtime.scope_id(),
        target_component: dataset_id,
    }
}

/// `CreateComponent` of a `core.table-view@1` over `dataset_id`.
pub fn create_table_view_command(
    runtime: &DocumentRuntime,
    dataset_id: ComponentId,
) -> Result<Command> {
    Ok(create_component(
        pinned_definition(runtime, "core.table-view")?,
        BTreeMap::new(),
        BTreeMap::from([("source".to_owned(), source_reference(runtime, dataset_id))]),
    ))
}

/// `CreateComponent` of a `core.chart-view@1` over `dataset_id` with its label and value columns.
pub fn create_chart_view_command(
    runtime: &DocumentRuntime,
    dataset_id: ComponentId,
    label_field_id: &str,
    value_field_id: &str,
) -> Result<Command> {
    Ok(create_component(
        pinned_definition(runtime, "core.chart-view")?,
        BTreeMap::from([
            (
                "label_field".to_owned(),
                CanonicalValue::Text(label_field_id.to_owned()),
            ),
            (
                "value_field".to_owned(),
                CanonicalValue::Text(value_field_id.to_owned()),
            ),
        ]),
        BTreeMap::from([("source".to_owned(), source_reference(runtime, dataset_id))]),
    ))
}

/// The identity of the component that a step or commit reports first (ADR-0022 decision 2.1).
pub fn created_component(created: &[CreatedIdentity]) -> Result<ComponentId> {
    match created.first() {
        Some(CreatedIdentity::Component(component_id)) => Ok(*component_id),
        _ => Err(CollabError::Structural(
            "a creating step reports its component first".into(),
        )),
    }
}

/// Places created blocks at indices among the attached text blocks of the scope root. It starts
/// from the committed order and records every block that it places, so a transaction that places
/// several blocks names the neighbors that it placed itself (the committed order does not hold
/// them yet).
#[derive(Debug, Clone)]
pub struct BlockPlacer {
    order: Vec<ComponentId>,
}

impl BlockPlacer {
    /// A placer over the committed text-block order of `runtime`.
    pub fn new(runtime: &DocumentRuntime) -> Result<Self> {
        Ok(Self {
            order: runtime.text_block_order()?,
        })
    }

    /// The order that the placer knows: the committed blocks and the blocks it placed.
    pub fn order(&self) -> &[ComponentId] {
        &self.order
    }

    /// Creates a text block of `kind` and places it at `block_index`, inside `handle`.
    pub fn place_text_block(
        &mut self,
        runtime: &mut DocumentRuntime,
        handle: TransactionHandle,
        kind: TextBlockKind,
        block_index: usize,
    ) -> Result<CommandResult> {
        let create = create_text_block_command(runtime, kind)?;
        self.place(runtime, handle, create, block_index)
    }

    /// Steps `create` (a creating command) and the `AttachComponent` that places the created
    /// component at `block_index`, inside `handle`. The result merges the patches of the two steps
    /// and lists the created identities of the creating step.
    pub fn place(
        &mut self,
        runtime: &mut DocumentRuntime,
        handle: TransactionHandle,
        create: Command,
        block_index: usize,
    ) -> Result<CommandResult> {
        if block_index > self.order.len() {
            return Err(CollabError::InvalidRange);
        }
        let before = match block_index.checked_sub(1) {
            None => BlockRef::Start,
            Some(previous) => BlockRef::Component(self.order[previous]),
        };
        let after = self
            .order
            .get(block_index)
            .copied()
            .map_or(BlockRef::End, BlockRef::Component);
        let created = runtime.execute(handle, create)?;
        let component_id = created_component(&created.created)?;
        let placed = runtime.execute(
            handle,
            Command::AttachComponent {
                component_id,
                target: PlacementTarget::ScopeRoot,
                before,
                after,
            },
        )?;
        self.order.insert(block_index, component_id);
        let mut patches = created.patches;
        patches.extend(placed.patches);
        let mut identities = created.created;
        identities.extend(placed.created);
        Ok(CommandResult {
            patches,
            created: identities,
        })
    }
}

/// Creates and places `blocks` (a kind and a block index each) as one change: every block is placed
/// at its index among the blocks that the earlier ones of the change placed. The commit result
/// lists the created component and owned text of each block, in order. A failing step aborts the
/// transaction and leaves the runtime unchanged.
pub fn transact_text_blocks(
    runtime: &mut DocumentRuntime,
    metadata: TransactionMetadata,
    blocks: &[(TextBlockKind, usize)],
) -> Result<CommitResult> {
    let mut placer = BlockPlacer::new(runtime)?;
    let handle = runtime.begin_transaction(metadata)?;
    for (kind, block_index) in blocks {
        let step = create_text_block_command(runtime, *kind)
            .and_then(|create| placer.place(runtime, handle, create, *block_index));
        if let Err(error) = step {
            runtime.abort(handle)?;
            return Err(error);
        }
    }
    runtime.commit(handle)
}

/// Creates a text block of `kind` at `block_index` and places it, as one change.
pub fn transact_text_block(
    runtime: &mut DocumentRuntime,
    metadata: TransactionMetadata,
    kind: TextBlockKind,
    block_index: usize,
) -> Result<CommitResult> {
    transact_text_blocks(runtime, metadata, &[(kind, block_index)])
}
