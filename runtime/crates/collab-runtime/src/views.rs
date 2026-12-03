//! Table and chart projections, derived from the generic registers of their source dataset
//! (RM4.5 R2c; ADR-0023 rules V1 to V3).
//!
//! A projection is never canonical. The read models of the dataset and of the views are in
//! `collab_snapshot::kernel` (`DatasetView`, `DerivedView`), and this module only derives the
//! rows of a table and the points of a chart from them.

use super::*;
use collab_snapshot::kernel::{ComponentKernelMetadata, DatasetView, DerivedView, DerivedViewKind};

/// The visible cells of one row of a dataset, by field identifier.
pub(crate) type RowCells = BTreeMap<String, DatasetCellValue>;

/// The visible cells of one row of `dataset_id`, empty when the dataset or the row does not exist.
pub(crate) fn row_cells(
    kernel: &ComponentKernelMetadata,
    dataset_id: ComponentId,
    row_id: &str,
) -> RowCells {
    let Some(dataset) = kernel.dataset(dataset_id) else {
        return RowCells::new();
    };
    dataset
        .fields()
        .iter()
        .filter_map(|field| {
            dataset
                .visible_cell(row_id, &field.field_id)
                .map(|value| (field.field_id.clone(), value))
        })
        .collect()
}

pub(crate) fn table_projection_for(
    kernel: &ComponentKernelMetadata,
    component_id: ComponentId,
) -> Result<TableProjection> {
    let view = kernel
        .derived_view(component_id)
        .filter(|view| matches!(view.kind, DerivedViewKind::Table))
        .ok_or(CollabError::InvalidRange)?;
    let dataset = kernel
        .dataset(view.dataset_id)
        .ok_or(CollabError::InvalidRange)?;
    let rows = dataset
        .visible_rows()
        .into_iter()
        .map(|(row_id, cells)| TableProjectionRow {
            row_id,
            cells: dataset
                .fields()
                .iter()
                .map(|field| (field.field_id.clone(), cells.get(&field.field_id).cloned()))
                .collect(),
        })
        .collect();
    Ok(TableProjection {
        component_id,
        dataset_id: view.dataset_id,
        fields: dataset.fields().to_vec(),
        rows,
    })
}

/// Whether the columns that a chart names have the types that rule V2 requires: a text column for
/// the label and an int column for the value.
pub(crate) fn chart_fields_are_valid(
    dataset: &DatasetView<'_>,
    label_field: &str,
    value_field: &str,
) -> bool {
    dataset.column_type(label_field) == Some(DatasetFieldType::Text)
        && dataset.column_type(value_field) == Some(DatasetFieldType::Int)
}

/// The point of a chart for one row (ADR-0023 rule D5: a row exists through its visible cells):
/// a row that has a text label cell and an int value cell.
pub(crate) fn chart_point(
    row_id: &str,
    cells: &RowCells,
    label_field: &str,
    value_field: &str,
) -> Option<ChartPoint> {
    let Some(DatasetCellValue::Text(label)) = cells.get(label_field) else {
        return None;
    };
    let Some(DatasetCellValue::Int(value)) = cells.get(value_field) else {
        return None;
    };
    Some(ChartPoint {
        row_id: row_id.to_owned(),
        label: label.clone(),
        value: *value,
    })
}

/// The points of a chart, or `None` when its projection is invalid (rule V2): the source is
/// missing, or a named column is missing or has the wrong type.
pub(crate) fn chart_points(
    kernel: &ComponentKernelMetadata,
    view: &DerivedView,
) -> Option<Vec<ChartPoint>> {
    let DerivedViewKind::Chart {
        label_field,
        value_field,
    } = &view.kind
    else {
        return None;
    };
    let dataset = kernel.dataset(view.dataset_id)?;
    if !chart_fields_are_valid(&dataset, label_field, value_field) {
        return None;
    }
    Some(
        dataset
            .visible_rows()
            .iter()
            .filter_map(|(row_id, cells)| chart_point(row_id, cells, label_field, value_field))
            .collect(),
    )
}

pub(crate) fn chart_projection_for(
    kernel: &ComponentKernelMetadata,
    component_id: ComponentId,
) -> Result<ChartProjection> {
    let view = kernel
        .derived_view(component_id)
        .ok_or(CollabError::InvalidRange)?;
    let DerivedViewKind::Chart {
        label_field,
        value_field,
    } = &view.kind
    else {
        return Err(CollabError::InvalidRange);
    };
    let points = chart_points(kernel, &view).ok_or(CollabError::InvalidRange)?;
    Ok(ChartProjection {
        component_id,
        dataset_id: view.dataset_id,
        label_field_id: label_field.clone(),
        value_field_id: value_field.clone(),
        points,
    })
}
