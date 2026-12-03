//! The commands of the vector suites (RM4.5 R5).
//!
//! The runtime executes generic commands only. A vector that creates a block, a dataset, a cell, or
//! a view is described here as a [`VectorCommand`], and the Rust reference expands it into the
//! generic commands that a host sends (`CreateComponent`, `AttachComponent`, `SetField`), through
//! the sugar of `collab_runtime::sugar` that the TypeScript and Swift connectors mirror. A surface
//! that takes host command bytes expands the same description in `host_surface`, so every surface
//! reaches the same operations, change identifiers, and state hashes.

use crate::regenerate::official_pinned_key;
use collab_runtime::sugar::{self, BlockPlacer, TextBlockKind};
use collab_runtime::{CommitResult, DocumentRuntime};
use collab_types::{
    CanonicalValue, Command, CommandResult, ComponentId, ComponentReference, DatasetCellValue,
    DatasetField, Result, ScopeId, TransactionHandle, TransactionMetadata,
};
use std::collections::BTreeMap;

/// A command of a vector suite: a host command, or a component command that expands into host
/// commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VectorCommand {
    /// A command that is already a host command (text, comment, and generic commands).
    Host(Command),
    /// A paragraph or heading, created and then attached at `block_index` (ADR-0022 decision 8.1).
    TextBlock {
        kind: TextBlockKind,
        block_index: usize,
    },
    /// A dataset with `fields` as its columns.
    Dataset { fields: Vec<DatasetField> },
    /// A write of one cell of a dataset.
    DatasetCell {
        dataset_id: ComponentId,
        row_id: String,
        field_id: String,
        value: DatasetCellValue,
    },
    /// A table view over a dataset.
    TableView { dataset_id: ComponentId },
    /// A chart view over a dataset with its label and value columns.
    ChartView {
        dataset_id: ComponentId,
        label_field_id: String,
        value_field_id: String,
    },
}

impl From<Command> for VectorCommand {
    fn from(command: Command) -> Self {
        Self::Host(command)
    }
}

/// Executes `command` as steps of the open transaction `handle` of `runtime`. A block is two steps
/// (its creation, then its placement from the identity that the creation reported) and `placer`
/// knows the blocks that the transaction already placed; every other command is one step.
pub fn execute_vector(
    runtime: &mut DocumentRuntime,
    handle: TransactionHandle,
    placer: &mut BlockPlacer,
    command: &VectorCommand,
) -> Result<CommandResult> {
    let step = match command {
        VectorCommand::Host(command) => command.clone(),
        VectorCommand::TextBlock { kind, block_index } => {
            return placer.place_text_block(runtime, handle, *kind, *block_index);
        }
        VectorCommand::Dataset { fields } => sugar::create_dataset_command(runtime, fields)?,
        VectorCommand::DatasetCell {
            dataset_id,
            row_id,
            field_id,
            value,
        } => sugar::set_dataset_cell_command(*dataset_id, row_id, field_id, value)?,
        VectorCommand::TableView { dataset_id } => {
            sugar::create_table_view_command(runtime, *dataset_id)?
        }
        VectorCommand::ChartView {
            dataset_id,
            label_field_id,
            value_field_id,
        } => {
            sugar::create_chart_view_command(runtime, *dataset_id, label_field_id, value_field_id)?
        }
    };
    runtime.execute(handle, step)
}

/// Commits `commands` as one change of `runtime`. A list of host commands is the runtime's one-shot
/// path; a list with a component command is one transaction, each command stepped in order, with an
/// abort when a step fails.
pub fn transact_vectors(
    runtime: &mut DocumentRuntime,
    metadata: TransactionMetadata,
    commands: &[VectorCommand],
) -> Result<CommitResult> {
    if let Some(host) = commands
        .iter()
        .map(|command| match command {
            VectorCommand::Host(command) => Some(command.clone()),
            _ => None,
        })
        .collect::<Option<Vec<Command>>>()
    {
        // A list of host commands is the runtime's own one-shot path.
        return runtime.transact(metadata, &host);
    }
    let mut placer = BlockPlacer::new(runtime)?;
    let handle = runtime.begin_transaction(metadata)?;
    for command in commands {
        if let Err(error) = execute_vector(runtime, handle, &mut placer, command) {
            runtime.abort(handle)?;
            return Err(error);
        }
    }
    runtime.commit(handle)
}

/// The `CreateComponent` command of a block of `kind`, with the official definition pinned by the
/// reference (no runtime is read). A binding that takes host commands sends it as the creating step
/// of a block.
pub fn block_create_command(kind: TextBlockKind) -> std::result::Result<Command, String> {
    let (type_id, initial_fields) = match kind {
        TextBlockKind::Paragraph => ("core.paragraph", BTreeMap::new()),
        TextBlockKind::Heading { level } => (
            "core.heading",
            BTreeMap::from([("level".to_owned(), CanonicalValue::Int(i128::from(level)))]),
        ),
    };
    Ok(Command::CreateComponent {
        definition: official_pinned_key(type_id)?,
        initial_fields,
        references: BTreeMap::new(),
    })
}

/// The one host command of a component command that is a single step (a dataset, a cell, a view),
/// or `None` for a block, which is two steps, and for a host command. The view references name the
/// scope `scope_id`. The official definitions are pinned by the reference, so a binding needs no
/// registry read to send it.
pub fn single_step_command(
    command: &VectorCommand,
    scope_id: ScopeId,
) -> std::result::Result<Option<Command>, String> {
    let reference = |dataset_id: &ComponentId| {
        BTreeMap::from([(
            "source".to_owned(),
            ComponentReference {
                target_scope: scope_id,
                target_component: *dataset_id,
            },
        )])
    };
    Ok(Some(match command {
        VectorCommand::Dataset { fields } => Command::CreateComponent {
            definition: official_pinned_key("core.dataset")?,
            initial_fields: BTreeMap::from([("columns".to_owned(), sugar::columns_value(fields))]),
            references: BTreeMap::new(),
        },
        VectorCommand::DatasetCell {
            dataset_id,
            row_id,
            field_id,
            value,
        } => sugar::set_dataset_cell_command(*dataset_id, row_id, field_id, value)
            .map_err(|error| format!("{error:?}"))?,
        VectorCommand::TableView { dataset_id } => Command::CreateComponent {
            definition: official_pinned_key("core.table-view")?,
            initial_fields: BTreeMap::new(),
            references: reference(dataset_id),
        },
        VectorCommand::ChartView {
            dataset_id,
            label_field_id,
            value_field_id,
        } => Command::CreateComponent {
            definition: official_pinned_key("core.chart-view")?,
            initial_fields: BTreeMap::from([
                (
                    "label_field".to_owned(),
                    CanonicalValue::Text(label_field_id.clone()),
                ),
                (
                    "value_field".to_owned(),
                    CanonicalValue::Text(value_field_id.clone()),
                ),
            ]),
            references: reference(dataset_id),
        },
        VectorCommand::Host(_) | VectorCommand::TextBlock { .. } => return Ok(None),
    }))
}
