//! The dataset profile of the generic component contract (RM4.5 R2c; ADR-0023 decision 1, rules D1
//! to D5), and the read model over the generic store that the typed dataset commands and the
//! table and chart projections use.
//!
//! A dataset is a component of the `core.dataset.v3` profile. Its `columns` field is an immutable
//! register that holds an array of `{field_id, type}` records. Its `cells` field is a `profile_map`
//! whose key is the lowercase hexadecimal encoding of the canonical CBOR of the two-element array
//! `[row-id, field-id]`, and whose registers are the registers of ADR-0022 decision 4. This module
//! only adds the dataset invariants that the closed value schemas cannot state: unique column
//! identifiers (D1), the key rule and the column-name rule (D2), the type of a cell value (D3),
//! and the refusal of Clear (D4).

use super::*;
use collab_codec::decode_canonical;
use collab_types::{DatasetCellValue, DatasetField, DatasetFieldType, MarkValue, ProfileRegister};

/// The name of the columns field and of the cells field of the dataset profile.
pub const DATASET_COLUMNS: &str = "columns";
pub const DATASET_CELLS: &str = "cells";

/// Row and field identifiers are text of 1 to 64 bytes (ADR-0023 rule D2).
const MAX_IDENTIFIER_BYTES: usize = 64;

fn identifier_ok(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_IDENTIFIER_BYTES
}

/// The key of a dataset cell: the lowercase hexadecimal encoding of the canonical CBOR of the
/// two-element array `[row-id, field-id]` (ADR-0023 rule D2). Both identifiers are text of 1 to 64
/// bytes.
pub fn dataset_cell_key(row_id: &str, field_id: &str) -> Result<String> {
    if !identifier_ok(row_id) || !identifier_ok(field_id) {
        return Err(Error::InvalidEnvelope.into());
    }
    let bytes = encode(&CborValue::Array(vec![
        CborValue::Text(row_id.to_owned()),
        CborValue::Text(field_id.to_owned()),
    ]))
    .map_err(crate::codec_error)?;
    let mut key = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        key.push(char::from_digit(u32::from(byte >> 4), 16).expect("a nibble"));
        key.push(char::from_digit(u32::from(byte & 0x0f), 16).expect("a nibble"));
    }
    Ok(key)
}

/// The row and field identifiers of a dataset cell key. A key that is not exactly the encoding of
/// rule D2 is invalid: lowercase digits only, an even number of digits, exactly one canonical
/// two-element array of text of 1 to 64 bytes, and no trailing byte.
pub fn parse_dataset_cell_key(key: &str) -> Result<(String, String)> {
    if !key.len().is_multiple_of(2)
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(Error::InvalidEnvelope.into());
    }
    let bytes: Vec<u8> = key
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16).expect("checked digit");
            let low = (pair[1] as char).to_digit(16).expect("checked digit");
            ((high << 4) | low) as u8
        })
        .collect();
    let decoded = decode_canonical(&bytes).map_err(|_| Error::InvalidEnvelope)?;
    let CborValue::Array(items) = decoded else {
        return Err(Error::InvalidEnvelope.into());
    };
    let [CborValue::Text(row), CborValue::Text(field)] = items.as_slice() else {
        return Err(Error::InvalidEnvelope.into());
    };
    if !identifier_ok(row) || !identifier_ok(field) {
        return Err(Error::InvalidEnvelope.into());
    }
    Ok((row.clone(), field.clone()))
}

/// The columns of a dataset from the value of its `columns` register: an array of records with a
/// `field_id` and a `type` of `text` or `int` (the value schema of ADR-0023 rule D1). Rule D1 also
/// requires unique `field_id` values.
pub(crate) fn columns_of(value: &CanonicalValue) -> Result<Vec<DatasetField>> {
    let CanonicalValue::Array(items) = value else {
        return Err(Error::InvalidEnvelope.into());
    };
    let mut seen = BTreeSet::new();
    let mut columns = Vec::with_capacity(items.len());
    for item in items {
        let CanonicalValue::Map(entries) = item else {
            return Err(Error::InvalidEnvelope.into());
        };
        let mut field_id = None;
        let mut column_type = None;
        for (name, value) in entries {
            match (name, value) {
                (CanonicalValue::Text(name), CanonicalValue::Text(text)) if name == "field_id" => {
                    field_id = Some(text.clone());
                }
                (CanonicalValue::Text(name), CanonicalValue::Text(text)) if name == "type" => {
                    column_type = match text.as_str() {
                        "text" => Some(DatasetFieldType::Text),
                        "int" => Some(DatasetFieldType::Int),
                        _ => return Err(Error::InvalidEnvelope.into()),
                    };
                }
                _ => return Err(Error::InvalidEnvelope.into()),
            }
        }
        let (Some(field_id), Some(field_type)) = (field_id, column_type) else {
            return Err(Error::InvalidEnvelope.into());
        };
        if !identifier_ok(&field_id) || !seen.insert(field_id.clone()) {
            return Err(Error::InvalidEnvelope.into());
        }
        columns.push(DatasetField {
            field_id,
            field_type,
        });
    }
    Ok(columns)
}

/// Whether a value has the type of a column (ADR-0023 rule D3).
fn value_has_type(value: &CanonicalValue, column_type: DatasetFieldType) -> bool {
    matches!(
        (column_type, value),
        (DatasetFieldType::Text, CanonicalValue::Text(_))
            | (DatasetFieldType::Int, CanonicalValue::Int(_))
    )
}

/// The checks of ADR-0023 rules D2, D3, and D4 for one cell write or one cell candidate: the key
/// names a column, the value has the type of that column, and the value is not a Clear.
pub(crate) fn check_cell(columns: &[DatasetField], key: &str, value: &MarkValue) -> Result<()> {
    let (_, field_id) = parse_dataset_cell_key(key)?;
    let column = columns
        .iter()
        .find(|column| column.field_id == field_id)
        .ok_or(Error::InvalidEnvelope)?;
    match value {
        MarkValue::Clear => Err(Error::InvalidEnvelope.into()),
        MarkValue::Set(value) if value_has_type(value, column.field_type) => Ok(()),
        MarkValue::Set(_) => Err(Error::InvalidEnvelope.into()),
    }
}

/// The dataset invariants of a decoded component, for snapshot admission: the columns of rule D1,
/// and every candidate of every cell register under rules D2, D3, and D4.
pub(crate) fn admit_dataset_state(fields: &BTreeMap<String, GenericFieldState>) -> Result<()> {
    let Some(GenericFieldState::Value(register)) = fields.get(DATASET_COLUMNS) else {
        return Err(Error::InvalidEnvelope.into());
    };
    let Some(MarkValue::Set(columns)) = register
        .candidates()
        .first()
        .map(|candidate| candidate.value().clone())
    else {
        return Err(Error::InvalidEnvelope.into());
    };
    let columns = columns_of(&columns)?;
    if let Some(GenericFieldState::Map(entries)) = fields.get(DATASET_CELLS) {
        for (key, register) in entries {
            for candidate in register.candidates() {
                check_cell(&columns, key, candidate.value())?;
            }
        }
    }
    Ok(())
}

fn cell_value_of(value: &CanonicalValue) -> Option<DatasetCellValue> {
    match value {
        CanonicalValue::Text(text) => Some(DatasetCellValue::Text(text.clone())),
        // A cell int is any CBOR int (ADR-0023 rule D3). A value outside the signed 64-bit range
        // has no typed representation and is absent from this read model.
        CanonicalValue::Int(number) => i64::try_from(*number).ok().map(DatasetCellValue::Int),
        _ => None,
    }
}

/// The read model of one dataset component: its columns and its cell registers, with the typed
/// cell values of the host commands (RM4.5 R2c). It is a view over the generic store, not state.
#[derive(Debug, Clone)]
pub struct DatasetView<'a> {
    component: &'a GenericComponent,
    columns: Vec<DatasetField>,
}

impl<'a> DatasetView<'a> {
    pub(crate) fn new(component: &'a GenericComponent) -> Option<Self> {
        let CanonicalValue::Array(_) = component.visible_value(DATASET_COLUMNS)? else {
            return None;
        };
        let columns = columns_of(component.visible_value(DATASET_COLUMNS)?).ok()?;
        Some(Self { component, columns })
    }

    pub fn component_id(&self) -> ComponentId {
        self.component.component_id()
    }

    /// The operation 129 that created the dataset.
    pub fn created_by(&self) -> OperationId {
        self.component.created_by()
    }

    pub fn definition(&self) -> &ComponentDefinitionKey {
        self.component.definition()
    }

    /// The columns, in the order of the `columns` register (ADR-0023 rule D1).
    pub fn fields(&self) -> &[DatasetField] {
        &self.columns
    }

    pub fn column_type(&self, field_id: &str) -> Option<DatasetFieldType> {
        self.columns
            .iter()
            .find(|column| column.field_id == field_id)
            .map(|column| column.field_type)
    }

    /// The register of one cell, when the cell was ever written.
    pub fn cell_register(&self, row_id: &str, field_id: &str) -> Option<&'a ProfileRegister> {
        let key = dataset_cell_key(row_id, field_id).ok()?;
        match self.component.fields().get(DATASET_CELLS)? {
            GenericFieldState::Map(entries) => entries.get(&key),
            GenericFieldState::Value(_) => None,
        }
    }

    /// The number of candidates of one cell register (ADR-0022 rule R1); zero for a cell that was
    /// never written.
    pub fn candidate_count(&self, row_id: &str, field_id: &str) -> usize {
        self.cell_register(row_id, field_id)
            .map_or(0, ProfileRegister::candidate_count)
    }

    /// The visible value of one cell (ADR-0022 rule R3).
    pub fn visible_cell(&self, row_id: &str, field_id: &str) -> Option<DatasetCellValue> {
        self.cell_register(row_id, field_id)?
            .visible_value()
            .and_then(cell_value_of)
    }

    /// Every row that has at least one visible cell (ADR-0023 rule D5), in row-identifier order,
    /// with its visible cells in field-identifier order.
    pub fn visible_rows(&self) -> BTreeMap<String, BTreeMap<String, DatasetCellValue>> {
        let mut rows: BTreeMap<String, BTreeMap<String, DatasetCellValue>> = BTreeMap::new();
        if let Some(GenericFieldState::Map(entries)) = self.component.fields().get(DATASET_CELLS) {
            for (key, register) in entries {
                let Ok((row, field)) = parse_dataset_cell_key(key) else {
                    continue;
                };
                if let Some(value) = register.visible_value().and_then(cell_value_of) {
                    rows.entry(row).or_default().insert(field, value);
                }
            }
        }
        rows
    }
}

impl ComponentKernelMetadata {
    /// The read model of a dataset component: any component of the `core.dataset.v3` profile.
    pub fn dataset(&self, component_id: ComponentId) -> Option<DatasetView<'_>> {
        let component = self.generic.get(&component_id)?;
        let entry = self.registry.entries.get(&component.definition_hash)?;
        if entry.definition.profile() != ComponentProfile::DatasetV3 {
            return None;
        }
        DatasetView::new(component)
    }
}

/// The kind of an official derived view (ADR-0023 decision 1): a table of the source dataset, or
/// a chart over two of its columns. The two field names of a chart are checked at projection
/// (rule V2), so a view that names missing or mistyped columns still has this kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DerivedViewKind {
    Table,
    Chart {
        label_field: String,
        value_field: String,
    },
}

/// The read model of an official `core.table-view@1` or `core.chart-view@1` component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedView {
    pub component_id: ComponentId,
    /// The source dataset (ADR-0023 rule V1).
    pub dataset_id: ComponentId,
    /// The operation 129 that created the view.
    pub created_by: OperationId,
    pub kind: DerivedViewKind,
}

fn derived_view_of(component: &GenericComponent) -> Option<DerivedView> {
    let key = component.definition();
    if key.schema_version != 1 {
        return None;
    }
    let source = component.references.get("source")?;
    let text_of = |field: &str| match component.visible_value(field) {
        Some(CanonicalValue::Text(text)) => Some(text.clone()),
        _ => None,
    };
    // The `core.` identifiers are admitted only with the official hashes (rule R-f step 4).
    let kind = match key.type_id.as_str() {
        "core.table-view" => DerivedViewKind::Table,
        "core.chart-view" => DerivedViewKind::Chart {
            label_field: text_of("label_field")?,
            value_field: text_of("value_field")?,
        },
        _ => return None,
    };
    Some(DerivedView {
        component_id: component.component_id(),
        dataset_id: source.target_component,
        created_by: component.created_by(),
        kind,
    })
}

impl ComponentKernelMetadata {
    /// The read model of an official table or chart view.
    pub fn derived_view(&self, component_id: ComponentId) -> Option<DerivedView> {
        derived_view_of(self.generic.get(&component_id)?)
    }

    /// Every official table and chart view whose source is `dataset_id`, in identity order.
    pub fn derived_views_over(&self, dataset_id: ComponentId) -> Vec<DerivedView> {
        self.generic
            .values()
            .filter_map(|component| derived_view_of(component))
            .filter(|view| view.dataset_id == dataset_id)
            .collect()
    }
}
