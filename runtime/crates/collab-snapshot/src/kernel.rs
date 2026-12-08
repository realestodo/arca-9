//! Persisted component definitions, envelopes, and placement reducer of the
//! Block Kernel, the only document model (ADR-0021).
use collab_text::CausalContext;
use collab_types::identifier_cbor::{operation_id_from_cbor, operation_id_to_cbor, CborId};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

mod dataset;
mod generic;
mod layered;
mod placement;
mod slot_children;
pub use dataset::{
    dataset_cell_key, parse_dataset_cell_key, DatasetView, DerivedView, DerivedViewKind,
    DATASET_CELLS, DATASET_COLUMNS,
};
#[cfg(test)]
pub(crate) use generic::snapshot_happens_before;
use generic::{owned_text_bindings_of, StateCausality};
pub use generic::{GenericComponent, GenericCreated, GenericFieldState};
use layered::Layered;
pub use placement::{InsertReport, PlacementDelta};
use placement::{PlacedComponent, PlacementEnv};

use collab_codec::{
    canonical_map, decode_uvarint, decode_uvarint_u32, encode, encode_uvarint, encoded_size,
    CborValue, CodecError,
};
use collab_history::{
    canonical_value_from_cbor, canonical_value_to_cbor, placement_target_from_cbor,
    placement_target_to_cbor,
};
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    ActorId, BlockRef, CanonicalValue, ChangeId, ComponentId, ComponentKernelError as Error,
    ComponentLifecycleState, InlineMask, MarkMask, OperationId, PlacementAction,
    PlacementConflictReason, PlacementDiagnostic, PlacementTarget, ReferenceResolutionState,
    Result, ScopeId, ScopePolicyState, ScopePolicyV1, TextId,
};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};

/// Components in state `Attached` or `Detached` per scope: the live-component budget (ADR-0022
/// decision 8.5, rule B-4).
pub const MAX_LIVE_COMPONENTS: usize = 65_536;
/// Components in state `Tombstoned` per scope: the tombstoned-component budget (ADR-0022 decision
/// 8.5, rule B-4).
pub const MAX_TOMBSTONED_COMPONENTS: usize = 65_536;
/// The definition budget of the effective registry (ADR-0022 decision 8.5), enforced at
/// snapshot admission (rule B-4).
pub const MAX_DEFINITIONS: usize = 1024;
/// The total-values limit of the canonical-state decode profile (SPEC-002): the value budget of a
/// snapshot admission (ADR-0022 decision 8.5).
pub const CANONICAL_STATE_MAX_VALUES: usize = 1_048_576;
/// The encoded-bytes budget of a snapshot blob: 64 MiB (ADR-0022 decision 8.5).
pub const SNAPSHOT_MAX_BYTES: usize = collab_types::MAX_SNAPSHOT_BYTES_V1;
/// The local authoring reserve for live components: ceil(0.99 x MAX_LIVE_COMPONENTS) (rule B-2).
pub const LOCAL_LIVE_RESERVE: usize = (MAX_LIVE_COMPONENTS * 99).div_ceil(100);
/// The local authoring reserve for tombstoned components: ceil(0.99 x MAX_TOMBSTONED_COMPONENTS).
pub const LOCAL_TOMBSTONED_RESERVE: usize = (MAX_TOMBSTONED_COMPONENTS * 99).div_ceil(100);
/// The local authoring reserve for definitions: ceil(0.99 x MAX_DEFINITIONS) = 1014 (rule B-2).
pub const LOCAL_DEFINITION_RESERVE: usize = (MAX_DEFINITIONS * 99).div_ceil(100);
/// The local reserve for the values of the canonical state: ceil(0.99 x 1,048,576) (rule B-2).
pub const LOCAL_VALUE_RESERVE: usize = (CANONICAL_STATE_MAX_VALUES * 99).div_ceil(100);
/// The local reserve for the encoded bytes of the snapshot: the 64 MiB budget less 1 MiB, that is
/// 63/64 of it (rule B-2).
pub const LOCAL_BYTE_RESERVE: usize = SNAPSHOT_MAX_BYTES - SNAPSHOT_MAX_BYTES / 64;

/// The five budgets of ADR-0022 decision 8.5, as limits that the admission of a snapshot, the local
/// reserve, and the relay refusal compare against. In a release build they are the constants above
/// and nothing can change them; a test build can lower them with `budget_override` so that a budget
/// is reachable by a small state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    pub live_components: usize,
    pub tombstoned_components: usize,
    pub definitions: usize,
    pub values: usize,
    pub bytes: usize,
}

impl Budgets {
    /// The budgets of the contract.
    pub const HARD: Budgets = Budgets {
        live_components: MAX_LIVE_COMPONENTS,
        tombstoned_components: MAX_TOMBSTONED_COMPONENTS,
        definitions: MAX_DEFINITIONS,
        values: CANONICAL_STATE_MAX_VALUES,
        bytes: SNAPSHOT_MAX_BYTES,
    };

    /// The local authoring reserve of these budgets (rule B-2): a count or the values at 99% of the
    /// budget, rounded up, and the bytes within 1/64 of the budget, which is 1 MiB of 64 MiB.
    pub const fn local_reserve(self) -> Budgets {
        Budgets {
            live_components: (self.live_components * 99).div_ceil(100),
            tombstoned_components: (self.tombstoned_components * 99).div_ceil(100),
            definitions: (self.definitions * 99).div_ceil(100),
            values: (self.values * 99).div_ceil(100),
            bytes: self.bytes - self.bytes / 64,
        }
    }

    /// The budgets in force on this thread: the contract's, unless a test build lowered them.
    pub fn current() -> Budgets {
        #[cfg(any(test, feature = "test-budgets"))]
        if let Some(lowered) = BUDGET_OVERRIDE.with(std::cell::Cell::get) {
            return lowered;
        }
        Budgets::HARD
    }
}

/// The live (`Attached` or `Detached`) and the tombstoned components among `states`.
fn lifecycle_counts_of<'a>(
    states: impl IntoIterator<Item = &'a ComponentLifecycleState>,
) -> (usize, usize) {
    states
        .into_iter()
        .fold((0, 0), |(live, tombstoned), state| match state {
            ComponentLifecycleState::Tombstoned => (live, tombstoned + 1),
            ComponentLifecycleState::Attached { .. } | ComponentLifecycleState::Detached => {
                (live + 1, tombstoned)
            }
        })
}

/// Refuses a state whose live or tombstoned component count passes its budget (ADR-0022 decision
/// 8.5, rule B-4): the live budget is judged first. This is the one place that admission names the
/// two resources.
pub(crate) fn check_lifecycle_budget(live: usize, tombstoned: usize) -> Result<()> {
    let budgets = Budgets::current();
    limit("live components per scope", live, budgets.live_components)?;
    limit(
        "tombstoned components per scope",
        tombstoned,
        budgets.tombstoned_components,
    )
}

#[cfg(any(test, feature = "test-budgets"))]
thread_local! {
    static BUDGET_OVERRIDE: std::cell::Cell<Option<Budgets>> = const { std::cell::Cell::new(None) };
}

/// Lowers the budgets of this thread until the guard drops (test builds only). A runtime captures
/// the budgets in force when it is built, so a state that is built and then moved to another thread
/// keeps the lowered budgets.
#[cfg(any(test, feature = "test-budgets"))]
pub fn budget_override(budgets: Budgets) -> BudgetOverride {
    BudgetOverride {
        previous: BUDGET_OVERRIDE.with(|slot| slot.replace(Some(budgets))),
    }
}

/// Restores the budgets of the thread when dropped.
#[cfg(any(test, feature = "test-budgets"))]
#[derive(Debug)]
pub struct BudgetOverride {
    previous: Option<Budgets>,
}

#[cfg(any(test, feature = "test-budgets"))]
impl Drop for BudgetOverride {
    fn drop(&mut self) {
        BUDGET_OVERRIDE.with(|slot| slot.set(self.previous));
    }
}

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// Definition hashes are content addresses (ADR-0022 rule R-b).
const COMPONENT_DEFINITION_DOMAIN: &[u8] = b"collab-runtime/component-definition/v1";
/// The official definition set O (ADR-0022 rule R-a), pinned by SHA-256 in
/// schemas/contract-versions.json and checked by build.rs.
const OFFICIAL_REGISTRY: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/component-registry-official.json"
));

pub use collab_types::DefinitionKey as ComponentDefinitionKey;

/// The wire grammar of a state-profile identifier (ADR-0022 decision 6, planner ruling of
/// RM4.4 run 7): an identifier of the type-id grammar. The closed set of executed profiles is
/// not part of the grammar; admission enforces it (rule R-f step 2, `UnsupportedStateProfile`).
pub fn is_state_profile_identifier(value: &str) -> bool {
    identifier(value)
}

/// The state profile identifiers that a build executes, advertised in the Hello frames (ADR-0022
/// decision 5, rules H1 to H5): the three profiles of the generic component contract. The official
/// registry uses all three, and the room requires every profile its registry uses (rule H3).
pub const STATE_PROFILE_IDS: [&str; 3] =
    ["core.dataset.v3", "core.derived-view.v1", "core.generic.v1"];

/// The three state profiles of ADR-0022 decision 5. Every definition of the registry, official or
/// appended, belongs to one of them (rule R-f step 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentProfile {
    /// `core.generic.v1` (ADR-0022 decision 5): fields, slots, and owned texts.
    Generic,
    /// `core.dataset.v3` (ADR-0023 decision 1): the generic profile with the dataset invariants.
    DatasetV3,
    /// `core.derived-view.v1` (ADR-0023 decision 1): a reference-driven projection.
    DerivedView,
}

impl ComponentProfile {
    pub fn state_profile_id(self) -> &'static str {
        match self {
            Self::Generic => "core.generic.v1",
            Self::DatasetV3 => "core.dataset.v3",
            Self::DerivedView => "core.derived-view.v1",
        }
    }
}

/// The prefix of the only slot family (ADR-0023 decision 2): the members of a family are the slots
/// `cell:<32 lowercase hexadecimal digits>`, and a manifest that names another prefix is invalid.
pub const SLOT_FAMILY_PREFIX: &str = "cell";

/// The rule of a slot family (ADR-0023 decision 2): the members of the family are the slots
/// `<prefix>:<32 lowercase hexadecimal digits>`, and the digits are the ComponentId of a key
/// component that must be attached in the `key_slot` of the owner's parent and have the
/// `key_definition` (rule F2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotFamilyRule {
    pub prefix: String,
    pub key_slot: String,
    pub key_definition: ComponentDefinitionKey,
}

/// One entry of the `slots` object of a definition. An entry that carries a family rule declares
/// the family named by its prefix and no static slot (rule F1: a family has min 0 and max null).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentSlotSpec {
    pub allowed_definitions: Vec<ComponentDefinitionKey>,
    pub allowed_capabilities: BTreeSet<String>,
    pub min: u64,
    pub max: Option<u64>,
    pub family: Option<SlotFamilyRule>,
}

/// The text policy of an owned RText (ADR-0022 decision 4, amended by ADR-0027). `Plain` rejects
/// all marks and inline atoms; `Rich` permits formatting marks matching `marks` and inline atoms
/// matching `inlines`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPolicy {
    Plain,
    Rich {
        marks: MarkMask,
        inlines: InlineMask,
    },
}

impl TextPolicy {
    /// Unrestricted rich text allowing all 14 active formatting marks and all 4 inline kinds.
    pub const fn rich_all() -> Self {
        Self::Rich {
            marks: MarkMask::ALL,
            inlines: InlineMask::ALL,
        }
    }

    /// Whether `key` is permitted by this text policy.
    pub fn allows_mark(self, key: &str) -> bool {
        match self {
            Self::Plain => false,
            Self::Rich { marks, .. } => marks.contains_mark_key(key),
        }
    }

    /// Whether `kind` is permitted by this text policy.
    pub fn allows_inline(self, kind: InlineKind) -> bool {
        match self {
            Self::Plain => false,
            Self::Rich { inlines, .. } => inlines.contains_inline_kind(kind),
        }
    }
}

/// The closed field kinds of ADR-0022 decision 4. Value schemas stay as validated JSON so that the
/// admission of a value (rule R4) and the shape checks of rule R-f step 8 compare the exact form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentFieldKind {
    ProfileState {
        immutable: bool,
        unique_among_siblings: bool,
        value_schema: Json,
    },
    ProfileMap {
        key_schema: Json,
        value_schema: Json,
    },
    OwnedResource {
        text_policy: TextPolicy,
    },
    Reference {
        targets: Vec<ComponentDefinitionKey>,
        integrity: ReferenceIntegrity,
        scope_policy: ReferenceScope,
        immutable: bool,
    },
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceIntegrity {
    StrongLocal,
    SoftLoadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceScope {
    SameScope,
    SameDocument,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentFieldSpec {
    pub required: bool,
    pub kind: ComponentFieldKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentDefinition {
    key: ComponentDefinitionKey,
    profile: ComponentProfile,
    slots: BTreeMap<String, ComponentSlotSpec>,
    /// The fields of the definition (ADR-0022 decision 4).
    fields: BTreeMap<String, ComponentFieldSpec>,
    /// The declared capability identifiers of the definition (ADR-0028).
    capabilities: BTreeSet<String>,
    /// Whether the component may be placed directly in the scope root (ADR-0022 decision 8.2,
    /// row 1; the manifest key defaults to true).
    root_placeable: bool,
    manifest: Json,
    hash: [u8; 32],
}

fn official_json() -> &'static Json {
    static VALUE: OnceLock<Json> = OnceLock::new();
    VALUE.get_or_init(|| {
        let value: Json =
            serde_json::from_slice(OFFICIAL_REGISTRY).expect("build-validated official registry");
        assert_eq!(value["registry_format"], 1, "official registry format");
        value
    })
}

/// SHA-256 of the official registry file (ADR-0022 rule R-a and handshake H1).
pub fn official_registry_sha256() -> [u8; 32] {
    // The file is a compile-time constant, and every encode and decode of a canonical state
    // names its digest (amendment RR1), so the digest is computed once per process.
    static DIGEST: OnceLock<[u8; 32]> = OnceLock::new();
    *DIGEST.get_or_init(|| Sha256::digest(OFFICIAL_REGISTRY).into())
}

fn official_definitions() -> Result<&'static Vec<Json>> {
    official_json()["definitions"]
        .as_array()
        .ok_or_else(|| Error::InvalidDefinition.into())
}

/// Closed set of official `core.*` capability identifiers declared in O
/// (ADR-0028 + Wave A Decision D5). Any capability identifier starting with
/// `"core."` outside this closed set is reserved and refused during Tier 1
/// manifest admission (`parse_capabilities` and `parse_slots_from_json`).
pub const OFFICIAL_CORE_CAPABILITIES: [&str; 10] = [
    "core.chart-projection",
    "core.comments",
    "core.container",
    "core.dataset-view",
    "core.flow-block",
    "core.shared-views",
    "core.structured-data",
    "core.table-projection",
    "core.text-input",
    "core.text-marks",
];

/// Returns the closed official `core.*` capability set derived directly from
/// the build-validated official registry, asserted equal to
/// [`OFFICIAL_CORE_CAPABILITIES`] so the constant and JSON can never drift.
fn official_core_capabilities() -> &'static BTreeSet<&'static str> {
    static CAPS: OnceLock<BTreeSet<&'static str>> = OnceLock::new();
    CAPS.get_or_init(|| {
        let derived: BTreeSet<&'static str> = official_definitions()
            .expect("build-validated official registry")
            .iter()
            .flat_map(|manifest| {
                manifest["capabilities"]
                    .as_array()
                    .expect("official definition capabilities array")
                    .iter()
                    .filter_map(Json::as_str)
                    .filter(|cap| cap.starts_with("core."))
            })
            .collect();
        let expected: BTreeSet<&'static str> = OFFICIAL_CORE_CAPABILITIES.iter().copied().collect();
        assert_eq!(
            derived, expected,
            "OFFICIAL_CORE_CAPABILITIES drifted from schemas/component-registry-official.json"
        );
        derived
    })
}

/// Validates a capability identifier for Tier 1 manifest admission:
/// must satisfy the `type_id` identifier grammar, and any `core.*` identifier
/// must belong to the closed official `core.*` capability set declared in O.
fn valid_capability_identifier(name: &str) -> bool {
    identifier(name) && (!name.starts_with("core.") || official_core_capabilities().contains(name))
}

const MAX_VALUE_SCHEMA_DEPTH: usize = 32;
const MAX_VALUE_SCHEMA_BOUND: u64 = 65_536;

/// The closed text formats of ADR-0023 decision 4, the values of the optional `format` key of a
/// text value schema.
pub(crate) const TEXT_FORMATS: [&str; 6] = [
    "decimal",
    "positive_decimal",
    "signed_decimal",
    "decimal_percent",
    "ascii",
    "ascii_token",
];

/// A canonical decimal: an integer part that is `0` or has no leading zero, and an optional
/// fraction of digits that does not end in `0`. No sign and no exponent.
fn is_canonical_decimal(text: &str) -> bool {
    let (integer, fraction) = match text.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (text, None),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    digits(integer)
        && (integer == "0" || !integer.starts_with('0'))
        && fraction.is_none_or(|fraction| digits(fraction) && !fraction.ends_with('0'))
}

/// Whether `text` has the text format `format` (ADR-0023 decision 4). An unknown format matches
/// nothing; the definition grammar refuses it before any value is checked.
pub(crate) fn text_matches_format(format: &str, text: &str) -> bool {
    let printable = |low: u8| {
        (1..=64).contains(&text.len()) && text.bytes().all(|byte| (low..=0x7E).contains(&byte))
    };
    match format {
        "decimal" => is_canonical_decimal(text),
        "positive_decimal" => is_canonical_decimal(text) && text != "0",
        "signed_decimal" => {
            let body = text.strip_prefix('-').unwrap_or(text);
            is_canonical_decimal(body) && body != "0"
        }
        "decimal_percent" => text.strip_suffix('%').is_some_and(is_canonical_decimal),
        "ascii" => printable(0x20),
        "ascii_token" => printable(0x21),
        _ => false,
    }
}

/// Checks a value schema against the closed grammar of ADR-0022 decision 4. The
/// JSON-schema vocabulary (for example `integer`, `minimum`, `maximum`) is refused.
fn validate_value_schema(schema: &Json, depth: usize) -> Result<()> {
    if depth > MAX_VALUE_SCHEMA_DEPTH {
        return Err(Error::InvalidDefinition.into());
    }
    let object = schema.as_object().ok_or(Error::InvalidDefinition)?;
    let kind = object
        .get("type")
        .and_then(Json::as_str)
        .ok_or(Error::InvalidDefinition)?;
    let (required, optional): (&[&str], &[&str]) = match kind {
        "null" | "bool" | "any" => (&[], &[]),
        "int" => (&[], &["min", "max"]),
        "text" => (&[], &["max_bytes", "enum", "format"]),
        "bytes" => (&[], &["exact_size", "max_bytes"]),
        "array" => (&["items"], &["max_items"]),
        "record" => (&["fields"], &["open"]),
        "one_of" => (&["options"], &[]),
        _ => return Err(Error::InvalidDefinition.into()),
    };
    if object.keys().any(|key| {
        key != "type" && !required.contains(&key.as_str()) && !optional.contains(&key.as_str())
    }) || required.iter().any(|key| !object.contains_key(*key))
    {
        return Err(Error::InvalidDefinition.into());
    }
    let bound = |name: &str| -> Result<()> {
        match object.get(name) {
            None => Ok(()),
            Some(value) if value.as_u64().is_some_and(|v| v <= MAX_VALUE_SCHEMA_BOUND) => Ok(()),
            Some(_) => Err(Error::InvalidDefinition.into()),
        }
    };
    match kind {
        "int" => {
            let min = match object.get("min") {
                None => None,
                Some(value) => Some(value.as_i64().ok_or(Error::InvalidDefinition)?),
            };
            let max = match object.get("max") {
                None => None,
                Some(value) => Some(value.as_i64().ok_or(Error::InvalidDefinition)?),
            };
            if let (Some(min), Some(max)) = (min, max) {
                if min > max {
                    return Err(Error::InvalidDefinition.into());
                }
            }
        }
        "text" => {
            bound("max_bytes")?;
            if let Some(values) = object.get("enum") {
                let values = values.as_array().ok_or(Error::InvalidDefinition)?;
                if values.is_empty() || values.iter().any(|value| !value.is_string()) {
                    return Err(Error::InvalidDefinition.into());
                }
            }
            if let Some(format) = object.get("format") {
                if !format
                    .as_str()
                    .is_some_and(|format| TEXT_FORMATS.contains(&format))
                {
                    return Err(Error::InvalidDefinition.into());
                }
            }
        }
        "bytes" => {
            // exact_size is a uint with no cap (decision 4); max_bytes is capped at 65,536.
            if object
                .get("exact_size")
                .is_some_and(|value| value.as_u64().is_none())
            {
                return Err(Error::InvalidDefinition.into());
            }
            bound("max_bytes")?;
        }
        "array" => {
            validate_value_schema(&object["items"], depth + 1)?;
            bound("max_items")?;
        }
        "record" => {
            let fields = object["fields"]
                .as_object()
                .ok_or(Error::InvalidDefinition)?;
            for field in fields.values() {
                let field = field.as_object().ok_or(Error::InvalidDefinition)?;
                if field.len() != 2 || !field.get("optional").is_some_and(Json::is_boolean) {
                    return Err(Error::InvalidDefinition.into());
                }
                validate_value_schema(
                    field.get("schema").ok_or(Error::InvalidDefinition)?,
                    depth + 1,
                )?;
            }
            // Records are closed unless `open` is true; `open: false` is not in the grammar.
            if let Some(open) = object.get("open") {
                if open != &Json::Bool(true) {
                    return Err(Error::InvalidDefinition.into());
                }
            }
        }
        "one_of" => {
            let options = object["options"]
                .as_array()
                .ok_or(Error::InvalidDefinition)?;
            // one_of takes two or more options (decision 4, `[2* value-schema]`), with no cap.
            if options.len() < 2 {
                return Err(Error::InvalidDefinition.into());
            }
            for option in options {
                validate_value_schema(option, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The content address of a definition (ADR-0022 rule R-b).
fn definition_hash(manifest: &Json) -> Result<[u8; 32]> {
    let bytes = encode(&json_to_cbor(manifest)?).map_err(super::codec_error)?;
    let mut hash = Sha256::new();
    hash.update(COMPONENT_DEFINITION_DOMAIN);
    hash.update([0]);
    hash.update(bytes);
    Ok(hash.finalize().into())
}

/// Compute-only (RM4.4 run 6): the canonical CBOR of a manifest, without admission. The
/// regeneration command uses it to build negative vectors; no admission path calls it.
pub fn unvalidated_manifest_cbor(value: &CanonicalValue) -> Result<CborValue> {
    canonical_value_to_cbor(value)
}

/// Compute-only (RM4.4 run 6): the content address that rule R-b gives a manifest, computed
/// without admission, so that a negative vector can carry the recomputed hash of a definition
/// that admission refuses. No admission path calls it.
pub fn unvalidated_definition_hash(value: &CanonicalValue) -> Result<[u8; 32]> {
    let bytes = encode(&canonical_value_to_cbor(value)?).map_err(super::codec_error)?;
    let mut hash = Sha256::new();
    hash.update(COMPONENT_DEFINITION_DOMAIN);
    hash.update([0]);
    hash.update(bytes);
    Ok(hash.finalize().into())
}

fn limit(resource: &'static str, actual: usize, maximum: usize) -> Result<()> {
    if actual > maximum {
        return Err(Error::LimitExceeded {
            resource,
            actual,
            maximum,
        }
        .into());
    }
    Ok(())
}

pub(crate) fn identifier(value: &str) -> bool {
    value.len() <= 128
        && value.split('.').count() >= 2
        && value.split('.').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

pub(crate) fn slot_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The digits of a family member name `<prefix>:<32 lowercase hexadecimal digits>`, as the
/// ComponentId bytes of its key component (ADR-0023 decision 2). `None` when `name` is not a
/// member of the family named by `prefix`.
pub(crate) fn family_member_key(prefix: &str, name: &str) -> Option<ComponentId> {
    let digits = name.strip_prefix(prefix)?.strip_prefix(':')?;
    if digits.len() != 32
        || !digits
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    ComponentId::from_hex(digits).ok()
}

fn key_from_json(value: &Json) -> Result<ComponentDefinitionKey> {
    let type_id = value["type_id"]
        .as_str()
        .filter(|v| identifier(v))
        .ok_or(Error::InvalidDefinition)?;
    let version = value["schema_version"]
        .as_u64()
        .filter(|v| (1..=u32::MAX as u64).contains(v))
        .ok_or(Error::InvalidDefinition)?;
    Ok(ComponentDefinitionKey {
        type_id: type_id.to_owned(),
        schema_version: version as u32,
    })
}

fn parse_slots_from_json(value: &Json) -> Result<BTreeMap<String, ComponentSlotSpec>> {
    let slots_obj = value.as_object().ok_or(Error::InvalidDefinition)?;
    limit("component slots", slots_obj.len(), 32)?;
    let mut slots = BTreeMap::new();
    for (slot_name, slot_val) in slots_obj {
        if !slot_identifier(slot_name) {
            return Err(Error::InvalidDefinition.into());
        }
        let slot_map = slot_val.as_object().ok_or(Error::InvalidDefinition)?;
        let has_family = slot_map.contains_key("slot_family");
        let has_capabilities = slot_map.contains_key("allowed_capabilities");
        if slot_map.len() != 3 + usize::from(has_family) + usize::from(has_capabilities) {
            return Err(Error::InvalidDefinition.into());
        }
        let min = slot_map
            .get("min")
            .and_then(Json::as_u64)
            .filter(|v| *v <= MAX_LIVE_COMPONENTS as u64)
            .ok_or(Error::InvalidDefinition)?;
        let max = match slot_map.get("max") {
            Some(Json::Null) => None,
            Some(raw_max) => {
                let m = raw_max
                    .as_u64()
                    .filter(|v| *v <= MAX_LIVE_COMPONENTS as u64)
                    .ok_or(Error::InvalidDefinition)?;
                if min > m {
                    return Err(Error::InvalidDefinition.into());
                }
                Some(m)
            }
            None => return Err(Error::InvalidDefinition.into()),
        };
        let allowed_raw = slot_map
            .get("allowed_definitions")
            .and_then(Json::as_array)
            .ok_or(Error::InvalidDefinition)?;
        limit("slot allowed definitions", allowed_raw.len(), 64)?;
        let mut seen = BTreeSet::new();
        let mut allowed_definitions = Vec::with_capacity(allowed_raw.len());
        for target in allowed_raw {
            if target.as_object().map(|v| v.len()) != Some(2) {
                return Err(Error::InvalidDefinition.into());
            }
            let key = key_from_json(target)?;
            if !seen.insert(key.clone()) {
                return Err(Error::InvalidDefinition.into());
            }
            allowed_definitions.push(key);
        }
        let mut allowed_capabilities = BTreeSet::new();
        if let Some(caps_val) = slot_map.get("allowed_capabilities") {
            let caps_raw = caps_val.as_array().ok_or(Error::InvalidDefinition)?;
            if caps_raw.is_empty() {
                return Err(Error::InvalidDefinition.into());
            }
            limit("slot allowed capabilities", caps_raw.len(), 64)?;
            for cap in caps_raw {
                let name = cap
                    .as_str()
                    .filter(|value| valid_capability_identifier(value))
                    .ok_or(Error::InvalidDefinition)?;
                if !allowed_capabilities.insert(name.to_owned()) {
                    return Err(Error::InvalidDefinition.into());
                }
            }
        }
        if allowed_definitions.is_empty() && allowed_capabilities.is_empty() {
            return Err(Error::InvalidDefinition.into());
        }
        // ADR-0023 decision 2: the closed family rule. The entry is named by its prefix, and rule
        // F1 gives a family min 0 and max null.
        let family = match slot_map.get("slot_family") {
            None => None,
            Some(rule) => {
                if min != 0 || max.is_some() {
                    return Err(Error::InvalidDefinition.into());
                }
                let rule = rule.as_object().ok_or(Error::InvalidDefinition)?;
                if rule.len() != 3 {
                    return Err(Error::InvalidDefinition.into());
                }
                let text = |name: &str| {
                    rule.get(name)
                        .and_then(Json::as_str)
                        .filter(|value| slot_identifier(value))
                        .map(str::to_owned)
                        .ok_or(Error::InvalidDefinition)
                };
                let prefix = text("prefix")?;
                let key_slot = text("key_slot")?;
                let key_definition = rule.get("key_definition").ok_or(Error::InvalidDefinition)?;
                // ADR-0023 decision 2 fixes the prefix to "cell", and the entry is named by it.
                if prefix != SLOT_FAMILY_PREFIX
                    || prefix != *slot_name
                    || key_definition.as_object().map(|v| v.len()) != Some(2)
                {
                    return Err(Error::InvalidDefinition.into());
                }
                Some(SlotFamilyRule {
                    prefix,
                    key_slot,
                    key_definition: key_from_json(key_definition)?,
                })
            }
        };
        slots.insert(
            slot_name.clone(),
            ComponentSlotSpec {
                allowed_definitions,
                allowed_capabilities,
                min,
                max,
                family,
            },
        );
    }
    Ok(slots)
}

/// The generic command names of ADR-0022 decision 5. A definition of one of the three profiles may
/// name only these, as its `runtime_command`.
const GENERIC_COMMANDS: [&str; 16] = [
    "CreateComponent",
    "SetField",
    "AppendRegistryDefinitions",
    "InsertText",
    "DeleteText",
    "SetMark",
    "ClearMark",
    "InsertInline",
    "CreateComment",
    "AppendComment",
    "SetCommentStatus",
    "AttachComponent",
    "MoveComponent",
    "DetachComponent",
    "TombstoneComponent",
    "RestoreComponent",
];

/// Whether the runtime implements the generic command `name` (ADR-0022 decision 5): every
/// command of the generic table has an operation. The suggestion commands of the deferred
/// ADR-0024 decision 6 are not in the table.
pub(crate) fn generic_command_is_implemented(name: &str) -> bool {
    GENERIC_COMMANDS.contains(&name)
}

/// Parses an object whose keys must be exactly `expected`.
fn exact_object<'a>(
    value: &'a Json,
    expected: &[&str],
) -> Result<&'a serde_json::Map<String, Json>> {
    let object = value.as_object().ok_or(Error::InvalidDefinition)?;
    if object.len() != expected.len() || expected.iter().any(|key| !object.contains_key(*key)) {
        return Err(Error::InvalidDefinition.into());
    }
    Ok(object)
}

/// A `key-schema` of ADR-0022 decision 4: `{ type: "text", max_bytes: uint .le 512 }`.
fn validate_key_schema(schema: &Json) -> Result<()> {
    let object = exact_object(schema, &["type", "max_bytes"])?;
    match (object["type"].as_str(), object["max_bytes"].as_u64()) {
        (Some("text"), Some(bytes)) if bytes <= 512 => Ok(()),
        _ => Err(Error::InvalidDefinition.into()),
    }
}

fn parse_targets(value: &Json) -> Result<Vec<ComponentDefinitionKey>> {
    let targets = value.as_array().ok_or(Error::InvalidDefinition)?;
    if targets.is_empty() {
        return Err(Error::InvalidDefinition.into());
    }
    limit("reference target definitions", targets.len(), 64)?;
    let mut keys = BTreeSet::new();
    let mut parsed = Vec::with_capacity(targets.len());
    for target in targets {
        exact_object(target, &["type_id", "schema_version"])?;
        let key = key_from_json(target)?;
        if !keys.insert(key.clone()) {
            return Err(Error::InvalidDefinition.into());
        }
        parsed.push(key);
    }
    Ok(parsed)
}

/// One field of a definition of the three profiles. The closed grammar of ADR-0022 decisions 4
/// and 6 (rules R-f step 1), amended by ADR-0027 (`unique_among_siblings`, `allowed_marks`,
/// `allowed_inlines`): the exact key set of each kind, and the closed value of each choice.
fn parse_field(value: &Json) -> Result<ComponentFieldSpec> {
    let object = value.as_object().ok_or(Error::InvalidDefinition)?;
    let kind = object
        .get("kind")
        .and_then(Json::as_str)
        .ok_or(Error::InvalidDefinition)?;
    let (required_keys, optional_keys): (&[&str], &[&str]) = match kind {
        "profile_state" => (
            &[
                "kind",
                "state_class",
                "required",
                "immutable",
                "value_schema",
            ],
            &["unique_among_siblings"],
        ),
        "profile_map" => (
            &[
                "kind",
                "state_class",
                "required",
                "key_schema",
                "value_schema",
            ],
            &[],
        ),
        "owned_resource" => (
            &[
                "kind",
                "state_class",
                "required",
                "primitive",
                "text_policy",
            ],
            &["allowed_marks", "allowed_inlines"],
        ),
        "reference" => (
            &[
                "kind",
                "state_class",
                "required",
                "target_definitions",
                "integrity",
                "scope_policy",
                "immutable",
            ],
            &[],
        ),
        "local" => (&["kind", "state_class", "required"], &[]),
        _ => return Err(Error::InvalidDefinition.into()),
    };
    if required_keys.iter().any(|k| !object.contains_key(*k))
        || object
            .keys()
            .any(|k| !required_keys.contains(&k.as_str()) && !optional_keys.contains(&k.as_str()))
    {
        return Err(Error::InvalidDefinition.into());
    }
    let required = object["required"]
        .as_bool()
        .ok_or(Error::InvalidDefinition)?;
    let state_class = object["state_class"]
        .as_str()
        .ok_or(Error::InvalidDefinition)?;
    if kind == "local" {
        if !matches!(state_class, "derived" | "user_scoped" | "presence") {
            return Err(Error::InvalidDefinition.into());
        }
    } else if state_class != "replicated" {
        return Err(Error::InvalidDefinition.into());
    }
    let kind = match kind {
        "profile_state" => {
            let immutable = object["immutable"]
                .as_bool()
                .ok_or(Error::InvalidDefinition)?;
            let unique_among_siblings = match object.get("unique_among_siblings") {
                None => false,
                Some(Json::Bool(flag)) => {
                    if *flag && !(required && immutable) {
                        return Err(Error::InvalidDefinition.into());
                    }
                    *flag
                }
                Some(_) => return Err(Error::InvalidDefinition.into()),
            };
            validate_value_schema(&object["value_schema"], 1)?;
            ComponentFieldKind::ProfileState {
                immutable,
                unique_among_siblings,
                value_schema: object["value_schema"].clone(),
            }
        }
        "profile_map" => {
            // A profile_map is never required: maps start empty (ADR-0022 decision 2.2, C3).
            if required {
                return Err(Error::InvalidDefinition.into());
            }
            validate_key_schema(&object["key_schema"])?;
            validate_value_schema(&object["value_schema"], 1)?;
            ComponentFieldKind::ProfileMap {
                key_schema: object["key_schema"].clone(),
                value_schema: object["value_schema"].clone(),
            }
        }
        "owned_resource" => {
            if object["primitive"].as_str() != Some("RText") {
                return Err(Error::InvalidDefinition.into());
            }
            let text_policy = match object["text_policy"].as_str() {
                Some("plain") => {
                    if object.contains_key("allowed_marks")
                        || object.contains_key("allowed_inlines")
                    {
                        return Err(Error::InvalidDefinition.into());
                    }
                    TextPolicy::Plain
                }
                Some("rich") => {
                    let marks = match object.get("allowed_marks") {
                        None => MarkMask::ALL,
                        Some(raw) => {
                            let arr = raw.as_array().ok_or(Error::InvalidDefinition)?;
                            let mut keys = Vec::with_capacity(arr.len());
                            for item in arr {
                                keys.push(item.as_str().ok_or(Error::InvalidDefinition)?);
                            }
                            MarkMask::from_mark_keys(keys).map_err(|_| Error::InvalidDefinition)?
                        }
                    };
                    let inlines = match object.get("allowed_inlines") {
                        None => InlineMask::ALL,
                        Some(raw) => {
                            let arr = raw.as_array().ok_or(Error::InvalidDefinition)?;
                            let mut kinds = Vec::with_capacity(arr.len());
                            for item in arr {
                                kinds.push(item.as_str().ok_or(Error::InvalidDefinition)?);
                            }
                            InlineMask::from_inline_kinds(kinds)
                                .map_err(|_| Error::InvalidDefinition)?
                        }
                    };
                    TextPolicy::Rich { marks, inlines }
                }
                _ => return Err(Error::InvalidDefinition.into()),
            };
            ComponentFieldKind::OwnedResource { text_policy }
        }
        "reference" => {
            let integrity = match object["integrity"].as_str() {
                Some("strong_local") => ReferenceIntegrity::StrongLocal,
                Some("soft_loadable") => ReferenceIntegrity::SoftLoadable,
                _ => return Err(Error::InvalidDefinition.into()),
            };
            let scope_policy = match object["scope_policy"].as_str() {
                Some("same_scope") => ReferenceScope::SameScope,
                Some("same_document") => ReferenceScope::SameDocument,
                _ => return Err(Error::InvalidDefinition.into()),
            };
            ComponentFieldKind::Reference {
                targets: parse_targets(&object["target_definitions"])?,
                integrity,
                scope_policy,
                immutable: object["immutable"]
                    .as_bool()
                    .ok_or(Error::InvalidDefinition)?,
            }
        }
        _ => ComponentFieldKind::Local,
    };
    Ok(ComponentFieldSpec { required, kind })
}

fn parse_fields(value: &Json) -> Result<BTreeMap<String, ComponentFieldSpec>> {
    let object = value.as_object().ok_or(Error::InvalidDefinition)?;
    limit("component fields", object.len(), 256)?;
    let mut fields = BTreeMap::new();
    let mut owned = 0usize;
    for (name, field) in object {
        if !slot_identifier(name) {
            return Err(Error::InvalidDefinition.into());
        }
        let spec = parse_field(field)?;
        if matches!(spec.kind, ComponentFieldKind::OwnedResource { .. }) {
            owned += 1;
        }
        fields.insert(name.clone(), spec);
    }
    // Decision 5: owned_resource is at most 64 per component.
    limit("owned resources per component", owned, 64)?;
    Ok(fields)
}

fn parse_commands(value: &Json) -> Result<()> {
    let commands = value.as_array().ok_or(Error::InvalidDefinition)?;
    limit("component commands", commands.len(), 64)?;
    for command in commands {
        exact_object(command, &["name", "runtime_command", "atomic"])?;
        let name = command["name"].as_str().ok_or(Error::InvalidDefinition)?;
        let runtime = command["runtime_command"]
            .as_str()
            .ok_or(Error::InvalidDefinition)?;
        if !slot_identifier(name)
            || !GENERIC_COMMANDS.contains(&runtime)
            || command["atomic"] != Json::Bool(true)
        {
            return Err(Error::InvalidDefinition.into());
        }
    }
    Ok(())
}

fn parse_anchors(value: &Json) -> Result<()> {
    let anchors = value.as_array().ok_or(Error::InvalidDefinition)?;
    let mut seen = BTreeSet::new();
    for anchor in anchors {
        match anchor.as_str() {
            Some("text_point" | "text_range")
                if seen.insert(anchor.as_str().unwrap_or_default()) => {}
            _ => return Err(Error::InvalidDefinition.into()),
        }
    }
    Ok(())
}

fn parse_capabilities(value: &Json) -> Result<BTreeSet<String>> {
    let capabilities = value.as_array().ok_or(Error::InvalidDefinition)?;
    limit("component capabilities", capabilities.len(), 64)?;
    let mut parsed = BTreeSet::new();
    for capability in capabilities {
        match capability.as_str() {
            Some(name) if valid_capability_identifier(name) => {
                if !parsed.insert(name.to_owned()) {
                    return Err(Error::InvalidDefinition.into());
                }
            }
            _ => return Err(Error::InvalidDefinition.into()),
        }
    }
    Ok(parsed)
}

/// The shapes that rule R-f step 8 requires of each profile.
fn check_profile_shape(
    profile: ComponentProfile,
    fields: &BTreeMap<String, ComponentFieldSpec>,
) -> Result<()> {
    match profile {
        ComponentProfile::DatasetV3 => {
            // ADR-0023 rule D1 (columns) and rules D2 and D3 (cells), exactly.
            if fields.len() != 2 {
                return Err(Error::InvalidDefinition.into());
            }
            let columns = fields.get("columns").ok_or(Error::InvalidDefinition)?;
            let cells = fields.get("cells").ok_or(Error::InvalidDefinition)?;
            let expected_columns = json!({
                "type": "array",
                "max_items": 256,
                "items": {"type": "record", "fields": {
                    "field_id": {"schema": {"type": "text", "max_bytes": 64}, "optional": false},
                    "type": {"schema": {"type": "text", "enum": ["text", "int"]}, "optional": false}
                }}
            });
            let columns_ok = columns.required
                && matches!(
                    &columns.kind,
                    ComponentFieldKind::ProfileState { immutable: true, value_schema, .. }
                        if *value_schema == expected_columns
                );
            let expected_key = json!({"type": "text", "max_bytes": 266});
            // A cell int is the signed 64-bit range that the typed cell carried and the wire grammar
            // names `i64`; the bound is explicit in the schema (RM4.5 R2c, recorded against ADR-0023
            // rule D3, which says `int`).
            let expected_value = json!({"type": "one_of", "options": [
                {"type": "text", "max_bytes": 65536},
                {"type": "int", "min": i64::MIN, "max": i64::MAX}
            ]});
            let cells_ok = !cells.required
                && matches!(
                    &cells.kind,
                    ComponentFieldKind::ProfileMap { key_schema, value_schema }
                        if *key_schema == expected_key && *value_schema == expected_value
                );
            if columns_ok && cells_ok {
                Ok(())
            } else {
                Err(Error::InvalidDefinition.into())
            }
        }
        ComponentProfile::DerivedView => {
            // ADR-0023 rule V1: exactly one reference field, named source, immutable, strong_local,
            // same_scope, and targeting core.dataset@1.
            let references: Vec<(&String, &ComponentFieldSpec)> = fields
                .iter()
                .filter(|(_, spec)| matches!(spec.kind, ComponentFieldKind::Reference { .. }))
                .collect();
            let [(name, spec)] = references.as_slice() else {
                return Err(Error::InvalidDefinition.into());
            };
            let expected_target = ComponentDefinitionKey {
                type_id: "core.dataset".to_owned(),
                schema_version: 1,
            };
            let ok = name.as_str() == "source"
                && matches!(
                    &spec.kind,
                    ComponentFieldKind::Reference {
                        targets,
                        integrity: ReferenceIntegrity::StrongLocal,
                        scope_policy: ReferenceScope::SameScope,
                        immutable: true,
                    } if targets == &vec![expected_target.clone()]
                );
            if ok {
                Ok(())
            } else {
                Err(Error::InvalidDefinition.into())
            }
        }
        // core.generic.v1 has no extra requirement (ADR-0022 decision 5).
        _ => Ok(()),
    }
}

impl ComponentDefinition {
    /// Accepts only the closed semantics of an implemented profile. A manifest
    /// cannot install code, reducers, fields, capabilities or schema references.
    pub fn from_manifest(value: CanonicalValue) -> Result<Self> {
        validate_value(&value, 1, &mut 0)?;
        Self::from_json(json_from_cbor(canonical_value_to_cbor(&value)?)?)
    }

    /// The canonical manifest value of a definition written as JSON: the form that a host passes
    /// to operation 131 (`Command::AppendRegistryDefinitions`). The manifest is admitted under the
    /// rules of `from_manifest`.
    pub fn manifest_from_json(manifest: &Json) -> Result<CanonicalValue> {
        let value = Self::from_json(manifest.clone())?.manifest()?;
        Self::from_manifest(value.clone())?;
        Ok(value)
    }

    /// Produces a sanitized structured refusal detail for an invalid component manifest without
    /// altering [`Error::InvalidDefinition`]. Returns `None` when `value` satisfies all manifest
    /// admission rules of [`Self::from_manifest`]. Never includes raw untrusted strings or user
    /// values — only closed rule names and validated identifier tokens.
    pub fn diagnose_manifest_refusal(
        value: &CanonicalValue,
    ) -> Option<collab_types::StructuredRefusalDetail> {
        diagnose_manifest_refusal_inner(value)
    }

    /// Admits a definition of one of the three profiles of ADR-0022 decision 5 (rules R-f
    /// steps 1, 2, 3, 7, and 8). The top-level key set is closed; `root_placeable` is optional.
    fn from_generic_json(
        manifest: Json,
        key: ComponentDefinitionKey,
        profile: ComponentProfile,
    ) -> Result<Self> {
        let object = manifest.as_object().ok_or(Error::InvalidDefinition)?;
        let required = [
            "manifest_format",
            "type_id",
            "schema_version",
            "state_profile",
            "fields",
            "slots",
            "commands",
            "anchors",
            "capabilities",
            "migration_policy",
        ];
        if object
            .keys()
            .any(|k| !required.contains(&k.as_str()) && k != "root_placeable")
            || required.iter().any(|k| !object.contains_key(*k))
        {
            return Err(Error::InvalidDefinition.into());
        }
        if manifest["manifest_format"] != 1
            || manifest["migration_policy"] != Json::String("explicit_only".into())
        {
            return Err(Error::InvalidDefinition.into());
        }
        let root_placeable = match object.get("root_placeable") {
            None => true,
            Some(Json::Bool(flag)) => *flag,
            Some(_) => return Err(Error::InvalidDefinition.into()),
        };
        let fields = parse_fields(&manifest["fields"])?;
        let slots = parse_slots_from_json(&manifest["slots"])?;
        parse_commands(&manifest["commands"])?;
        parse_anchors(&manifest["anchors"])?;
        let capabilities = parse_capabilities(&manifest["capabilities"])?;
        check_profile_shape(profile, &fields)?;
        limit(
            "manifest bytes",
            encoded_size(&json_to_cbor(&manifest)?),
            MAX_MANIFEST_BYTES,
        )?;
        let hash = definition_hash(&manifest)?;
        Ok(Self {
            key,
            profile,
            slots,
            fields,
            capabilities,
            root_placeable,
            manifest,
            hash,
        })
    }

    fn from_json(manifest: Json) -> Result<Self> {
        let key = key_from_json(&manifest)?;
        let profile_name = manifest["state_profile"]
            .as_str()
            .ok_or(Error::InvalidDefinition)?;
        let profile = match profile_name {
            "core.generic.v1" => ComponentProfile::Generic,
            "core.dataset.v3" => ComponentProfile::DatasetV3,
            "core.derived-view.v1" => ComponentProfile::DerivedView,
            _ => return Err(Error::UnsupportedStateProfile.into()),
        };
        Self::from_generic_json(manifest, key, profile)
    }

    /// The content address of this definition (rule R-b).
    pub fn hash(&self) -> [u8; 32] {
        self.hash
    }

    pub fn key(&self) -> &ComponentDefinitionKey {
        &self.key
    }
    pub fn profile(&self) -> ComponentProfile {
        self.profile
    }
    /// The state profile identifier of this definition.
    pub fn state_profile_id(&self) -> &'static str {
        self.profile.state_profile_id()
    }
    /// The fields of the definition (ADR-0022 decision 4).
    pub fn fields(&self) -> &BTreeMap<String, ComponentFieldSpec> {
        &self.fields
    }
    pub fn slots(&self) -> &BTreeMap<String, ComponentSlotSpec> {
        &self.slots
    }
    /// The static slot named `name`. A family entry declares no static slot, so it is not found
    /// here; `family` finds it.
    pub fn slot(&self, name: &str) -> Option<&ComponentSlotSpec> {
        self.slots.get(name).filter(|spec| spec.family.is_none())
    }
    /// The slot family that `name` is a member of: the entry whose prefix and 32 lowercase
    /// hexadecimal digits make `name`, and the ComponentId of its key component (ADR-0023
    /// decision 2).
    pub fn family_of(
        &self,
        name: &str,
    ) -> Option<(&ComponentSlotSpec, &SlotFamilyRule, ComponentId)> {
        let (prefix, _) = name.split_once(':')?;
        let spec = self.slots.get(prefix)?;
        let rule = spec.family.as_ref()?;
        family_member_key(&rule.prefix, name).map(|key| (spec, rule, key))
    }
    /// Whether the component may be placed directly in the scope root (ADR-0022 decision 8.2).
    pub fn root_placeable(&self) -> bool {
        self.root_placeable
    }
    /// The declared capability identifiers of this definition (ADR-0028).
    pub fn capabilities(&self) -> &BTreeSet<String> {
        &self.capabilities
    }
    pub fn manifest(&self) -> Result<CanonicalValue> {
        canonical_value_from_cbor(json_to_cbor(&self.manifest)?)
    }
}

fn manifest_refusal(
    reason: &str,
    type_id: Option<&str>,
    field: Option<&str>,
    slot: Option<&str>,
) -> collab_types::StructuredRefusalDetail {
    collab_types::StructuredRefusalDetail::manifest_refusal(
        Error::InvalidDefinition.code(),
        reason,
        type_id,
        field,
        slot,
    )
}

fn diagnose_manifest_fields_json(
    value: &Json,
    type_id: Option<&str>,
) -> Option<collab_types::StructuredRefusalDetail> {
    let Some(object) = value.as_object() else {
        return Some(manifest_refusal("invalid_fields", type_id, None, None));
    };
    if let Err(err) = limit("component fields", object.len(), 256) {
        return Some(collab_types::StructuredRefusalDetail::from_collab_error(
            &err,
        ));
    }
    let mut owned = 0usize;
    for (name, field_val) in object {
        if !slot_identifier(name) {
            // Never echo raw untrusted field names that fail the identifier grammar.
            return Some(manifest_refusal("invalid_field_name", type_id, None, None));
        }
        let field = Some(name.as_str());
        let Some(field_obj) = field_val.as_object() else {
            return Some(manifest_refusal(
                "invalid_field_definition",
                type_id,
                field,
                None,
            ));
        };
        let Some(kind) = field_obj.get("kind").and_then(Json::as_str) else {
            return Some(manifest_refusal("invalid_field_kind", type_id, field, None));
        };
        let (required_keys, optional_keys): (&[&str], &[&str]) = match kind {
            "profile_state" => (
                &[
                    "kind",
                    "state_class",
                    "required",
                    "immutable",
                    "value_schema",
                ],
                &["unique_among_siblings"],
            ),
            "profile_map" => (
                &[
                    "kind",
                    "state_class",
                    "required",
                    "key_schema",
                    "value_schema",
                ],
                &[],
            ),
            "owned_resource" => (
                &[
                    "kind",
                    "state_class",
                    "required",
                    "primitive",
                    "text_policy",
                ],
                &["allowed_marks", "allowed_inlines"],
            ),
            "reference" => (
                &[
                    "kind",
                    "state_class",
                    "required",
                    "target_definitions",
                    "integrity",
                    "scope_policy",
                    "immutable",
                ],
                &[],
            ),
            "local" => (&["kind", "state_class", "required"], &[]),
            _ => {
                return Some(manifest_refusal("invalid_field_kind", type_id, field, None));
            }
        };
        if required_keys.iter().any(|k| !field_obj.contains_key(*k))
            || field_obj.keys().any(|k| {
                !required_keys.contains(&k.as_str()) && !optional_keys.contains(&k.as_str())
            })
        {
            return Some(manifest_refusal(
                "missing_or_unknown_field_key",
                type_id,
                field,
                None,
            ));
        }
        let Some(required) = field_obj["required"].as_bool() else {
            return Some(manifest_refusal(
                "invalid_field_required",
                type_id,
                field,
                None,
            ));
        };
        let Some(state_class) = field_obj["state_class"].as_str() else {
            return Some(manifest_refusal(
                "invalid_field_state_class",
                type_id,
                field,
                None,
            ));
        };
        if kind == "local" {
            if !matches!(state_class, "derived" | "user_scoped" | "presence") {
                return Some(manifest_refusal(
                    "invalid_field_state_class",
                    type_id,
                    field,
                    None,
                ));
            }
        } else if state_class != "replicated" {
            return Some(manifest_refusal(
                "invalid_field_state_class",
                type_id,
                field,
                None,
            ));
        }
        match kind {
            "profile_state" => {
                let Some(immutable) = field_obj["immutable"].as_bool() else {
                    return Some(manifest_refusal(
                        "invalid_field_immutable",
                        type_id,
                        field,
                        None,
                    ));
                };
                match field_obj.get("unique_among_siblings") {
                    None => {}
                    Some(Json::Bool(true)) if !(required && immutable) => {
                        return Some(manifest_refusal(
                            "unique_among_siblings_requires_required_immutable",
                            type_id,
                            field,
                            None,
                        ));
                    }
                    Some(Json::Bool(_)) => {}
                    Some(_) => {
                        return Some(manifest_refusal(
                            "invalid_unique_among_siblings",
                            type_id,
                            field,
                            None,
                        ));
                    }
                }
                if validate_value_schema(&field_obj["value_schema"], 1).is_err() {
                    return Some(manifest_refusal(
                        "invalid_value_schema",
                        type_id,
                        field,
                        None,
                    ));
                }
            }
            "profile_map" => {
                if required {
                    return Some(manifest_refusal(
                        "profile_map_must_be_optional",
                        type_id,
                        field,
                        None,
                    ));
                }
                if validate_key_schema(&field_obj["key_schema"]).is_err() {
                    return Some(manifest_refusal("invalid_key_schema", type_id, field, None));
                }
                if validate_value_schema(&field_obj["value_schema"], 1).is_err() {
                    return Some(manifest_refusal(
                        "invalid_value_schema",
                        type_id,
                        field,
                        None,
                    ));
                }
            }
            "owned_resource" => {
                owned += 1;
                if field_obj["primitive"].as_str() != Some("RText") {
                    return Some(manifest_refusal(
                        "invalid_owned_resource_primitive",
                        type_id,
                        field,
                        None,
                    ));
                }
                match field_obj["text_policy"].as_str() {
                    Some("plain") => {
                        if field_obj.contains_key("allowed_marks")
                            || field_obj.contains_key("allowed_inlines")
                        {
                            return Some(manifest_refusal(
                                "plain_text_forbids_allowed_marks_or_inlines",
                                type_id,
                                field,
                                None,
                            ));
                        }
                    }
                    Some("rich") => {
                        if let Some(raw) = field_obj.get("allowed_marks") {
                            let Some(arr) = raw.as_array() else {
                                return Some(manifest_refusal(
                                    "invalid_allowed_marks",
                                    type_id,
                                    field,
                                    None,
                                ));
                            };
                            let mut seen = BTreeSet::new();
                            for item in arr {
                                let Some(mark_key) = item.as_str() else {
                                    return Some(manifest_refusal(
                                        "invalid_allowed_marks",
                                        type_id,
                                        field,
                                        None,
                                    ));
                                };
                                if MarkMask::bit_for_mark_key(mark_key).is_none() {
                                    return Some(manifest_refusal(
                                        "unknown_mark_key",
                                        type_id,
                                        field,
                                        None,
                                    ));
                                }
                                if !seen.insert(mark_key) {
                                    return Some(manifest_refusal(
                                        "duplicate_mark_key",
                                        type_id,
                                        field,
                                        None,
                                    ));
                                }
                            }
                        }
                        if let Some(raw) = field_obj.get("allowed_inlines") {
                            let Some(arr) = raw.as_array() else {
                                return Some(manifest_refusal(
                                    "invalid_allowed_inlines",
                                    type_id,
                                    field,
                                    None,
                                ));
                            };
                            let mut seen = BTreeSet::new();
                            for item in arr {
                                let Some(inline_kind) = item.as_str() else {
                                    return Some(manifest_refusal(
                                        "invalid_allowed_inlines",
                                        type_id,
                                        field,
                                        None,
                                    ));
                                };
                                if InlineKind::from_id(inline_kind).is_none() {
                                    return Some(manifest_refusal(
                                        "unknown_inline_kind",
                                        type_id,
                                        field,
                                        None,
                                    ));
                                }
                                if !seen.insert(inline_kind) {
                                    return Some(manifest_refusal(
                                        "duplicate_inline_kind",
                                        type_id,
                                        field,
                                        None,
                                    ));
                                }
                            }
                        }
                    }
                    _ => {
                        return Some(manifest_refusal(
                            "invalid_text_policy",
                            type_id,
                            field,
                            None,
                        ));
                    }
                }
            }
            "reference" => {
                if !matches!(
                    field_obj["integrity"].as_str(),
                    Some("strong_local" | "soft_loadable")
                ) {
                    return Some(manifest_refusal(
                        "invalid_reference_integrity",
                        type_id,
                        field,
                        None,
                    ));
                }
                if !matches!(
                    field_obj["scope_policy"].as_str(),
                    Some("same_scope" | "same_document")
                ) {
                    return Some(manifest_refusal(
                        "invalid_reference_scope_policy",
                        type_id,
                        field,
                        None,
                    ));
                }
                let Some(targets) = field_obj["target_definitions"].as_array() else {
                    return Some(manifest_refusal(
                        "invalid_reference_targets",
                        type_id,
                        field,
                        None,
                    ));
                };
                if targets.is_empty() {
                    return Some(manifest_refusal(
                        "invalid_reference_targets",
                        type_id,
                        field,
                        None,
                    ));
                }
                if let Err(err) = limit("reference target definitions", targets.len(), 64) {
                    return Some(collab_types::StructuredRefusalDetail::from_collab_error(
                        &err,
                    ));
                }
                let mut seen_targets = BTreeSet::new();
                for target in targets {
                    if exact_object(target, &["type_id", "schema_version"]).is_err() {
                        return Some(manifest_refusal(
                            "invalid_reference_targets",
                            type_id,
                            field,
                            None,
                        ));
                    }
                    let Ok(key) = key_from_json(target) else {
                        return Some(manifest_refusal(
                            "invalid_reference_targets",
                            type_id,
                            field,
                            None,
                        ));
                    };
                    if !seen_targets.insert(key) {
                        return Some(manifest_refusal(
                            "duplicate_reference_target",
                            type_id,
                            field,
                            None,
                        ));
                    }
                }
                if !field_obj["immutable"].is_boolean() {
                    return Some(manifest_refusal(
                        "invalid_field_immutable",
                        type_id,
                        field,
                        None,
                    ));
                }
            }
            _ => {}
        }
    }
    if let Err(err) = limit("owned resources per component", owned, 64) {
        return Some(collab_types::StructuredRefusalDetail::from_collab_error(
            &err,
        ));
    }
    None
}

fn diagnose_manifest_slots_json(
    value: &Json,
    type_id: Option<&str>,
) -> Option<collab_types::StructuredRefusalDetail> {
    let Some(slots_obj) = value.as_object() else {
        return Some(manifest_refusal("invalid_slots", type_id, None, None));
    };
    if let Err(err) = limit("component slots", slots_obj.len(), 32) {
        return Some(collab_types::StructuredRefusalDetail::from_collab_error(
            &err,
        ));
    }
    for (slot_name, slot_val) in slots_obj {
        if !slot_identifier(slot_name) {
            return Some(manifest_refusal("invalid_slot_name", type_id, None, None));
        }
        let slot = Some(slot_name.as_str());
        let Some(slot_map) = slot_val.as_object() else {
            return Some(manifest_refusal(
                "invalid_slot_definition",
                type_id,
                None,
                slot,
            ));
        };
        const REQUIRED_SLOT_KEYS: [&str; 3] = ["min", "max", "allowed_definitions"];
        const OPTIONAL_SLOT_KEYS: [&str; 2] = ["slot_family", "allowed_capabilities"];
        if REQUIRED_SLOT_KEYS
            .iter()
            .any(|k| !slot_map.contains_key(*k))
            || slot_map.keys().any(|k| {
                !REQUIRED_SLOT_KEYS.contains(&k.as_str())
                    && !OPTIONAL_SLOT_KEYS.contains(&k.as_str())
            })
        {
            return Some(manifest_refusal(
                "invalid_slot_definition",
                type_id,
                None,
                slot,
            ));
        }
        let Some(min) = slot_map
            .get("min")
            .and_then(Json::as_u64)
            .filter(|v| *v <= MAX_LIVE_COMPONENTS as u64)
        else {
            return Some(manifest_refusal("invalid_slot_bounds", type_id, None, slot));
        };
        let max = match slot_map.get("max") {
            Some(Json::Null) => None,
            Some(raw_max) => {
                let Some(m) = raw_max
                    .as_u64()
                    .filter(|v| *v <= MAX_LIVE_COMPONENTS as u64)
                else {
                    return Some(manifest_refusal("invalid_slot_bounds", type_id, None, slot));
                };
                if min > m {
                    return Some(manifest_refusal("invalid_slot_bounds", type_id, None, slot));
                }
                Some(m)
            }
            None => {
                return Some(manifest_refusal("invalid_slot_bounds", type_id, None, slot));
            }
        };
        let Some(allowed_raw) = slot_map.get("allowed_definitions").and_then(Json::as_array) else {
            return Some(manifest_refusal(
                "invalid_slot_allowed_definitions",
                type_id,
                None,
                slot,
            ));
        };
        if let Err(err) = limit("slot allowed definitions", allowed_raw.len(), 64) {
            return Some(collab_types::StructuredRefusalDetail::from_collab_error(
                &err,
            ));
        }
        let mut seen_defs = BTreeSet::new();
        for target in allowed_raw {
            if target.as_object().map(|v| v.len()) != Some(2) {
                return Some(manifest_refusal(
                    "invalid_slot_allowed_definitions",
                    type_id,
                    None,
                    slot,
                ));
            }
            let Ok(key) = key_from_json(target) else {
                return Some(manifest_refusal(
                    "invalid_slot_allowed_definitions",
                    type_id,
                    None,
                    slot,
                ));
            };
            if !seen_defs.insert(key) {
                return Some(manifest_refusal(
                    "duplicate_slot_allowed_definition",
                    type_id,
                    None,
                    slot,
                ));
            }
        }
        let mut cap_count = 0usize;
        if let Some(caps_val) = slot_map.get("allowed_capabilities") {
            let Some(caps_raw) = caps_val.as_array() else {
                return Some(manifest_refusal(
                    "invalid_slot_allowed_capabilities",
                    type_id,
                    None,
                    slot,
                ));
            };
            if caps_raw.is_empty() {
                let reason = if allowed_raw.is_empty() {
                    "empty_slot_admission"
                } else {
                    "empty_slot_allowed_capabilities"
                };
                return Some(manifest_refusal(reason, type_id, None, slot));
            }
            if let Err(err) = limit("slot allowed capabilities", caps_raw.len(), 64) {
                return Some(collab_types::StructuredRefusalDetail::from_collab_error(
                    &err,
                ));
            }
            let mut seen_caps = BTreeSet::new();
            for cap in caps_raw {
                let Some(name) = cap.as_str() else {
                    return Some(manifest_refusal(
                        "invalid_capability_id",
                        type_id,
                        None,
                        slot,
                    ));
                };
                if !identifier(name) {
                    return Some(manifest_refusal(
                        "invalid_capability_id",
                        type_id,
                        None,
                        slot,
                    ));
                }
                if name.starts_with("core.") && !official_core_capabilities().contains(name) {
                    return Some(manifest_refusal(
                        "undeclared_core_capability",
                        type_id,
                        None,
                        slot,
                    ));
                }
                if !seen_caps.insert(name) {
                    return Some(manifest_refusal(
                        "duplicate_capability",
                        type_id,
                        None,
                        slot,
                    ));
                }
                cap_count += 1;
            }
        }
        if allowed_raw.is_empty() && cap_count == 0 {
            return Some(manifest_refusal(
                "empty_slot_admission",
                type_id,
                None,
                slot,
            ));
        }
        if let Some(rule) = slot_map.get("slot_family") {
            let family_ok = min == 0
                && max.is_none()
                && rule.as_object().is_some_and(|rule_obj| {
                    rule_obj.len() == 3
                        && rule_obj
                            .get("prefix")
                            .and_then(Json::as_str)
                            .is_some_and(|p| {
                                slot_identifier(p) && p == SLOT_FAMILY_PREFIX && p == *slot_name
                            })
                        && rule_obj
                            .get("key_slot")
                            .and_then(Json::as_str)
                            .is_some_and(slot_identifier)
                        && rule_obj.get("key_definition").is_some_and(|kd| {
                            kd.as_object().map(|v| v.len()) == Some(2) && key_from_json(kd).is_ok()
                        })
                });
            if !family_ok {
                return Some(manifest_refusal("invalid_slot_family", type_id, None, slot));
            }
        }
    }
    None
}

fn diagnose_manifest_refusal_inner(
    value: &CanonicalValue,
) -> Option<collab_types::StructuredRefusalDetail> {
    if let Err(err) = validate_value(value, 1, &mut 0) {
        return Some(match err {
            collab_types::CollabError::ComponentKernel(Error::LimitExceeded { .. }) => {
                collab_types::StructuredRefusalDetail::from_collab_error(&err)
            }
            _ => manifest_refusal("invalid_manifest_value", None, None, None),
        });
    }
    if !matches!(value, CanonicalValue::Map(_)) {
        return Some(manifest_refusal("manifest_not_a_map", None, None, None));
    }
    let manifest = match canonical_value_to_cbor(value).and_then(json_from_cbor) {
        Ok(json) => json,
        Err(_) => {
            return Some(manifest_refusal("invalid_manifest_value", None, None, None));
        }
    };
    let Some(object) = manifest.as_object() else {
        return Some(manifest_refusal("manifest_not_a_map", None, None, None));
    };

    // Match `from_json` ordering: `type_id`, `schema_version`, `state_profile`, then top-level keys.
    let Some(raw_type_id) = object.get("type_id") else {
        return Some(manifest_refusal(
            "missing_or_unknown_manifest_key",
            None,
            None,
            None,
        ));
    };
    let Some(type_id_str) = raw_type_id.as_str().filter(|v| identifier(v)) else {
        return Some(manifest_refusal("invalid_type_id", None, None, None));
    };
    let type_id = Some(type_id_str);

    let Some(raw_schema_version) = object.get("schema_version") else {
        return Some(manifest_refusal(
            "missing_or_unknown_manifest_key",
            type_id,
            None,
            None,
        ));
    };
    if raw_schema_version
        .as_u64()
        .filter(|v| (1..=u32::MAX as u64).contains(v))
        .is_none()
    {
        return Some(manifest_refusal(
            "invalid_schema_version",
            type_id,
            None,
            None,
        ));
    }

    let Some(raw_profile) = object.get("state_profile") else {
        return Some(manifest_refusal(
            "missing_or_unknown_manifest_key",
            type_id,
            None,
            None,
        ));
    };
    let Some(profile_name) = raw_profile.as_str() else {
        return Some(manifest_refusal(
            "invalid_state_profile",
            type_id,
            None,
            None,
        ));
    };
    let profile = match profile_name {
        "core.generic.v1" => ComponentProfile::Generic,
        "core.dataset.v3" => ComponentProfile::DatasetV3,
        "core.derived-view.v1" => ComponentProfile::DerivedView,
        _ => {
            return Some(collab_types::StructuredRefusalDetail::manifest_refusal(
                Error::UnsupportedStateProfile.code(),
                "unsupported_state_profile",
                type_id,
                None,
                None,
            ));
        }
    };

    const REQUIRED_MANIFEST_KEYS: [&str; 10] = [
        "manifest_format",
        "type_id",
        "schema_version",
        "state_profile",
        "fields",
        "slots",
        "commands",
        "anchors",
        "capabilities",
        "migration_policy",
    ];
    if object
        .keys()
        .any(|k| !REQUIRED_MANIFEST_KEYS.contains(&k.as_str()) && k != "root_placeable")
        || REQUIRED_MANIFEST_KEYS
            .iter()
            .any(|k| !object.contains_key(*k))
    {
        return Some(manifest_refusal(
            "missing_or_unknown_manifest_key",
            type_id,
            None,
            None,
        ));
    }
    if manifest["manifest_format"] != 1 {
        return Some(manifest_refusal(
            "invalid_manifest_format",
            type_id,
            None,
            None,
        ));
    }
    if manifest["migration_policy"] != Json::String("explicit_only".into()) {
        return Some(manifest_refusal(
            "invalid_migration_policy",
            type_id,
            None,
            None,
        ));
    }
    if object
        .get("root_placeable")
        .is_some_and(|flag| !flag.is_boolean())
    {
        return Some(manifest_refusal(
            "invalid_root_placeable",
            type_id,
            None,
            None,
        ));
    }

    if let Some(detail) = diagnose_manifest_fields_json(&manifest["fields"], type_id) {
        return Some(detail);
    }
    if let Some(detail) = diagnose_manifest_slots_json(&manifest["slots"], type_id) {
        return Some(detail);
    }
    if let Err(err) = parse_commands(&manifest["commands"]) {
        return Some(match err {
            collab_types::CollabError::ComponentKernel(Error::LimitExceeded { .. }) => {
                collab_types::StructuredRefusalDetail::from_collab_error(&err)
            }
            _ => manifest_refusal("invalid_commands", type_id, None, None),
        });
    }
    if parse_anchors(&manifest["anchors"]).is_err() {
        return Some(manifest_refusal("invalid_anchors", type_id, None, None));
    }
    let Some(caps_raw) = manifest["capabilities"].as_array() else {
        return Some(manifest_refusal(
            "invalid_capabilities",
            type_id,
            None,
            None,
        ));
    };
    if let Err(err) = limit("component capabilities", caps_raw.len(), 64) {
        return Some(collab_types::StructuredRefusalDetail::from_collab_error(
            &err,
        ));
    }
    let mut seen_caps = BTreeSet::new();
    for cap in caps_raw {
        let Some(name) = cap.as_str() else {
            return Some(manifest_refusal(
                "invalid_capability_id",
                type_id,
                None,
                None,
            ));
        };
        if !identifier(name) {
            return Some(manifest_refusal(
                "invalid_capability_id",
                type_id,
                None,
                None,
            ));
        }
        if name.starts_with("core.") && !official_core_capabilities().contains(name) {
            return Some(manifest_refusal(
                "undeclared_core_capability",
                type_id,
                None,
                None,
            ));
        }
        if !seen_caps.insert(name) {
            return Some(manifest_refusal(
                "duplicate_capability",
                type_id,
                None,
                None,
            ));
        }
    }

    let fields = match parse_fields(&manifest["fields"]) {
        Ok(fields) => fields,
        Err(err) => {
            return Some(collab_types::StructuredRefusalDetail::from_collab_error(
                &err,
            ));
        }
    };
    if check_profile_shape(profile, &fields).is_err() {
        return Some(manifest_refusal(
            "invalid_profile_shape",
            type_id,
            None,
            None,
        ));
    }
    match json_to_cbor(&manifest)
        .and_then(|cbor| limit("manifest bytes", encoded_size(&cbor), MAX_MANIFEST_BYTES))
    {
        Ok(()) => {}
        Err(err) => {
            return Some(collab_types::StructuredRefusalDetail::from_collab_error(
                &err,
            ));
        }
    }

    // Fallback safety check: if `from_manifest` still fails for any reason, surface it.
    match ComponentDefinition::from_manifest(value.clone()) {
        Ok(_) => None,
        Err(err) => Some(collab_types::StructuredRefusalDetail::from_collab_error(
            &err,
        )),
    }
}

/// One registry entry: a definition and the operations 131 that carried its hash (rule R-p).
#[derive(Debug, PartialEq, Eq)]
pub struct RegistryEntry {
    definition: ComponentDefinition,
    introduced_by: BTreeSet<OperationId>,
}

impl Clone for RegistryEntry {
    fn clone(&self) -> Self {
        crate::instrumentation::count(crate::instrumentation::Counter::RegistryEntryClones);
        Self {
            definition: self.definition.clone(),
            introduced_by: self.introduced_by.clone(),
        }
    }
}

impl RegistryEntry {
    pub fn definition(&self) -> &ComponentDefinition {
        &self.definition
    }

    /// The OperationIds that introduced this hash, sorted and distinct (rule R-p).
    pub fn introduced_by(&self) -> &BTreeSet<OperationId> {
        &self.introduced_by
    }
}

/// The reasons of a registry diagnostic. `DefinitionKeyConflict` is the only reason (rule R-e).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RegistryDiagnosticReason {
    DefinitionKeyConflict,
}

/// A diagnostic on one entry, recomputed from the entries at admission (rules R-e and R-i).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct RegistryDiagnostic {
    pub definition_hash: [u8; 32],
    pub reason: RegistryDiagnosticReason,
}

/// The effective registry of a document: the grow-only set of entries (rule R-d), keyed by
/// content hash, with a key index for diagnostics and visibility (rule R-e).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentRegistry {
    // Each entry is shared (RM4.4 run 8, R8): an append copies the map of pointers and clones
    // only the entries it changes, so an untouched definition is never copied.
    entries: Arc<BTreeMap<[u8; 32], Arc<RegistryEntry>>>,
    keys: Arc<BTreeMap<ComponentDefinitionKey, BTreeSet<[u8; 32]>>>,
}

/// The content hashes of O (rule R-a), computed once from the build-validated file.
fn official_hashes() -> &'static BTreeSet<[u8; 32]> {
    static HASHES: OnceLock<BTreeSet<[u8; 32]>> = OnceLock::new();
    HASHES.get_or_init(|| {
        official_definitions()
            .expect("build-validated official registry")
            .iter()
            .map(|manifest| definition_hash(manifest).expect("build-validated official definition"))
            .collect()
    })
}

fn key_index(
    entries: &BTreeMap<[u8; 32], Arc<RegistryEntry>>,
) -> BTreeMap<ComponentDefinitionKey, BTreeSet<[u8; 32]>> {
    let mut keys: BTreeMap<ComponentDefinitionKey, BTreeSet<[u8; 32]>> = BTreeMap::new();
    for (hash, entry) in entries {
        keys.entry(entry.definition.key.clone())
            .or_default()
            .insert(*hash);
    }
    keys
}

impl ComponentRegistry {
    /// The official definition set O (ADR-0022 rule R-a). A document starts from O.
    pub fn official() -> Self {
        static REGISTRY: OnceLock<ComponentRegistry> = OnceLock::new();
        REGISTRY
            .get_or_init(|| {
                Self::build_official().expect("build-validated official component registry")
            })
            .clone()
    }

    fn build_official() -> Result<Self> {
        Self::official_from(official_definitions()?)
    }

    /// The registry of O built from `manifests`. Two official definitions that share a key
    /// are a conflict inside the single official file (ADR-0022 decision 6, rule R-e).
    fn official_from(manifests: &[Json]) -> Result<Self> {
        let mut keys = BTreeSet::new();
        for manifest in manifests {
            if !keys.insert(key_from_json(manifest)?) {
                return Err(Error::ComponentDefinitionConflict.into());
            }
        }
        let entries = manifests
            .iter()
            .cloned()
            .map(|manifest| Ok((ComponentDefinition::from_json(manifest)?, BTreeSet::new())))
            .collect::<Result<Vec<_>>>()?;
        Self::from_entries(entries)
    }

    /// Builds a registry from its entries and checks the rules that need no causal context:
    /// the base (rule R-a), provenance (rule R-i), the core reservation (rule R-f step 4),
    /// reference existence (checked at snapshot admission), and the budget (rule B-4).
    fn from_entries(entries: Vec<(ComponentDefinition, BTreeSet<OperationId>)>) -> Result<Self> {
        limit("component definitions", entries.len(), MAX_DEFINITIONS)?;
        let mut by_hash = BTreeMap::new();
        for (definition, introduced_by) in entries {
            let hash = definition.hash;
            if by_hash
                .insert(
                    hash,
                    Arc::new(RegistryEntry {
                        definition,
                        introduced_by,
                    }),
                )
                .is_some()
            {
                return Err(Error::InvalidDefinition.into());
            }
        }
        if official_hashes()
            .iter()
            .any(|hash| !by_hash.contains_key(hash))
        {
            return Err(Error::RegistryMismatch.into());
        }
        for entry in by_hash.values() {
            if !official_hashes().contains(&entry.definition.hash)
                && (entry.introduced_by.is_empty()
                    || entry.definition.key.type_id.starts_with("core."))
            {
                return Err(Error::InvalidDefinition.into());
            }
        }
        let keys = key_index(&by_hash);
        for entry in by_hash.values() {
            for slot in entry.definition.slots.values() {
                // A slot family names its key definition as well (ADR-0023 decision 2).
                let family_key = slot.family.iter().map(|rule| &rule.key_definition);
                for allowed in slot.allowed_definitions.iter().chain(family_key) {
                    if !keys.contains_key(allowed) {
                        return Err(Error::InvalidDefinition.into());
                    }
                }
            }
        }
        Ok(Self {
            entries: Arc::new(by_hash),
            keys: Arc::new(keys),
        })
    }

    /// The registry of O plus `carried`, the definitions that a canonical state carries (rule R-i
    /// as amended by RR1), under the checks of `from_entries`. The official entries are shared
    /// with the process-wide official registry instead of being copied, so a state that carries no definition
    /// decodes to the shared registry itself, and one that carries definitions copies only the map of
    /// shared entries.
    fn official_with(carried: Vec<(ComponentDefinition, BTreeSet<OperationId>)>) -> Result<Self> {
        let official = Self::official();
        if carried.is_empty() {
            return Ok(official);
        }
        limit(
            "component definitions",
            official.entries.len() + carried.len(),
            MAX_DEFINITIONS,
        )?;
        let mut by_hash = (*official.entries).clone();
        for (definition, introduced_by) in carried {
            if introduced_by.is_empty() || definition.key.type_id.starts_with("core.") {
                return Err(Error::InvalidDefinition.into());
            }
            let hash = definition.hash;
            let entry = Arc::new(RegistryEntry {
                definition,
                introduced_by,
            });
            if by_hash.insert(hash, entry).is_some() {
                return Err(Error::InvalidDefinition.into());
            }
        }
        let keys = key_index(&by_hash);
        for entry in by_hash.values() {
            for slot in entry.definition.slots.values() {
                // A slot family names its key definition as well (ADR-0023 decision 2).
                let family_key = slot.family.iter().map(|rule| &rule.key_definition);
                for allowed in slot.allowed_definitions.iter().chain(family_key) {
                    if !keys.contains_key(allowed) {
                        return Err(Error::InvalidDefinition.into());
                    }
                }
            }
        }
        Ok(Self {
            entries: Arc::new(by_hash),
            keys: Arc::new(keys),
        })
    }

    pub fn definitions(&self) -> impl Iterator<Item = &ComponentDefinition> {
        self.entries.values().map(|entry| &entry.definition)
    }

    pub fn entries(&self) -> impl Iterator<Item = &RegistryEntry> {
        self.entries.values().map(|entry| entry.as_ref())
    }

    /// The definition with content address `hash`, if the registry holds it (ADR-0022 rule R-b).
    pub fn definition_by_hash(&self, hash: &[u8; 32]) -> Option<&ComponentDefinition> {
        self.entries.get(hash).map(|entry| &entry.definition)
    }

    /// The provenance of the entry with `hash`, if the registry holds it (rule R-p).
    pub fn introduced_by(&self, hash: &[u8; 32]) -> Option<&BTreeSet<OperationId>> {
        self.entries.get(hash).map(|entry| entry.introduced_by())
    }

    /// Whether the two registries are the same allocation (nothing was appended in between).
    pub(crate) fn same_allocation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.entries, &other.entries) && Arc::ptr_eq(&self.keys, &other.keys)
    }

    /// Whether the entry with `hash` is the same allocation in both registries (test support for
    /// the sharing of untouched entries across an append).
    #[cfg(test)]
    pub(crate) fn shares_entry_with(&self, other: &Self, hash: &[u8; 32]) -> bool {
        match (self.entries.get(hash), other.entries.get(hash)) {
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            _ => false,
        }
    }

    /// The DefinitionKeyConflict diagnostics, one for every entry whose key another entry
    /// shares (rule R-e), in definition-hash order.
    pub fn diagnostics(&self) -> Vec<RegistryDiagnostic> {
        self.entries
            .iter()
            .filter(|(_, entry)| {
                self.keys
                    .get(&entry.definition.key)
                    .is_some_and(|hashes| hashes.len() > 1)
            })
            .map(|(hash, _)| RegistryDiagnostic {
                definition_hash: *hash,
                reason: RegistryDiagnosticReason::DefinitionKeyConflict,
            })
            .collect()
    }

    /// The state profile identifiers named by the definitions of this registry, sorted
    /// and unique (ADR-0022 rules H3 and H5).
    pub fn state_profile_ids(&self) -> Vec<&'static str> {
        let mut ids: Vec<&'static str> = self
            .entries
            .values()
            .map(|entry| entry.definition.profile.state_profile_id())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// The definition of `key`. A key that two entries share is ambiguous, so a key-only
    /// lookup refuses it, and a caller pins the content hash instead (rule R-c).
    pub fn definition(&self, key: &ComponentDefinitionKey) -> Result<&ComponentDefinition> {
        let hashes = self
            .keys
            .get(key)
            .ok_or(Error::UnsupportedComponentVersion)?;
        if hashes.len() > 1 {
            return Err(Error::ComponentDefinitionConflict.into());
        }
        let hash = hashes
            .iter()
            .next()
            .ok_or(Error::UnsupportedComponentVersion)?;
        Ok(&self.entries[hash].definition)
    }

    /// Resolves the definition an envelope pins. The entry must hold the envelope's exact
    /// hash, and its key must equal the envelope key. A component never resolves to another
    /// installed definition (rule R-c).
    pub fn pinned_definition(
        &self,
        envelope: &ComponentEnvelopeV1,
    ) -> Result<&ComponentDefinition> {
        let entry = self
            .entries
            .get(&envelope.definition_hash)
            .ok_or(Error::UnsupportedComponentVersion)?;
        if entry.definition.key != envelope.definition {
            return Err(Error::UnsupportedComponentVersion.into());
        }
        Ok(&entry.definition)
    }

    /// Rule R-h for one hash and one consumer operation: a hash of O is always valid; any
    /// other entry is valid when one of its introducers is the consumer or causally precedes
    /// it. An introducer earlier in the same change precedes the consumer through the
    /// causal context's order of one actor's stream.
    pub fn hash_visible<C: CausalContext>(
        &self,
        hash: &[u8; 32],
        consumer: OperationId,
        causal: &C,
    ) -> bool {
        if official_hashes().contains(hash) {
            return true;
        }
        self.entries.get(hash).is_some_and(|entry| {
            entry.introduced_by.iter().any(|introducer| {
                *introducer == consumer || causal.operation_happens_before(*introducer, consumer)
            })
        })
    }

    /// Whether some entry with `key` is visible to `consumer` (rule R-h).
    fn key_visible<C: CausalContext>(
        &self,
        key: &ComponentDefinitionKey,
        consumer: OperationId,
        causal: &C,
    ) -> bool {
        self.keys.get(key).is_some_and(|hashes| {
            hashes
                .iter()
                .any(|hash| self.hash_visible(hash, consumer, causal))
        })
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        encode(&self.to_cbor()?).map_err(super::codec_error)
    }

    /// The key list of the registry (`registry-keys`, wire-protocol.cddl): one
    /// `[definition-hash, type_id, schema_version]` per entry, sorted by definition hash. A host
    /// resolves a definition key to the hash that it pins through this list (rule R-c) and treats a
    /// key that two entries share as a conflict (rule R-e); the full registry read is RM6.
    pub fn keys_cbor(&self) -> Result<Vec<u8>> {
        let keys = self
            .entries
            .iter()
            .map(|(hash, entry)| {
                CborValue::Array(vec![
                    CborValue::Bytes(hash.to_vec()),
                    CborValue::Text(entry.definition.key.type_id.clone()),
                    CborValue::Int(i128::from(entry.definition.key.schema_version)),
                ])
            })
            .collect();
        encode(&CborValue::Array(keys)).map_err(super::codec_error)
    }

    /// Every entry of `self` must remain present, unchanged, in `newer`, and its provenance
    /// may only grow (rule R-d).
    pub fn require_append_only(&self, newer: &Self) -> Result<()> {
        let grown = self.entries.iter().all(|(hash, entry)| {
            newer.entries.get(hash).is_some_and(|candidate| {
                candidate.definition == entry.definition
                    && entry.introduced_by.is_subset(&candidate.introduced_by)
            })
        });
        if grown {
            Ok(())
        } else {
            Err(Error::ComponentDefinitionConflict.into())
        }
    }

    /// Parses the definitions of one operation 131 under rules R-f steps 1 to 5, 7, and 8.
    /// Step 6 is removed by ADR-0022, and count budgets are not change-admission rules (B-1).
    pub(crate) fn parse_appended(
        definitions: &[CanonicalValue],
    ) -> Result<Vec<ComponentDefinition>> {
        let mut seen = BTreeSet::new();
        let mut parsed = Vec::with_capacity(definitions.len());
        for value in definitions {
            if !matches!(value, CanonicalValue::Map(_)) {
                return Err(Error::InvalidDefinition.into());
            }
            let definition = ComponentDefinition::from_manifest(value.clone())?;
            if definition.key.type_id.starts_with("core.")
                && !official_hashes().contains(&definition.hash)
            {
                return Err(Error::InvalidDefinition.into());
            }
            if !seen.insert(definition.hash) {
                return Err(Error::InvalidDefinition.into());
            }
            parsed.push(definition);
        }
        Ok(parsed)
    }

    /// Applies operation 131 to a copy of this registry (rules R-f, R-p, R-h, and R-e). The
    /// copy replaces `self` only when every definition is admitted, so a refused operation
    /// leaves the registry unchanged. Entries that are already present gain provenance.
    pub(crate) fn with_appended<C: CausalContext>(
        &self,
        definitions: &[CanonicalValue],
        operation: OperationId,
        causal: &C,
    ) -> Result<Self> {
        let parsed = Self::parse_appended(definitions)?;
        // Every definition the operation carries is judged by rule R-h, whether its hash is fresh
        // or already present (RM4.4 run 8, R1): admission depends on the operation's causal past,
        // not on whether the hash arrived through another change first.
        let carried: Vec<[u8; 32]> = parsed.iter().map(|definition| definition.hash).collect();
        let next = self.appended_candidate(parsed, operation);
        // A definition may name only keys that are visible to this operation (rule R-h).
        for hash in &carried {
            let definition = &next.entries[hash].definition;
            for slot in definition.slots.values() {
                let family_key = slot.family.iter().map(|rule| &rule.key_definition);
                for allowed in slot.allowed_definitions.iter().chain(family_key) {
                    if !next.key_visible(allowed, operation, causal) {
                        return Err(Error::InvalidDefinition.into());
                    }
                }
            }
        }
        Ok(next)
    }

    /// The copy of this registry that `parsed` would produce for `operation`, without the
    /// visibility checks: an appended hash already present gains the operation as provenance, a hash of O gains nothing, and a fresh
    /// hash becomes an entry introduced by it. `self` is unchanged.
    fn appended_candidate(&self, parsed: Vec<ComponentDefinition>, operation: OperationId) -> Self {
        let mut entries = (*self.entries).clone();
        let mut fresh = Vec::new();
        for definition in parsed {
            let hash = definition.hash;
            match entries.get_mut(&hash) {
                // A definition of O has no provenance (ADR-0022 amendment RR1): carrying it in
                // an operation 131 is admitted and changes nothing.
                Some(_) if official_hashes().contains(&hash) => {}
                Some(entry) => {
                    // Copy-on-write: only the changed entry is cloned; the others stay shared.
                    Arc::make_mut(entry).introduced_by.insert(operation);
                }
                None => {
                    fresh.push(hash);
                    entries.insert(
                        hash,
                        Arc::new(RegistryEntry {
                            definition,
                            introduced_by: BTreeSet::from([operation]),
                        }),
                    );
                }
            }
        }
        let mut keys = (*self.keys).clone();
        for hash in &fresh {
            let key = entries[hash].definition.key.clone();
            keys.entry(key).or_default().insert(*hash);
        }
        Self {
            entries: Arc::new(entries),
            keys: Arc::new(keys),
        }
    }

    /// component-registry-state = [official, entries, diagnostics] (ADR-0022 rule R-i as amended
    /// by RR1). The official value is the SHA-256 of the official file; entries are the definitions
    /// appended by operation 131, sorted by definition hash; each is [hash, definition,
    /// introduced-by] with the introducers sorted; diagnostics are recomputed and sorted by hash.
    pub(crate) fn to_cbor(&self) -> Result<CborValue> {
        let entries = self
            .entries
            .iter()
            .filter(|(hash, _)| !official_hashes().contains(*hash))
            .map(|(hash, entry)| {
                Ok(CborValue::Array(vec![
                    CborValue::Bytes(hash.to_vec()),
                    json_to_cbor(&entry.definition.manifest)?,
                    CborValue::Array(
                        entry
                            .introduced_by
                            .iter()
                            .map(operation_id_to_cbor)
                            .collect(),
                    ),
                ]))
            })
            .collect::<Result<Vec<_>>>()?;
        let diagnostics = self
            .diagnostics()
            .into_iter()
            .map(|diagnostic| {
                CborValue::Array(vec![
                    CborValue::Bytes(diagnostic.definition_hash.to_vec()),
                    CborValue::Int(0),
                ])
            })
            .collect();
        // ADR-0022 rule R-i as amended by RR1: the official set is named by the SHA-256 of the
        // official file, and only the definitions appended by operation 131 are carried.
        Ok(CborValue::Array(vec![
            CborValue::Bytes(official_registry_sha256().to_vec()),
            CborValue::Array(entries),
            CborValue::Array(diagnostics),
        ]))
    }

    pub(crate) fn from_cbor(value: CborValue) -> Result<Self> {
        let [official, entries, diagnostics] =
            super::expect_fixed_array(value, "component-registry-state")?;
        // Rule R-i (RR1): the snapshot names the official set it was written with. A reader with
        // another official file refuses it as a registry mismatch, the class of the Hello check.
        let official: [u8; 32] = collab_codec::expect_bytes(official, "official-registry-sha256")
            .map_err(super::codec_error)?
            .try_into()
            .map_err(|_| Error::InvalidDefinition)?;
        if official != official_registry_sha256() {
            return Err(Error::RegistryMismatch.into());
        }
        let entries = super::expect_array_field(entries, "registry-entries")?;
        limit("component definitions", entries.len(), MAX_DEFINITIONS)?;
        let diagnostics = super::expect_array_field(diagnostics, "registry-diagnostics")?;
        let mut previous: Option<[u8; 32]> = None;
        let mut parsed =
            super::try_vec_with_capacity(entries.len(), "kernel_registry_definitions")?;
        for entry in entries {
            let [hash, definition, introduced_by] =
                super::expect_fixed_array(entry, "registry-entry")?;
            let hash: [u8; 32] = collab_codec::expect_bytes(hash, "definition-hash")
                .map_err(super::codec_error)?
                .try_into()
                .map_err(|_| Error::InvalidDefinition)?;
            if previous.is_some_and(|last| last >= hash) {
                return Err(Error::InvalidDefinition.into());
            }
            previous = Some(hash);
            limit(
                "manifest bytes",
                encoded_size(&definition),
                MAX_MANIFEST_BYTES,
            )?;
            let definition =
                ComponentDefinition::from_manifest(canonical_value_from_cbor(definition)?)?;
            if definition.hash != hash {
                return Err(Error::InvalidDefinition.into());
            }
            // An official definition is never carried (RR1): the reference above stands for it.
            if official_hashes().contains(&hash) {
                return Err(Error::InvalidDefinition.into());
            }
            // A definition outside O never uses the reserved prefix (rule R-f step 4). The check
            // runs per entry, before the budget of the effective registry, so a state with two
            // defects is refused for the entry.
            if definition.key.type_id.starts_with("core.") {
                return Err(Error::InvalidDefinition.into());
            }
            // The introducers are a sorted set of distinct operation identities (rule R-p).
            let mut members = BTreeSet::new();
            let mut last_member: Option<OperationId> = None;
            for raw in super::expect_array_field(introduced_by, "introduced-by")? {
                let member = operation_id_from_cbor(raw)?;
                if last_member.is_some_and(|last| last >= member) {
                    return Err(Error::InvalidDefinition.into());
                }
                last_member = Some(member);
                members.insert(member);
            }
            // An appended definition has at least one introducer (rule R-i).
            if members.is_empty() {
                return Err(Error::InvalidDefinition.into());
            }
            parsed.push((definition, members));
        }
        // The effective registry is the official set plus the carried entries. The official
        // entries are shared with the process-wide registry, never copied.
        let registry = Self::official_with(parsed)?;
        // The diagnostics must equal the recomputed list exactly (rule R-i).
        let mut decoded = Vec::with_capacity(diagnostics.len());
        for raw in diagnostics {
            let [hash, reason] = super::expect_fixed_array(raw, "registry-diagnostic")?;
            let definition_hash: [u8; 32] = collab_codec::expect_bytes(hash, "definition-hash")
                .map_err(super::codec_error)?
                .try_into()
                .map_err(|_| Error::InvalidDefinition)?;
            let reason = match collab_codec::expect_u64(reason, "registry-diagnostic-reason")
                .map_err(super::codec_error)?
            {
                0 => RegistryDiagnosticReason::DefinitionKeyConflict,
                _ => return Err(Error::InvalidDefinition.into()),
            };
            decoded.push(RegistryDiagnostic {
                definition_hash,
                reason,
            });
        }
        if decoded != registry.diagnostics() {
            return Err(Error::InvalidDefinition.into());
        }
        Ok(registry)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResourceIdentity {
    Text(TextId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceOwner {
    ScopeRoot(ScopeId),
    ComponentField(ComponentId, String),
}

pub use collab_types::ComponentReference;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentEnvelopeV1 {
    pub(crate) component_id: ComponentId,
    pub(crate) definition: ComponentDefinitionKey,
    pub(crate) state_scope_id: ScopeId,
    pub(crate) created_by: OperationId,
    /// The content address of the pinned definition (ADR-0022 rule R-c).
    pub(crate) definition_hash: [u8; 32],
    pub(crate) durable_state: BTreeMap<String, CanonicalValue>,
    pub(crate) owned_resources: BTreeMap<String, ResourceIdentity>,
    pub(crate) references: BTreeMap<String, ComponentReference>,
    pub(crate) extensions: BTreeMap<String, CanonicalValue>,
}

impl ComponentEnvelopeV1 {
    pub fn component_id(&self) -> ComponentId {
        self.component_id
    }
    pub fn definition(&self) -> &ComponentDefinitionKey {
        &self.definition
    }
    pub fn state_scope_id(&self) -> ScopeId {
        self.state_scope_id
    }
    pub fn created_by(&self) -> OperationId {
        self.created_by
    }
    /// The pinned content address `definition-hash` of the envelope (rule R-c).
    pub fn definition_hash(&self) -> [u8; 32] {
        self.definition_hash
    }
    pub fn durable_state(&self) -> &BTreeMap<String, CanonicalValue> {
        &self.durable_state
    }
    pub fn owned_resources(&self) -> &BTreeMap<String, ResourceIdentity> {
        &self.owned_resources
    }
    pub fn references(&self) -> &BTreeMap<String, ComponentReference> {
        &self.references
    }
    pub fn extensions(&self) -> &BTreeMap<String, CanonicalValue> {
        &self.extensions
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentCapabilities {
    pub declared: Vec<String>,
    pub supported_commands: Vec<String>,
    pub unavailable_commands: Vec<String>,
    pub can_validate: bool,
    pub can_preserve: bool,
    pub can_mutate: bool,
    pub renderer_available: bool,
    pub migration_unavailable: Error,
}

impl ComponentRegistry {
    pub fn capabilities(
        &self,
        envelope: &ComponentEnvelopeV1,
        renderer_available: bool,
    ) -> Result<ComponentCapabilities> {
        let definition = self.pinned_definition(envelope)?;
        let declared = definition.manifest["capabilities"]
            .as_array()
            .ok_or(Error::InvalidDefinition)?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| Error::InvalidDefinition.into())
            })
            .collect::<Result<_>>()?;
        let mut supported_commands = Vec::new();
        let mut unavailable_commands = Vec::new();
        for command in definition.manifest["commands"]
            .as_array()
            .ok_or(Error::InvalidDefinition)?
        {
            let name = command["runtime_command"]
                .as_str()
                .ok_or(Error::InvalidDefinition)?
                .to_owned();
            // A command is supported when the runtime implements its operation (ADR-0022 decision 5).
            if generic_command_is_implemented(&name) {
                supported_commands.push(name);
            } else {
                unavailable_commands.push(name);
            }
        }
        Ok(ComponentCapabilities {
            declared,
            can_validate: true,
            can_preserve: true,
            can_mutate: supported_commands.iter().any(|c| !c.starts_with("Create")),
            supported_commands,
            unavailable_commands,
            renderer_available,
            migration_unavailable: Error::MigrationUnavailable,
        })
    }
}

pub(crate) fn validate_value(
    value: &CanonicalValue,
    depth: usize,
    count: &mut usize,
) -> Result<()> {
    limit("component value depth", depth, 32)?;
    *count += 1;
    limit("component values", *count, 65_536)?;
    match value {
        CanonicalValue::Int(v) if *v < i64::MIN as i128 || *v > u64::MAX as i128 => {
            return Err(Error::InvalidEnvelope.into())
        }
        CanonicalValue::Bytes(v) => limit("component value bytes", v.len(), MAX_MANIFEST_BYTES)?,
        CanonicalValue::Text(v) => limit("component value text", v.len(), MAX_MANIFEST_BYTES)?,
        CanonicalValue::Array(values) => {
            for value in values {
                validate_value(value, depth + 1, count)?;
            }
        }
        CanonicalValue::Map(values) => {
            for (key, value) in values {
                validate_value(key, depth + 1, count)?;
                validate_value(value, depth + 1, count)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn json_to_cbor(value: &Json) -> Result<CborValue> {
    Ok(match value {
        Json::Null => CborValue::Null,
        Json::Bool(value) => CborValue::Bool(*value),
        Json::Number(value) => CborValue::Int(
            value
                .as_i64()
                .map(i128::from)
                .or_else(|| value.as_u64().map(i128::from))
                .ok_or(Error::InvalidDefinition)?,
        ),
        Json::String(value) => CborValue::Text(value.clone()),
        Json::Array(values) => {
            CborValue::Array(values.iter().map(json_to_cbor).collect::<Result<_>>()?)
        }
        Json::Object(values) => canonical_map(
            values
                .iter()
                .map(|(key, value)| Ok((CborValue::Text(key.clone()), json_to_cbor(value)?)))
                .collect::<Result<Vec<_>>>()?,
        )
        .map_err(super::codec_error)?,
    })
}

fn json_from_cbor(value: CborValue) -> Result<Json> {
    Ok(match value {
        CborValue::Null => Json::Null,
        CborValue::Bool(value) => Json::Bool(value),
        CborValue::Int(value) => {
            if value < 0 {
                Json::from(i64::try_from(value).map_err(|_| Error::InvalidDefinition)?)
            } else {
                Json::from(u64::try_from(value).map_err(|_| Error::InvalidDefinition)?)
            }
        }
        CborValue::Text(value) => Json::String(value),
        CborValue::Array(values) => Json::Array(
            values
                .into_iter()
                .map(json_from_cbor)
                .collect::<Result<_>>()?,
        ),
        CborValue::Map(values) => {
            let mut object = serde_json::Map::new();
            for (key, value) in values {
                let CborValue::Text(key) = key else {
                    return Err(Error::InvalidDefinition.into());
                };
                if object.insert(key, json_from_cbor(value)?).is_some() {
                    return Err(Error::InvalidDefinition.into());
                }
            }
            Json::Object(object)
        }
        _ => return Err(Error::InvalidDefinition.into()),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementLogEntry {
    pub operation_id: OperationId,
    pub component_id: ComponentId,
    pub action: PlacementAction,
}

/// The components that a placement action names: the parent of its slot target and its block
/// references (rule O1 of ADR-0022 decision 1). The runtime applies the rule to a
/// forged change, and snapshot admission applies it to a recorded placement.
pub fn placement_named_components(action: &PlacementAction) -> Vec<ComponentId> {
    let (target, before, after) = match action {
        PlacementAction::Attach {
            target,
            before,
            after,
        }
        | PlacementAction::Move {
            target,
            before,
            after,
        }
        | PlacementAction::Restore {
            target,
            before,
            after,
        } => (Some(target), Some(before), Some(after)),
        PlacementAction::Detach | PlacementAction::Tombstone => (None, None, None),
    };
    let mut named = Vec::new();
    if let Some(PlacementTarget::ComponentSlot { parent, .. }) = target {
        named.push(*parent);
    }
    for block_ref in [before, after].into_iter().flatten() {
        if let BlockRef::Component(component_id) = block_ref {
            named.push(*component_id);
        }
    }
    named
}

type AdmittedPlacement = (
    BTreeMap<ComponentId, ComponentLifecycleState>,
    Vec<PlacementDiagnostic>,
);

/// Whether a `PlacementAction` targets `PlacementTarget::ScopeRoot` (ADR-0027 SP2/SP4).
pub fn is_scope_root_placement_action(action: &PlacementAction) -> bool {
    matches!(
        action,
        PlacementAction::Attach {
            target: PlacementTarget::ScopeRoot,
            ..
        } | PlacementAction::Move {
            target: PlacementTarget::ScopeRoot,
            ..
        } | PlacementAction::Restore {
            target: PlacementTarget::ScopeRoot,
            ..
        }
    )
}

/// The components of a kernel as the placement reducer reads them: the 129 that created each,
/// its pinned definition (rule R-c), its immutable profile fields, and the effective scope policy.
struct KernelEnv<'a> {
    generic: &'a Layered<ComponentId, Arc<GenericComponent>>,
    registry: &'a ComponentRegistry,
    scope_policy: Option<&'a ScopePolicyV1>,
}

impl PlacementEnv for KernelEnv<'_> {
    fn component(&self, id: ComponentId) -> Result<Option<PlacedComponent<'_>>> {
        let Some(component) = self.generic.get(&id) else {
            return Ok(None);
        };
        let entry = self
            .registry
            .entries
            .get(&component.definition_hash)
            .ok_or(Error::UnsupportedComponentVersion)?;
        if entry.definition.key != component.definition {
            return Err(Error::UnsupportedComponentVersion.into());
        }
        Ok(Some(PlacedComponent {
            created_by: component.created_by,
            definition: &entry.definition,
        }))
    }

    fn scope_policy(&self) -> Option<&ScopePolicyV1> {
        self.scope_policy
    }

    fn immutable_field_value(&self, id: ComponentId, field: &str) -> Option<&CanonicalValue> {
        let component = self.generic.get(&id)?;
        let entry = self.registry.entries.get(&component.definition_hash)?;
        let is_immutable = matches!(
            entry.definition.fields().get(field).map(|spec| &spec.kind),
            Some(ComponentFieldKind::ProfileState {
                immutable: true,
                ..
            })
        );
        is_immutable
            .then(|| component.visible_value(field))
            .flatten()
    }
}

/// Pinned identity/extension data, scope policy, and explicit placement log of the Block Kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentKernelMetadata {
    registry: ComponentRegistry,
    /// Components of the generic profile (ADR-0022 decisions 2 to 4), keyed by ComponentId. Every
    /// store below is a base shared by `Arc` and a private layer (RM4.6 P3): a stage writes its layer,
    /// an install moves the layer into the base, and a dropped layer leaves the base as it was.
    generic: Layered<ComponentId, Arc<GenericComponent>>,
    /// The text policy and the owner creation of every owned text of a generic component
    /// (ADR-0022 decision 4 and rule O4).
    owned_texts: Layered<TextId, generic::OwnedTextBinding>,
    /// The root texts of the scope and the operation 36 that created each of them (ADR-0022
    /// decision 2.3, RT1). A text of a document is a root text or an owned text and nothing else.
    root_texts: Layered<TextId, OperationId>,
    /// Document scope policy entries admitted via operation 132 (ADR-0027).
    scope_policy: ScopePolicyState,
    admitted_placement: Option<AdmittedPlacement>,
    /// The placement log and its incremental reduction (RM4.6 P2).
    placement: Arc<placement::PlacementReducer>,
    /// The staged change that is open on this kernel, if one is (RM4.6 P3): the registry as it was
    /// and the operations of the entries that the reducer received. `None` outside a stage.
    window: Option<Window>,
}

/// What a stage that writes the kernel in place must remember to be undone (RM4.6 P3).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Window {
    registry: ComponentRegistry,
    scope_policy: ScopePolicyState,
    policy_effective_changed: bool,
    /// The entries inserted into the reducer since the stage began, oldest first.
    placed: Vec<OperationId>,
}

/// The entries that one transaction wrote over a kernel (RM4.6 P3), kept apart from the kernel so
/// that an open transaction holds no handle on the stores it reads: the layers of the three stores,
/// the registry when an operation 131 changed it, the scope policy when an operation 132 changed
/// it, and a private copy of the placement reducer when an operation 128 or 132 ran.
#[derive(Debug, Clone, Default)]
pub struct KernelLayers {
    generic: BTreeMap<ComponentId, Arc<GenericComponent>>,
    owned_texts: BTreeMap<TextId, generic::OwnedTextBinding>,
    root_texts: BTreeMap<TextId, OperationId>,
    registry: Option<ComponentRegistry>,
    scope_policy: Option<ScopePolicyState>,
    placement: Option<Arc<placement::PlacementReducer>>,
}

impl KernelLayers {
    /// Whether the transaction holds a private copy of the placement reducer.
    pub fn has_placement_fork(&self) -> bool {
        self.placement.is_some()
    }
}

/// What `mount` replaced, for `unmount` to put back.
#[must_use = "a mounted layer set must be unmounted"]
pub struct Mounted {
    base_registry: ComponentRegistry,
    base_scope_policy: Option<ScopePolicyState>,
    base_placement: Option<Arc<placement::PlacementReducer>>,
}

/// The allocations of one kernel, by address (see `ComponentKernelMetadata::sharing_probe`).
#[cfg(feature = "clone-instrumentation")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelSharing {
    pub generic_spine: usize,
    pub generic_entries: BTreeMap<ComponentId, usize>,
    pub owned_texts: usize,
    pub root_texts: usize,
    pub placement: usize,
    pub registry_entries: BTreeMap<[u8; 32], usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentState {
    pub(crate) components: BTreeMap<ComponentId, ComponentEnvelopeV1>,
    pub(crate) root_owned_resources: BTreeSet<ResourceIdentity>,
    pub(crate) owners: BTreeMap<ResourceIdentity, ResourceOwner>,
    pub(crate) lifecycles: BTreeMap<ComponentId, ComponentLifecycleState>,
    pub(crate) slot_children: BTreeMap<PlacementTarget, Vec<ComponentId>>,
    pub(crate) placement_diagnostics: Vec<PlacementDiagnostic>,
}

impl ComponentState {
    pub fn components(&self) -> &BTreeMap<ComponentId, ComponentEnvelopeV1> {
        &self.components
    }
    pub fn root_owned_resources(&self) -> &BTreeSet<ResourceIdentity> {
        &self.root_owned_resources
    }
    pub fn owner(&self, resource: ResourceIdentity) -> Option<&ResourceOwner> {
        self.owners.get(&resource)
    }
    pub fn lifecycle(&self, component_id: ComponentId) -> Option<&ComponentLifecycleState> {
        self.lifecycles.get(&component_id)
    }
    pub fn lifecycles(&self) -> &BTreeMap<ComponentId, ComponentLifecycleState> {
        &self.lifecycles
    }
    /// The components in state `Attached` or `Detached` (live), and the components in state
    /// `Tombstoned`, as the two budgets of ADR-0022 decision 8.5 count them.
    pub fn lifecycle_counts(&self) -> (usize, usize) {
        lifecycle_counts_of(self.lifecycles.values())
    }
    pub fn slot_children(&self, target: &PlacementTarget) -> &[ComponentId] {
        self.slot_children
            .get(target)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
    pub fn all_slot_children(&self) -> &BTreeMap<PlacementTarget, Vec<ComponentId>> {
        &self.slot_children
    }
    pub fn placement_diagnostics(&self) -> &[PlacementDiagnostic] {
        &self.placement_diagnostics
    }
    /// The derived resolution of a reference field (SPEC-003 section 5): `inaccessible` when the
    /// target scope differs from the component's scope, `missing_loadable` when the target is
    /// absent, `tombstoned` when it is tombstoned, `invalid_type` when its definition is not a
    /// target definition of the field, and `resolved` otherwise.
    pub fn resolve_reference(
        &self,
        registry: &ComponentRegistry,
        component_id: ComponentId,
        field: &str,
    ) -> Option<ReferenceResolutionState> {
        let envelope = self.components.get(&component_id)?;
        let reference = envelope.references.get(field)?;
        if reference.target_scope != envelope.state_scope_id {
            return Some(ReferenceResolutionState::Inaccessible);
        }
        let Some(target) = self.components.get(&reference.target_component) else {
            return Some(ReferenceResolutionState::MissingLoadable);
        };
        if matches!(
            self.lifecycles.get(&reference.target_component),
            Some(ComponentLifecycleState::Tombstoned)
        ) {
            return Some(ReferenceResolutionState::Tombstoned);
        }
        let declared = registry
            .entries
            .get(&envelope.definition_hash)
            .and_then(|entry| entry.definition.fields().get(field))
            .and_then(|spec| match &spec.kind {
                ComponentFieldKind::Reference { targets, .. } => Some(targets),
                _ => None,
            });
        if declared.is_some_and(|targets| !targets.contains(&target.definition)) {
            return Some(ReferenceResolutionState::InvalidType);
        }
        Some(ReferenceResolutionState::Resolved)
    }
}

impl Default for ComponentKernelMetadata {
    fn default() -> Self {
        Self::new(ComponentRegistry::official())
    }
}

impl ComponentKernelMetadata {
    pub fn new(registry: ComponentRegistry) -> Self {
        Self {
            registry,
            generic: Layered::default(),
            owned_texts: Layered::default(),
            root_texts: Layered::default(),
            scope_policy: ScopePolicyState::new(),
            admitted_placement: None,
            placement: Arc::new(placement::PlacementReducer::new()),
            window: None,
        }
    }

    pub fn registry(&self) -> &ComponentRegistry {
        &self.registry
    }

    /// The canonical document scope-policy state (ADR-0027).
    pub fn scope_policy(&self) -> &ScopePolicyState {
        &self.scope_policy
    }

    /// The effective document scope policy (`entries[0]`), if any (ADR-0027).
    pub fn effective_scope_policy(&self) -> Option<&ScopePolicyV1> {
        self.scope_policy.effective()
    }

    /// Applies operation 132 (`Operation::ScopePolicySet`) using pure causal-past genesis
    /// admission (ADR-0027 SP1–SP3). When a concurrent operation 132 establishes a new effective
    /// policy (smaller `OperationId`) while placements are already present, re-reduces the
    /// placement reducer deterministically so every delivery permutation converges bit-for-bit.
    pub fn set_scope_policy<C: CausalContext>(
        &mut self,
        operation_id: OperationId,
        policy: ScopePolicyV1,
        causal: &C,
    ) -> Result<bool> {
        policy.validate()?;
        if !policy.is_canonical_order() {
            return Err(collab_types::CollabError::Structural(
                "scope-policy-v1 lists must be in strictly ascending canonical order".into(),
            ));
        }
        // ADR-0027 SP2: no prior op 132 may exist in the causal past (or earlier in same change).
        if self
            .scope_policy
            .entries
            .iter()
            .any(|entry| causal.operation_happens_before(entry.operation_id, operation_id))
        {
            return Err(collab_types::CollabError::Structural(
                "operation 132 refused: prior operation 132 exists in causal past (ADR-0027 SP2)"
                    .into(),
            ));
        }
        // ADR-0027 SP2: no ScopeRoot placement (128 targeting [0]) may exist in the causal past.
        if self.placement.log().values().any(|entry| {
            is_scope_root_placement_action(&entry.action)
                && causal.operation_happens_before(entry.operation_id, operation_id)
        }) {
            return Err(collab_types::CollabError::Structural(
                "operation 132 refused: ScopeRoot placement exists in causal past (ADR-0027 SP2)"
                    .into(),
            ));
        }
        let previous_effective_op = self
            .scope_policy
            .effective_entry()
            .map(|entry| entry.operation_id);
        self.scope_policy.insert(operation_id, policy)?;
        let new_effective_op = self
            .scope_policy
            .effective_entry()
            .map(|entry| entry.operation_id);
        let effective_changed = previous_effective_op != new_effective_op;
        if effective_changed && self.placement.is_reduced() && !self.placement.log().is_empty() {
            let Self {
                registry,
                generic,
                scope_policy,
                placement,
                window,
                ..
            } = self;
            if let Some(window) = window {
                window.policy_effective_changed = true;
            }
            let env = KernelEnv {
                generic,
                registry,
                scope_policy: scope_policy.effective(),
            };
            let mut precedes =
                |a: OperationId, b: OperationId| Ok(causal.operation_happens_before(a, b));
            Arc::make_mut(placement).rereduce(&env, &mut precedes)?;
        }
        Ok(effective_changed)
    }

    /// The placement diagnostics of the maintained reduction, or `None` when not reduced.
    pub fn placement_diagnostics(&self) -> Option<&[PlacementDiagnostic]> {
        self.placement
            .is_reduced()
            .then(|| self.placement.diagnostics())
    }

    /// Returns `(owner_component_id, field_name)` if `text_id` is an owned RText of a component.
    pub fn owned_text_field(&self, text_id: TextId) -> Option<(ComponentId, String)> {
        let owner_id = self.owned_text_owner(text_id)?;
        let component = self.generic.get(&owner_id)?;
        let field = component
            .owned_resources()
            .iter()
            .find_map(|(name, &tid)| (tid == text_id).then(|| name.clone()))?;
        Some((owner_id, field))
    }

    /// Applies operation 131 (rules R-f, R-p, R-h, R-e). The registry changes only when every
    /// definition of the operation is admitted.
    pub fn append_registry_definitions<C: CausalContext>(
        &mut self,
        definitions: &[CanonicalValue],
        operation: OperationId,
        causal: &C,
    ) -> Result<()> {
        self.registry = self
            .registry
            .with_appended(definitions, operation, causal)?;
        Ok(())
    }

    /// Records an entry without reducing it, for a kernel that is assembled from raw records (the
    /// conformance batch oracle, unit tests). The reduction is then built on demand from the
    /// causal relation of the reader; a kernel that the runtime holds uses `insert_placement`.
    pub fn record_placement(&mut self, entry: PlacementLogEntry) {
        Arc::make_mut(&mut self.placement).record_raw(entry);
    }

    /// Inserts one operation 128 into the maintained reduction (ADR-0022 decision 8.6): finds its
    /// position among the entries held, undoes the suffix after it, applies it, and redoes the
    /// suffix. The entry must arrive after its causal predecessors, which the runtime guarantees
    /// (a change applies only after its dependencies), and every component that it names must
    /// have its 129 in its causal past (rule O1). A kernel built from raw records has no
    /// reduction to maintain and is refused.
    pub fn insert_placement<C: CausalContext>(
        &mut self,
        entry: PlacementLogEntry,
        causal: &C,
    ) -> Result<InsertReport> {
        if !self.placement.is_reduced() {
            return Err(Error::InvalidPlacement.into());
        }
        let operation_id = entry.operation_id;
        let Self {
            registry,
            generic,
            scope_policy,
            placement,
            window,
            ..
        } = self;
        let env = KernelEnv {
            generic,
            registry,
            scope_policy: scope_policy.effective(),
        };
        let mut precedes =
            |a: OperationId, b: OperationId| Ok(causal.operation_happens_before(a, b));
        let report = Arc::make_mut(placement).insert(entry, &env, &mut precedes)?;
        // The entry is in the reducer, so a stage that fails later removes it again.
        if let Some(window) = window {
            window.placed.push(operation_id);
        }
        Ok(report)
    }

    /// Removes one entry from the maintained reduction (the rollback of a failed command).
    pub fn remove_placement<C: CausalContext>(
        &mut self,
        operation_id: &OperationId,
        causal: &C,
    ) -> Result<()> {
        if !self.placement.is_reduced() {
            return Err(Error::InvalidPlacement.into());
        }
        let Self {
            registry,
            generic,
            scope_policy,
            placement,
            ..
        } = self;
        let env = KernelEnv {
            generic,
            registry,
            scope_policy: scope_policy.effective(),
        };
        let mut precedes =
            |a: OperationId, b: OperationId| Ok(causal.operation_happens_before(a, b));
        Arc::make_mut(placement)
            .remove(*operation_id, &env, &mut precedes)
            .map(|_| ())
    }

    /// The entries of the placement log, keyed by OperationId (the canonical order).
    pub fn explicit_placement_log(&self) -> &BTreeMap<OperationId, Arc<PlacementLogEntry>> {
        self.placement.log()
    }

    pub fn explicit_placement_operation_ids(&self) -> impl Iterator<Item = OperationId> + '_ {
        self.placement.log().keys().copied()
    }

    /// Whether the kernel holds the reduction of its log (every kernel of a runtime or a validated
    /// snapshot does).
    pub fn placement_is_reduced(&self) -> bool {
        self.placement.is_reduced()
    }

    /// The live and the tombstoned components that the kernel holds, exact and O(1) from the
    /// maintained reduction (ADR-0022 decision 8.5): a component with no placement state is
    /// Detached and live, and a tombstoned component is one that an accepted Tombstone took.
    /// `None` for a kernel that holds no reduction.
    pub fn lifecycle_counts(&self) -> Option<(usize, usize)> {
        self.placement.is_reduced().then(|| {
            let tombstoned = self.placement.tombstoned_len();
            (self.generic.len().saturating_sub(tombstoned), tombstoned)
        })
    }

    /// The definitions of the effective registry, as the definition budget counts them.
    pub fn definition_count(&self) -> usize {
        self.registry.entries.len()
    }

    /// Derives the resolution state of a reference field directly from the live kernel stores
    /// without materializing or cloning a full `ComponentState`.
    pub fn resolve_reference(
        &self,
        scope_id: ScopeId,
        component_id: ComponentId,
        field: &str,
    ) -> Option<ReferenceResolutionState> {
        let component = self.generic.get(&component_id)?;
        let reference = component.references().get(field)?;
        if reference.target_scope != scope_id {
            return Some(ReferenceResolutionState::Inaccessible);
        }
        let Some(target) = self.generic.get(&reference.target_component) else {
            return Some(ReferenceResolutionState::MissingLoadable);
        };
        if matches!(
            self.placement_lifecycle(reference.target_component),
            Some(ComponentLifecycleState::Tombstoned)
        ) {
            return Some(ReferenceResolutionState::Tombstoned);
        }
        let declared = self
            .registry
            .entries
            .get(&component.definition_hash())
            .and_then(|entry| entry.definition.fields().get(field))
            .and_then(|spec| match &spec.kind {
                ComponentFieldKind::Reference { targets, .. } => Some(targets),
                _ => None,
            });
        if declared.is_some_and(|targets| !targets.contains(target.definition())) {
            return Some(ReferenceResolutionState::InvalidType);
        }
        Some(ReferenceResolutionState::Resolved)
    }

    /// The lifecycle of a component in the maintained reduction, or `None` for a kernel that holds
    /// no reduction.
    pub fn placement_lifecycle(
        &self,
        component_id: ComponentId,
    ) -> Option<ComponentLifecycleState> {
        self.placement
            .is_reduced()
            .then(|| self.placement.lifecycle(component_id))
    }

    /// The children of a slot in the maintained reduction.
    pub fn placement_children(&self, target: &PlacementTarget) -> Option<&[ComponentId]> {
        self.placement
            .is_reduced()
            .then(|| self.placement.children(target))
    }

    /// Number of children attached in `target` in the maintained reduction. O(1).
    pub fn placement_children_len(&self, target: &PlacementTarget) -> Option<usize> {
        self.placement
            .is_reduced()
            .then(|| self.placement.children_len(target))
    }

    /// 0-based sibling index of `component_id` inside `target`, or `None` if unreduced or absent.
    /// O(log n).
    pub fn placement_child_index(
        &self,
        target: &PlacementTarget,
        component_id: ComponentId,
    ) -> Option<usize> {
        self.placement
            .is_reduced()
            .then(|| self.placement.child_index(target, component_id))
            .flatten()
    }

    /// The child at 0-based `index` inside `target`, or `None` if unreduced or out of bounds.
    /// O(log n).
    pub fn placement_child_at(
        &self,
        target: &PlacementTarget,
        index: usize,
    ) -> Option<ComponentId> {
        self.placement
            .is_reduced()
            .then(|| self.placement.child_at(target, index))
            .flatten()
    }

    /// Whether `component_id` is currently attached inside `target` in the maintained reduction.
    /// O(1).
    pub fn placement_attached_in(
        &self,
        component_id: ComponentId,
        target: &PlacementTarget,
    ) -> Option<bool> {
        self.placement
            .is_reduced()
            .then(|| self.placement.attached_in(component_id, target))
    }

    /// Iterates over the children of `target` in exact sibling order without materializing a
    /// contiguous slice cache. Yields nothing if the reducer is unreduced or the slot is empty.
    pub fn placement_children_iter(
        &self,
        target: &PlacementTarget,
    ) -> impl Iterator<Item = ComponentId> + '_ {
        if self.placement.is_reduced() {
            self.placement.children_iter(target)
        } else {
            slot_children::SlotChildrenIter::empty()
        }
    }

    /// Materializes the children of `target` into a fresh `Vec<ComponentId>` in exact sibling
    /// order without populating the slot's lazy slice cache.
    pub fn placement_children_vec(&self, target: &PlacementTarget) -> Option<Vec<ComponentId>> {
        self.placement
            .is_reduced()
            .then(|| self.placement.children_vec(target))
    }

    /// The slots of `parent` that have an entry in the maintained reduction, in slot-name order,
    /// or `None` for a kernel that holds no reduction.
    pub fn placement_slots_of(&self, parent: ComponentId) -> Option<Vec<PlacementTarget>> {
        self.placement
            .is_reduced()
            .then(|| self.placement.slots_of(parent))
    }

    /// Why an entry that followed every entry held would be skipped, or `None` when it would
    /// apply. Runs the read-only validation of the reducer directly against the current state with
    /// zero state clones, even when another owner (e.g. a snapshot handle) shares the reducer.
    pub fn placement_would_skip(
        &self,
        component_id: ComponentId,
        action: &PlacementAction,
    ) -> Result<Option<PlacementConflictReason>> {
        if !self.placement.is_reduced() {
            return Err(Error::InvalidPlacement.into());
        }
        let env = KernelEnv {
            generic: &self.generic,
            registry: &self.registry,
            scope_policy: self.scope_policy.effective(),
        };
        let mut precedes = |_: OperationId, _: OperationId| Ok(true);
        self.placement
            .would_skip(component_id, action, &env, &mut precedes)
    }

    // ---- staged changes (RM4.6 P3, BK5) ----------------------------------------------------------

    /// Opens a stage that writes this kernel in place: its writes land in the layers of the stores
    /// and in the reducer, and `commit_window` keeps them or `abort_window` undoes them. A stage is
    /// one commit, undo, remote apply, or silent batch. The registry is remembered (two handle
    /// copies) and the entries that the reducer receives are recorded.
    pub fn begin_window(&mut self) {
        debug_assert!(
            self.window.is_none(),
            "a stage is already open on this kernel"
        );
        debug_assert!(self.layers_are_flat(), "a stage starts from flat stores");
        self.window = Some(Window {
            registry: self.registry.clone(),
            scope_policy: self.scope_policy.clone(),
            policy_effective_changed: false,
            placed: Vec::new(),
        });
    }

    /// Keeps the writes of the open stage: the layers move into the bases of the stores, in place
    /// while a base has one owner, and the reducer already holds its entries.
    pub fn commit_window(&mut self) {
        self.window = None;
        self.flatten_layers();
    }

    /// Moves every layer of the kernel into its base. A kernel that is built by writing it directly
    /// (a rebuild replays the accepted history into a fresh kernel) holds its writes in the layers,
    /// and this puts them in the bases, where a stage expects to find them.
    pub fn flatten_layers(&mut self) {
        self.generic.flatten();
        self.owned_texts.flatten();
        self.root_texts.flatten();
    }

    /// Whether the kernel holds no unflattened write: the state a stage starts from.
    pub fn layers_are_flat(&self) -> bool {
        self.generic.layer_is_empty()
            && self.owned_texts.layer_is_empty()
            && self.root_texts.layer_is_empty()
    }

    /// Undoes the open stage: the entries that the reducer received are removed through the reducer,
    /// newest first (`causal` is the relation they were inserted under), then the registry returns
    /// to what it was and the layers are dropped. The stores are exactly as they were before the
    /// stage began.
    pub fn abort_window<C: CausalContext>(&mut self, causal: &C) -> Result<()> {
        self.abort_placement_delta();
        let Some(window) = self.window.take() else {
            return Ok(());
        };
        self.scope_policy = window.scope_policy;
        let mut result = Ok(());
        if !window.placed.is_empty() || window.policy_effective_changed {
            let Self {
                registry,
                generic,
                scope_policy,
                placement,
                ..
            } = self;
            let env = KernelEnv {
                generic,
                registry,
                scope_policy: scope_policy.effective(),
            };
            let mut precedes =
                |a: OperationId, b: OperationId| Ok(causal.operation_happens_before(a, b));
            let reducer = Arc::make_mut(placement);
            for operation in window.placed.iter().rev() {
                if let Err(error) = reducer.remove(*operation, &env, &mut precedes) {
                    result = Err(error);
                    break;
                }
            }
            if result.is_ok() && window.policy_effective_changed {
                if let Err(error) = reducer.rereduce(&env, &mut precedes) {
                    result = Err(error);
                }
            }
        }
        self.registry = window.registry;
        self.generic.clear_layer();
        self.owned_texts.clear_layer();
        self.root_texts.clear_layer();
        result
    }

    /// Gives `layers` a private copy of the placement reducer, once. A transaction that places
    /// entries calls this before its first operation 128: the dry run needs its own reducer because
    /// reads outside the transaction must not see its entries. This is the one deep clone of a store
    /// that a transaction makes, and it is counted.
    pub fn fork_placement(&self, layers: &mut KernelLayers) {
        if layers.placement.is_none() {
            layers.placement = Some(Arc::new(placement::PlacementReducer::clone(
                &self.placement,
            )));
        }
    }

    /// Mounts the layers of an open transaction on this kernel: its writes, its registry, and its
    /// reducer replace the base ones until `unmount`. An O(1) exchange; no store is copied.
    pub fn mount(&mut self, layers: &mut KernelLayers) -> Mounted {
        debug_assert!(self.layers_are_flat(), "a mount starts from flat stores");
        self.generic.swap_layer(&mut layers.generic);
        self.owned_texts.swap_layer(&mut layers.owned_texts);
        self.root_texts.swap_layer(&mut layers.root_texts);
        let base_registry = self.registry.clone();
        if let Some(registry) = layers.registry.take() {
            self.registry = registry;
        }
        let base_scope_policy = layers
            .scope_policy
            .take()
            .map(|staged| std::mem::replace(&mut self.scope_policy, staged))
            .or_else(|| Some(self.scope_policy.clone()));
        let base_placement = layers
            .placement
            .take()
            .map(|fork| std::mem::replace(&mut self.placement, fork));
        Mounted {
            base_registry,
            base_scope_policy,
            base_placement,
        }
    }

    /// Takes the layers back out of the kernel after the operation that `mount` made room for.
    pub fn unmount(&mut self, layers: &mut KernelLayers, mounted: Mounted) {
        self.generic.swap_layer(&mut layers.generic);
        self.owned_texts.swap_layer(&mut layers.owned_texts);
        self.root_texts.swap_layer(&mut layers.root_texts);
        if !self.registry.same_allocation(&mounted.base_registry) {
            layers.registry = Some(std::mem::replace(&mut self.registry, mounted.base_registry));
        }
        if let Some(base_policy) = mounted.base_scope_policy {
            if self.scope_policy != base_policy {
                layers.scope_policy = Some(std::mem::replace(&mut self.scope_policy, base_policy));
            }
        }
        if let Some(base) = mounted.base_placement {
            layers.placement = Some(std::mem::replace(&mut self.placement, base));
        }
    }

    /// Installs what a transaction wrote (its commit): the layers move into the bases of the stores,
    /// the registry, scope policy, and reducer replace the base ones when the transaction changed them.
    pub fn absorb(&mut self, layers: KernelLayers) {
        self.generic.absorb(layers.generic);
        self.owned_texts.absorb(layers.owned_texts);
        self.root_texts.absorb(layers.root_texts);
        if let Some(registry) = layers.registry {
            self.registry = registry;
        }
        if let Some(scope_policy) = layers.scope_policy {
            self.scope_policy = scope_policy;
        }
        if let Some(placement) = layers.placement {
            self.placement = placement;
        }
    }

    /// The component that owns `text_id`, if it is the owned text of a generic component: derived
    /// from the operation 129 that created the owner (rule I1), so no store is scanned.
    pub fn owned_text_owner(&self, text_id: TextId) -> Option<ComponentId> {
        let binding = self.owned_texts.get(&text_id)?;
        collab_history::component_id_for_create(binding.created_by).ok()
    }

    /// Starts recording the components and slots that the next placement inserts touch.
    pub fn begin_placement_delta(&mut self) {
        Arc::make_mut(&mut self.placement).begin_delta();
    }

    /// Discards any active placement delta tracker without computing a delta.
    pub fn abort_placement_delta(&mut self) {
        if self.placement.has_active_delta() {
            Arc::make_mut(&mut self.placement).abort_delta();
        }
    }

    /// Stops recording and returns what the inserts touched, with the state before and after
    /// (ADR-0022 rule P-I).
    pub fn take_placement_delta(&mut self) -> PlacementDelta {
        Arc::make_mut(&mut self.placement).take_delta()
    }

    /// The allocations that this kernel shares with the kernels it was cloned from (test support of
    /// RM4.6 P3, feature `clone-instrumentation`): the address of every store and of every entry.
    /// Two probes that hold an address in common share that allocation.
    #[cfg(feature = "clone-instrumentation")]
    pub fn sharing_probe(&self) -> KernelSharing {
        KernelSharing {
            generic_spine: Arc::as_ptr(self.generic.base_handle()) as usize,
            generic_entries: self
                .generic
                .iter()
                .map(|(id, entry)| (*id, Arc::as_ptr(entry) as usize))
                .collect(),
            owned_texts: Arc::as_ptr(self.owned_texts.base_handle()) as usize,
            root_texts: Arc::as_ptr(self.root_texts.base_handle()) as usize,
            placement: Arc::as_ptr(&self.placement) as usize,
            registry_entries: self
                .registry
                .entries
                .iter()
                .map(|(hash, entry)| (*hash, Arc::as_ptr(entry) as usize))
                .collect(),
        }
    }

    pub(crate) fn for_runtime(mut self) -> Self {
        self.admitted_placement = None;
        // A runtime stages its changes over flat stores (RM4.6 P3).
        self.flatten_layers();
        self
    }

    pub fn derive_state_from_graph(
        &self,
        scope: ScopeId,
        graph: &collab_history::ChangeGraph,
        refs: super::SnapshotMaterializedRefs<'_>,
    ) -> Result<ComponentState> {
        // The graph already holds the per-change version vectors of its accepted and compacted
        // changes, so no vector is built and no dependency set is copied (ADR-0022 decision 8.6).
        crate::instrumentation::count(crate::instrumentation::Counter::CausalStructureBuilds);
        let actor_clock = graph.actor_clock_index();
        let causality = StateCausality::from_graph(graph, &actor_clock);
        let (state, _) =
            self.state_with_causal_inner(scope, refs, &causality, false, false, false)?;
        // Rules O1 and O1a on the derivation (ADR-0022 decisions 1 and 2.3): the apply path
        // enforces them operation by operation, and a derivation from the graph holds a kernel
        // that was assembled to the same rules to them as well. An operation that the graph does
        // not hold is the local change in flight, which follows every accepted change.
        self.check_creation_precedes_uses(&causality)?;
        self.check_text_creation_precedes_uses(&causality, refs.texts)?;
        self.check_comment_threads(&causality, refs.comments, false)?;
        Ok(state)
    }

    /// The component state of a snapshot's kernel against its own actor clock. The maintained
    /// reduction is used when the kernel holds one.
    pub(crate) fn state_with_causal(
        &self,
        scope: ScopeId,
        refs: super::SnapshotMaterializedRefs<'_>,
        actor_clock: Option<&BTreeMap<(ActorId, u64), ChangeId>>,
        actor_dependencies: Option<&BTreeMap<ChangeId, BTreeSet<ChangeId>>>,
    ) -> Result<ComponentState> {
        self.state_with_causal_inner(
            scope,
            refs,
            &StateCausality::from_maps(actor_clock, actor_dependencies),
            true,
            false,
            false,
        )
        .map(|(state, _)| state)
    }

    /// Like `state_with_causal`, but the placement reduction is built again from the log with the
    /// snapshot's own causal relation, and a maintained reduction must equal it (admission by the
    /// in-memory validation).
    pub(crate) fn validated_state_with_causal(
        &self,
        scope: ScopeId,
        refs: super::SnapshotMaterializedRefs<'_>,
        actor_clock: Option<&BTreeMap<(ActorId, u64), ChangeId>>,
        actor_dependencies: Option<&BTreeMap<ChangeId, BTreeSet<ChangeId>>>,
    ) -> Result<ComponentState> {
        self.state_with_causal_inner(
            scope,
            refs,
            &StateCausality::from_maps(actor_clock, actor_dependencies),
            true,
            false,
            true,
        )
        .map(|(state, _)| state)
    }

    /// Builds and installs the placement reduction of a kernel that holds only raw records, from
    /// the causal relation of its snapshot. A kernel that holds one is unchanged.
    pub(crate) fn install_placement(
        &mut self,
        actor_clock: &BTreeMap<(ActorId, u64), ChangeId>,
        actor_dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    ) -> Result<()> {
        if self.placement.is_reduced() {
            return Ok(());
        }
        let causality = StateCausality::from_maps(Some(actor_clock), Some(actor_dependencies));
        let built = self.build_placement(&causality, true)?;
        self.placement = Arc::new(built);
        Ok(())
    }

    /// Checks every register of every generic component against the causal relation of a decoded
    /// snapshot: each candidate is covered by the clock, and the candidates of one register are
    /// pairwise concurrent (ADR-0022 rule R1). The decode of a snapshot runs this after the
    /// wrapper has validated its actor clock, so a malformed clock reports the wrapper class and
    /// the register rules never read an unvalidated causal structure. It also checks the comment
    /// threads against the same relation.
    pub(crate) fn check_registers_against_clock(
        &self,
        actor_clock: &BTreeMap<(ActorId, u64), ChangeId>,
        actor_dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>,
        texts: &BTreeMap<TextId, crate::TextEntry>,
        comments: &BTreeMap<collab_types::CommentId, crate::CommentEntry>,
    ) -> Result<()> {
        let causality = StateCausality::from_maps(Some(actor_clock), Some(actor_dependencies));
        self.check_generic_registers(&causality, true)?;
        // Rule O1 at admission: the registers and the placement log only name creations that
        // precede them.
        self.check_creation_precedes_uses(&causality)?;
        // The text policy of an owned text: a plain text holds no formatting mark and no inline
        // atom (ADR-0024 decision 1, rule I4).
        self.check_text_policies(texts)?;
        // Rule O1a for texts (ADR-0022 decision 2.3): every run and mark of a text happens after
        // the creator of the text.
        self.check_text_creation_precedes_uses(&causality, texts)?;
        // The causal rules of comment threads (ADR-0024 rules K5 and K7, ADR-0022 rule O1a).
        self.check_comment_threads(&causality, comments, true)?;
        // ADR-0027 SP4: scope-policy entries are covered by the clock, pairwise concurrent, and
        // never causally preceded by a ScopeRoot placement.
        self.check_scope_policy_against_causality(&causality)
    }

    fn check_scope_policy_against_causality(&self, causality: &StateCausality<'_>) -> Result<()> {
        if self.scope_policy.is_empty() {
            return Ok(());
        }
        let Some(clock) = causality.clock else {
            return Ok(());
        };
        let op_identity = || collab_types::CollabError::InvalidSnapshot {
            invariant: collab_types::SnapshotInvariant::OperationIdentity,
        };
        for entry in &self.scope_policy.entries {
            if !clock.contains_key(&(
                entry.operation_id.actor_id,
                entry.operation_id.actor_sequence,
            )) {
                return Err(op_identity());
            }
        }
        for i in 0..self.scope_policy.entries.len() {
            let left = self.scope_policy.entries[i].operation_id;
            for right_entry in &self.scope_policy.entries[i + 1..] {
                let right = right_entry.operation_id;
                if causality.operation_happens_before(left, right)?
                    || causality.operation_happens_before(right, left)?
                {
                    return Err(op_identity());
                }
            }
        }
        for placement in self.placement.log().values() {
            if !is_scope_root_placement_action(&placement.action) {
                continue;
            }
            for entry in &self.scope_policy.entries {
                if causality.operation_happens_before(placement.operation_id, entry.operation_id)? {
                    return Err(op_identity());
                }
            }
        }
        Ok(())
    }

    /// The placement reduction of the log: built from the raw records in a linear extension of
    /// causality (RM4.6 P2). The entries must name components that the kernel holds, must not be
    /// the creation of the component they place, and (when the clock is required) must be covered
    /// by the clock, as `InvalidPlacement`.
    fn build_placement(
        &self,
        causality: &StateCausality<'_>,
        require_clock_coverage: bool,
    ) -> Result<placement::PlacementReducer> {
        for entry in self.placement.log().values() {
            let Some(component) = self.generic.get(&entry.component_id) else {
                return Err(Error::InvalidPlacement.into());
            };
            if entry.operation_id == component.created_by {
                return Err(Error::InvalidPlacement.into());
            }
            if require_clock_coverage {
                if let Some(clock) = causality.clock {
                    if !clock.contains_key(&(
                        entry.operation_id.actor_id,
                        entry.operation_id.actor_sequence,
                    )) {
                        return Err(Error::InvalidPlacement.into());
                    }
                }
            }
        }
        let mut built = placement::PlacementReducer::from_raw(self.placement.log().clone());
        if self.placement.len() == 0 {
            return Ok(built);
        }
        let env = KernelEnv {
            generic: &self.generic,
            registry: &self.registry,
            scope_policy: self.scope_policy.effective(),
        };
        let mut rank = |operation: OperationId| causality.rank(operation);
        let mut precedes =
            |a: OperationId, b: OperationId| causality.operation_happens_before(a, b);
        built.build(&env, &mut rank, &mut precedes)?;
        Ok(built)
    }

    /// The component state, and the reduction when this call built one (`None` when it read the
    /// maintained one). `recompute` builds the reduction from the log even when one is held, and
    /// requires the held one to equal it.
    fn state_with_causal_inner(
        &self,
        scope: ScopeId,
        refs: super::SnapshotMaterializedRefs<'_>,
        causality: &StateCausality<'_>,
        require_clock_coverage: bool,
        defer_register_checks: bool,
        recompute: bool,
    ) -> Result<(ComponentState, Option<placement::PlacementReducer>)> {
        crate::instrumentation::count(crate::instrumentation::Counter::StateDerivations);
        // The count budgets are admission rules (ADR-0022 decision 8.5, rule B-4): they bind a
        // snapshot that is validated or decoded, never the encoding of a state that a replicated
        // change took past a budget (rule B-1), and never a read of it. A kernel that holds the
        // maintained reduction answers in O(1) before anything is derived; any other kernel is
        // counted from the reduction below.
        let counted_at_the_top = if recompute {
            self.lifecycle_counts()
        } else {
            None
        };
        if let Some((live, tombstoned)) = counted_at_the_top {
            check_lifecycle_budget(live, tombstoned)?;
        }
        let mut components = BTreeMap::new();
        for component in self.generic.values() {
            let envelope = ComponentEnvelopeV1 {
                component_id: component.component_id,
                definition: component.definition.clone(),
                state_scope_id: component.state_scope_id,
                created_by: component.created_by,
                definition_hash: component.definition_hash,
                durable_state: Self::generic_durable_state(component),
                owned_resources: component
                    .owned_resources
                    .iter()
                    .map(|(field, text)| (field.clone(), ResourceIdentity::Text(*text)))
                    .collect(),
                references: component.references.clone(),
                extensions: component.extensions.clone(),
            };
            if envelope.state_scope_id != scope
                || components
                    .insert(component.component_id, envelope)
                    .is_some()
            {
                return Err(Error::InvalidEnvelope.into());
            }
        }
        if !defer_register_checks {
            self.check_generic_registers(causality, require_clock_coverage)?;
        }
        let resources: BTreeSet<_> = refs
            .texts
            .keys()
            .copied()
            .map(ResourceIdentity::Text)
            .collect();
        let mut owners = BTreeMap::new();
        for envelope in components.values() {
            let definition = self.registry.pinned_definition(envelope)?;
            for (field, resource) in &envelope.owned_resources {
                if !resources.contains(resource)
                    || owners
                        .insert(
                            *resource,
                            ResourceOwner::ComponentField(envelope.component_id, field.clone()),
                        )
                        .is_some()
                {
                    return Err(Error::OwnershipConflict.into());
                }
            }
            for (field, reference) in &envelope.references {
                let allowed = match definition.fields().get(field).map(|spec| &spec.kind) {
                    Some(ComponentFieldKind::Reference {
                        targets,
                        integrity: ReferenceIntegrity::StrongLocal,
                        ..
                    }) => targets.clone(),
                    // SPEC-003 section 5: a soft_loadable reference admits any target identifier
                    // in the same scope; its resolution is derived, not validated here.
                    Some(ComponentFieldKind::Reference {
                        integrity: ReferenceIntegrity::SoftLoadable,
                        ..
                    }) => {
                        if reference.target_scope != scope {
                            return Err(Error::InvalidComponentReference.into());
                        }
                        continue;
                    }
                    // A reference under a name that is not a reference field is refused earlier, at
                    // the decode of the component; it is refused here as well.
                    Some(_) | None => return Err(Error::InvalidComponentReference.into()),
                };
                let target = components
                    .get(&reference.target_component)
                    .ok_or(Error::InvalidComponentReference)?;
                if reference.target_scope != scope || !allowed.contains(&target.definition) {
                    return Err(Error::InvalidComponentReference.into());
                }
            }
        }
        // Roots are recorded state (RT1): the texts of the scope are exactly the root texts that an
        // operation 36 created and the owned texts of the components, an exact partition. A text
        // without an owner, an owner without a text, and a text with two owners are refused.
        let root_owned_resources: BTreeSet<_> = self
            .root_texts
            .keys()
            .copied()
            .map(ResourceIdentity::Text)
            .collect();
        if root_owned_resources
            .iter()
            .any(|resource| owners.contains_key(resource))
            || owners.len() + root_owned_resources.len() != resources.len()
            || !resources.iter().all(|resource| {
                owners.contains_key(resource) || root_owned_resources.contains(resource)
            })
        {
            return Err(Error::OwnershipConflict.into());
        }
        for resource in &root_owned_resources {
            owners.insert(*resource, ResourceOwner::ScopeRoot(scope));
        }

        // The reduction of the placement log: the maintained one, or one built from the log.
        let held = self.placement.is_reduced();
        let built = if recompute || !held {
            Some(self.build_placement(causality, require_clock_coverage)?)
        } else {
            None
        };
        let reduction = built.as_ref().unwrap_or(&self.placement);
        let outcome = reduction.outcome(components.keys().copied());
        if recompute && counted_at_the_top.is_none() {
            let (live, tombstoned) = lifecycle_counts_of(outcome.lifecycles.values());
            check_lifecycle_budget(live, tombstoned)?;
        }
        if recompute && held && self.placement.outcome(components.keys().copied()) != outcome {
            // The maintained reduction disagrees with the one built from the log.
            return Err(Error::InvalidPlacement.into());
        }
        if let Some((admitted_states, admitted_diagnostics)) = &self.admitted_placement {
            if admitted_states != &outcome.lifecycles
                || admitted_diagnostics != &outcome.diagnostics
            {
                return Err(Error::InvalidPlacement.into());
            }
        }

        Ok((
            ComponentState {
                components,
                root_owned_resources,
                owners,
                lifecycles: outcome.lifecycles,
                slot_children: outcome.slot_children,
                placement_diagnostics: outcome.diagnostics,
            },
            built,
        ))
    }

    /// Encodes the canonical state. `defer_register_checks` leaves the register coverage and
    /// antichain checks to `check_registers_against_clock`, which the snapshot decode runs after
    /// the wrapper has validated its actor clock; every other caller checks them here.
    pub(crate) fn encode_state_with_causal(
        &self,
        fields: BTreeMap<String, CborValue>,
        scope: ScopeId,
        refs: super::SnapshotMaterializedRefs<'_>,
        actor_clock: Option<&BTreeMap<(ActorId, u64), ChangeId>>,
        actor_dependencies: Option<&BTreeMap<ChangeId, BTreeSet<ChangeId>>>,
        defer_register_checks: bool,
    ) -> Result<CborValue> {
        self.encode_state_admitting(
            fields,
            scope,
            refs,
            actor_clock,
            actor_dependencies,
            defer_register_checks,
            false,
        )
        .map(|(cbor, _)| cbor)
    }

    /// The encoding of `encode_state_with_causal`, and the placement reduction that the call built
    /// when `recompute` asked for one (the admission of a decoded snapshot): the decode installs it
    /// so that the validated snapshot holds the reduction without a second build.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_state_admitting(
        &self,
        mut fields: BTreeMap<String, CborValue>,
        scope: ScopeId,
        refs: super::SnapshotMaterializedRefs<'_>,
        actor_clock: Option<&BTreeMap<(ActorId, u64), ChangeId>>,
        actor_dependencies: Option<&BTreeMap<ChangeId, BTreeSet<ChangeId>>>,
        defer_register_checks: bool,
        recompute: bool,
    ) -> Result<(CborValue, Option<placement::PlacementReducer>)> {
        let (state, built) = self.state_with_causal_inner(
            scope,
            refs,
            &StateCausality::from_maps(actor_clock, actor_dependencies),
            true,
            defer_register_checks,
            recompute,
        )?;
        fields.insert(
            "canonical_state_epoch".into(),
            CborValue::Int(super::CANONICAL_STATE_EPOCH.into()),
        );
        fields.insert("component_registry".into(), self.registry.to_cbor()?);
        fields.insert(
            "components".into(),
            CborValue::Array(
                state
                    .components
                    .values()
                    .map(envelope_to_cbor)
                    .collect::<Result<_>>()?,
            ),
        );
        // Each entry records the operation 36 that created the root text (ADR-0022 decision 2.3):
        // `[0, text-id, created-by]`, sorted by text id.
        fields.insert(
            "root_owned_resources".into(),
            CborValue::Array(
                self.root_texts
                    .iter()
                    .map(|(text_id, created_by)| {
                        CborValue::Array(vec![
                            CborValue::Int(0),
                            text_id.to_cbor(),
                            operation_id_to_cbor(created_by),
                        ])
                    })
                    .collect(),
            ),
        );
        let log_cbor = encode_packed_placement_log(self.placement.log().values())?;
        let states_cbor = state
            .lifecycles
            .iter()
            .map(|(comp_id, lifecycle)| {
                CborValue::Array(vec![comp_id.to_cbor(), lifecycle_state_to_cbor(lifecycle)])
            })
            .collect();
        let diagnostics_cbor = encode_packed_placement_diagnostics(&state.placement_diagnostics)?;
        fields.insert(
            "component_placement".into(),
            CborValue::Array(vec![
                log_cbor,
                CborValue::Array(states_cbor),
                diagnostics_cbor,
            ]),
        );
        if !self.scope_policy.is_empty() {
            fields.insert(
                "scope_policy".into(),
                collab_history::scope_policy_state_to_cbor(&self.scope_policy)?,
            );
        }
        let encoded = canonical_map(
            fields
                .into_iter()
                .map(|(key, value)| (CborValue::Text(key), value)),
        )
        .map_err(super::codec_error)?;
        Ok((encoded, built))
    }

    /// Installs the reduction that an admission built (see `encode_state_admitting`).
    pub(crate) fn install_reduction(&mut self, reduction: placement::PlacementReducer) {
        self.placement = Arc::new(reduction);
    }

    /// Converts admitted profile payload shapes into the shared typed decoder's
    /// inputs. The caller still performs all D0 invariants and exact re-encoding.
    pub(crate) fn decode_state(fields: &mut BTreeMap<String, CborValue>) -> Result<Self> {
        let registry =
            ComponentRegistry::from_cbor(super::take_field(fields, "component_registry")?)?;
        let scope = ScopeId::from_cbor_as(
            fields
                .get("scope_id")
                .ok_or(Error::InvalidEnvelope)?
                .clone(),
            "scope-id",
        )?;
        let values =
            super::expect_array_field(super::take_field(fields, "components")?, "components")?;
        let mut components = BTreeMap::new();
        for raw in values {
            let envelope = envelope_from_cbor(raw)?;
            registry.pinned_definition(&envelope)?;
            if envelope.state_scope_id != scope
                || components.insert(envelope.component_id, envelope).is_some()
            {
                return Err(Error::InvalidEnvelope.into());
            }
        }
        // Root-owned resources (ADR-0022 decision 2.3, RT1): `[0, text-id, created-by]`. The text
        // identity is the derivation of its creating operation 36, so a binding that names
        // another identity is an ownership conflict. Coverage of the creator by the actor clock is
        // checked once the wrapper has validated the clock.
        let mut root_texts = BTreeMap::new();
        for raw in super::expect_array_field(
            super::take_field(fields, "root_owned_resources")?,
            "root-resources",
        )? {
            let [tag, text_id, created_by] = super::expect_fixed_array(raw, "root-resource")?;
            if tag != CborValue::Int(0) {
                return Err(Error::OwnershipConflict.into());
            }
            let text_id = TextId::from_cbor(text_id)?;
            let created_by = operation_id_from_cbor(created_by)?;
            if collab_history::root_text_id_for_create(created_by)? != text_id
                || root_texts.insert(text_id, created_by).is_some()
            {
                return Err(Error::OwnershipConflict.into());
            }
        }
        let scope_policy = if fields.contains_key("scope_policy") {
            collab_history::scope_policy_state_from_cbor(super::take_field(
                fields,
                "scope_policy",
            )?)?
        } else {
            ScopePolicyState::new()
        };
        let mut explicit_placement_log = BTreeMap::new();
        let [raw_log, raw_states, raw_diagnostics] = super::expect_fixed_array(
            super::take_field(fields, "component_placement")?,
            "component-placement-v4",
        )?;
        for entry in decode_packed_placement_log(raw_log)? {
            let envelope = components
                .get(&entry.component_id)
                .ok_or(Error::InvalidPlacement)?;
            registry.pinned_definition(envelope)?;
            // A placement operation never creates its component (rule O1 and decision 2.2).
            if entry.operation_id == envelope.created_by {
                return Err(Error::InvalidPlacement.into());
            }
            explicit_placement_log.insert(entry.operation_id, Arc::new(entry));
        }
        let mut states = BTreeMap::new();
        let mut prev_comp_id: Option<ComponentId> = None;
        for raw in super::expect_array_field(raw_states, "component-placement-states")? {
            let [raw_comp_id, raw_lifecycle] =
                super::expect_fixed_array(raw, "component-placement-state-entry-v4")?;
            let comp_id = ComponentId::from_cbor(raw_comp_id)?;
            if prev_comp_id.is_some_and(|prev| prev >= comp_id)
                || !components.contains_key(&comp_id)
            {
                return Err(Error::InvalidPlacement.into());
            }
            prev_comp_id = Some(comp_id);
            let lifecycle = lifecycle_state_from_cbor(raw_lifecycle)?;
            states.insert(comp_id, lifecycle);
        }
        if states.len() != components.len() {
            return Err(Error::InvalidPlacement.into());
        }
        // Rule B-4: the live and the tombstoned components are counted from the admitted states,
        // each against its own budget.
        let (live, tombstoned) = lifecycle_counts_of(states.values());
        check_lifecycle_budget(live, tombstoned)?;
        let diagnostics = decode_packed_placement_diagnostics(raw_diagnostics)?;
        if diagnostics
            .iter()
            .any(|diag| !components.contains_key(&diag.component_id))
        {
            return Err(Error::InvalidPlacement.into());
        }
        let admitted_placement = Some((states, diagnostics));
        let mut generic = Vec::with_capacity(components.len());
        for envelope in components.values() {
            let definition = registry.pinned_definition(envelope)?;
            generic.push(Self::generic_from_envelope(envelope, definition)?);
        }
        let owned_texts = owned_text_bindings_of(&registry, &generic)?;
        let generic = generic
            .into_iter()
            .map(|component| (component.component_id, Arc::new(component)))
            .collect();
        Ok(Self {
            registry,
            generic: Layered::new(generic),
            owned_texts: Layered::new(owned_texts),
            root_texts: Layered::new(root_texts),
            scope_policy,
            admitted_placement,
            placement: Arc::new(placement::PlacementReducer::from_raw(
                explicit_placement_log,
            )),
            window: None,
        })
    }
}

/// The causal graph of one snapshot's exact actor clock and dependency sets (RM4.2 item 5).
/// Every change of the clock is accepted or compacted coverage, so the graph admits it
/// without an accepted-state check; its heads are the clock changes no other change
/// depends on.
fn placement_causal_graph(
    clock: &BTreeMap<(ActorId, u64), ChangeId>,
    dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>,
) -> Result<collab_history::ChangeGraph> {
    // Every change of the clock is one unit of per-call construction (RM4.2 item 11). Snapshot
    // admission reaches this function through Snapshot::validate; a commit no longer does (RM4.6
    // P3), so the counter covers admission only.
    crate::instrumentation::count(crate::instrumentation::Counter::CausalStructureBuilds);
    #[cfg(test)]
    PLACEMENT_GRAPH_CHANGES.with(|changes| changes.set(changes.get() + clock.len()));
    // The input is untrusted, so its failures keep the classes HEAD ea5f80a reports for the
    // same snapshot (RM4.2 item 1). A dependency outside the clock, and a same-actor
    // predecessor edge that is missing, are InvalidSnapshot ActorClock as the topology check
    // reports. A dependency cycle is ComponentKernel InvalidPlacement as the placement order
    // reports.
    let covered: BTreeSet<ChangeId> = clock.values().copied().collect();
    if dependencies.keys().any(|id| !covered.contains(id))
        || dependencies
            .values()
            .flatten()
            .any(|dependency| !covered.contains(dependency))
    {
        return Err(super::invalid_snapshot(
            super::SnapshotInvariant::ActorClock,
        ));
    }
    // A dependency cycle is the wrapper's ActorClock, whether or not the log is empty (planner
    // ruling 6, RM4.6 P2).
    if dependency_cycle_exists(dependencies) {
        return Err(super::invalid_snapshot(
            super::SnapshotInvariant::ActorClock,
        ));
    }
    let mut actor_max: BTreeMap<ActorId, u64> = BTreeMap::new();
    for &(actor, sequence) in clock.keys() {
        let entry = actor_max.entry(actor).or_insert(0);
        *entry = (*entry).max(sequence);
    }
    let depended_on: BTreeSet<ChangeId> = dependencies.values().flatten().copied().collect();
    let heads: BTreeSet<ChangeId> = clock
        .values()
        .copied()
        .filter(|id| !depended_on.contains(id))
        .collect();
    collab_history::ChangeGraph::from_snapshot_coverage_with_dependencies(
        collab_history::Version { actor_max, heads },
        clock.clone(),
        dependencies.clone(),
        std::iter::empty(),
    )
    .map_err(|error| match error {
        collab_types::CollabError::Structural(_) => {
            super::invalid_snapshot(super::SnapshotInvariant::ActorClock)
        }
        other => other,
    })
}

/// Whether the dependency relation has a cycle. Kahn's algorithm: a cycle leaves at least one
/// node with unresolved dependencies (a self-dependency is such a node).
pub(crate) fn dependency_cycle_exists(
    dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>,
) -> bool {
    let nodes: BTreeSet<ChangeId> = dependencies
        .keys()
        .copied()
        .chain(dependencies.values().flatten().copied())
        .collect();
    let mut unresolved: BTreeMap<ChangeId, usize> = nodes.iter().map(|node| (*node, 0)).collect();
    let mut dependents: BTreeMap<ChangeId, Vec<ChangeId>> = BTreeMap::new();
    for (id, deps) in dependencies {
        for dependency in deps {
            *unresolved.entry(*id).or_insert(0) += 1;
            dependents.entry(*dependency).or_default().push(*id);
        }
    }
    let mut ready: Vec<ChangeId> = unresolved
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(node, _)| *node)
        .collect();
    let mut resolved = 0usize;
    while let Some(node) = ready.pop() {
        resolved += 1;
        for dependent in dependents.get(&node).into_iter().flatten() {
            let count = unresolved.get_mut(dependent).expect("dependent is a node");
            *count -= 1;
            if *count == 0 {
                ready.push(*dependent);
            }
        }
    }
    resolved < nodes.len()
}

#[cfg(test)]
thread_local! {
    /// Changes processed by per-call placement graph construction (RM4.2 item 11).
    static PLACEMENT_GRAPH_CHANGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn placement_graph_changes() -> usize {
    PLACEMENT_GRAPH_CHANGES.with(|changes| changes.get())
}

#[cfg(test)]
fn reset_placement_graph_changes() {
    PLACEMENT_GRAPH_CHANGES.with(|changes| changes.set(0));
}

fn resource_to_cbor(value: ResourceIdentity) -> CborValue {
    match value {
        ResourceIdentity::Text(id) => CborValue::Array(vec![CborValue::Int(0), id.to_cbor()]),
    }
}
fn resource_from_cbor(value: CborValue) -> Result<ResourceIdentity> {
    let [tag, id] = super::expect_fixed_array(value, "resource-id")?;
    if tag != CborValue::Int(0) {
        return Err(Error::OwnershipConflict.into());
    }
    Ok(ResourceIdentity::Text(TextId::from_cbor(id)?))
}
fn value_map_to_cbor(values: &BTreeMap<String, CanonicalValue>) -> Result<CborValue> {
    canonical_map(
        values
            .iter()
            .map(|(key, value)| {
                Ok((
                    CborValue::Text(key.clone()),
                    canonical_value_to_cbor(value)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?,
    )
    .map_err(super::codec_error)
}
fn value_map_from_cbor(value: CborValue) -> Result<BTreeMap<String, CanonicalValue>> {
    super::map_fields(value, "component-map")?
        .into_iter()
        .map(|(key, value)| Ok((key, canonical_value_from_cbor(value)?)))
        .collect()
}
fn envelope_to_cbor(value: &ComponentEnvelopeV1) -> Result<CborValue> {
    let owned = canonical_map(
        value
            .owned_resources
            .iter()
            .map(|(key, resource)| (CborValue::Text(key.clone()), resource_to_cbor(*resource))),
    )
    .map_err(super::codec_error)?;
    let references = canonical_map(value.references.iter().map(|(key, reference)| {
        (
            CborValue::Text(key.clone()),
            CborValue::Array(vec![
                reference.target_scope.to_cbor(),
                reference.target_component.to_cbor(),
            ]),
        )
    }))
    .map_err(super::codec_error)?;
    Ok(CborValue::Array(vec![
        CborValue::Int(1),
        value.component_id.to_cbor(),
        CborValue::Text(value.definition.type_id.clone()),
        CborValue::Int(value.definition.schema_version.into()),
        value.state_scope_id.to_cbor(),
        operation_id_to_cbor(&value.created_by),
        CborValue::Bytes(value.definition_hash.to_vec()),
        value_map_to_cbor(&value.durable_state)?,
        owned,
        references,
        value_map_to_cbor(&value.extensions)?,
    ]))
}
fn envelope_from_cbor(value: CborValue) -> Result<ComponentEnvelopeV1> {
    let [version, id, type_id, schema_version, scope, creator, pin, payload, owned, references, extensions] =
        super::expect_fixed_array(value, "component-envelope-v1")?;
    if version != CborValue::Int(1) {
        return Err(Error::InvalidEnvelope.into());
    }
    let type_id = collab_codec::expect_text(type_id, "type-id").map_err(super::codec_error)?;
    if !identifier(&type_id) {
        return Err(Error::InvalidEnvelope.into());
    }
    let schema_version = u32::try_from(
        collab_codec::expect_u64(schema_version, "schema-version").map_err(super::codec_error)?,
    )
    .map_err(|_| Error::InvalidEnvelope)?;
    if schema_version == 0 {
        return Err(Error::InvalidEnvelope.into());
    }
    let owned = super::map_fields(owned, "owned-resources")?;
    limit("owned resource fields", owned.len(), 64)?;
    let owned_resources = owned
        .into_iter()
        .map(|(key, value)| Ok((key, resource_from_cbor(value)?)))
        .collect::<Result<_>>()?;
    let references = super::map_fields(references, "references")?;
    limit("reference fields", references.len(), 256)?;
    let references = references
        .into_iter()
        .map(|(key, value)| {
            let [scope, id] = super::expect_fixed_array(value, "component-reference")?;
            Ok((
                key,
                ComponentReference {
                    target_scope: ScopeId::from_cbor_as(scope, "target-scope")?,
                    target_component: ComponentId::from_cbor(id)?,
                },
            ))
        })
        .collect::<Result<_>>()?;
    let extensions = value_map_from_cbor(extensions)?;
    if extensions.keys().any(|key| !identifier(key)) {
        return Err(Error::InvalidEnvelope.into());
    }
    Ok(ComponentEnvelopeV1 {
        component_id: ComponentId::from_cbor(id)?,
        definition: ComponentDefinitionKey {
            type_id,
            schema_version,
        },
        state_scope_id: ScopeId::from_cbor_as(scope, "state-scope")?,
        created_by: operation_id_from_cbor(creator)?,
        definition_hash: collab_codec::expect_bytes(pin, "definition-hash")
            .map_err(super::codec_error)?
            .try_into()
            .map_err(|_| Error::InvalidEnvelope)?,
        durable_state: value_map_from_cbor(payload)?,
        owned_resources,
        references,
        extensions,
    })
}

fn lifecycle_state_to_cbor(value: &ComponentLifecycleState) -> CborValue {
    match value {
        ComponentLifecycleState::Attached { target, index } => CborValue::Array(vec![
            CborValue::Int(0),
            placement_target_to_cbor(target),
            CborValue::Int((*index).into()),
        ]),
        ComponentLifecycleState::Detached => CborValue::Array(vec![CborValue::Int(1)]),
        ComponentLifecycleState::Tombstoned => CborValue::Array(vec![CborValue::Int(2)]),
    }
}

fn lifecycle_state_from_cbor(value: CborValue) -> Result<ComponentLifecycleState> {
    let CborValue::Array(mut items) = value else {
        return Err(Error::InvalidPlacement.into());
    };
    if items.is_empty() {
        return Err(Error::InvalidPlacement.into());
    }
    let tag = items.remove(0);
    match tag {
        CborValue::Int(0) => {
            if items.len() != 2 {
                return Err(Error::InvalidPlacement.into());
            }
            let index_val = items.pop().unwrap();
            let target_val = items.pop().unwrap();
            let target =
                placement_target_from_cbor(target_val).map_err(|_| Error::InvalidPlacement)?;
            let index = u32::try_from(
                collab_codec::expect_u64(index_val, "lifecycle-index")
                    .map_err(|_| Error::InvalidPlacement)?,
            )
            .map_err(|_| Error::InvalidPlacement)?;
            if index as usize >= MAX_LIVE_COMPONENTS {
                return Err(Error::InvalidPlacement.into());
            }
            Ok(ComponentLifecycleState::Attached { target, index })
        }
        CborValue::Int(1) => {
            if !items.is_empty() {
                return Err(Error::InvalidPlacement.into());
            }
            Ok(ComponentLifecycleState::Detached)
        }
        CborValue::Int(2) => {
            if !items.is_empty() {
                return Err(Error::InvalidPlacement.into());
            }
            Ok(ComponentLifecycleState::Tombstoned)
        }
        _ => Err(Error::InvalidPlacement.into()),
    }
}

fn encode_packed_placement_log<'a, I>(entries_iter: I) -> Result<CborValue>
where
    I: IntoIterator<Item = &'a Arc<PlacementLogEntry>>,
{
    let entries: Vec<&Arc<PlacementLogEntry>> = entries_iter.into_iter().collect();
    let count =
        u32::try_from(entries.len()).map_err(|_| collab_types::CollabError::InvalidRange)?;
    let mut actors: Vec<ActorId> = Vec::with_capacity(entries.len());
    let mut slots: Vec<String> = Vec::new();
    for entry in &entries {
        actors.push(entry.operation_id.actor_id);
        match &entry.action {
            PlacementAction::Attach { target, .. }
            | PlacementAction::Move { target, .. }
            | PlacementAction::Restore { target, .. } => {
                if let PlacementTarget::ComponentSlot { slot, .. } = target {
                    slots.push(slot.clone());
                }
            }
            PlacementAction::Detach | PlacementAction::Tombstone => {}
        }
    }
    actors.sort_unstable();
    actors.dedup();
    slots.sort_unstable();
    slots.dedup();

    let actor_idx = |actor: ActorId| -> Result<u32> {
        let idx = actors
            .binary_search(&actor)
            .map_err(|_| Error::InvalidPlacement)?;
        u32::try_from(idx).map_err(|_| collab_types::CollabError::InvalidRange)
    };
    let slot_idx = |slot: &str| -> Result<u32> {
        let idx = slots
            .binary_search_by(|candidate| candidate.as_str().cmp(slot))
            .map_err(|_| Error::InvalidPlacement)?;
        u32::try_from(idx).map_err(|_| collab_types::CollabError::InvalidRange)
    };

    let mut packed = Vec::with_capacity(entries.len().saturating_mul(24));
    for entry in &entries {
        encode_uvarint(
            u64::from(actor_idx(entry.operation_id.actor_id)?),
            &mut packed,
        );
        encode_uvarint(entry.operation_id.actor_sequence, &mut packed);
        encode_uvarint(u64::from(entry.operation_id.operation_index), &mut packed);
        packed.extend_from_slice(entry.component_id.as_bytes());
        match &entry.action {
            PlacementAction::Attach {
                target,
                before,
                after,
            } => {
                packed.push(0);
                encode_packed_placement_target(target, &slot_idx, &mut packed)?;
                encode_packed_block_ref(*before, &mut packed);
                encode_packed_block_ref(*after, &mut packed);
            }
            PlacementAction::Move {
                target,
                before,
                after,
            } => {
                packed.push(1);
                encode_packed_placement_target(target, &slot_idx, &mut packed)?;
                encode_packed_block_ref(*before, &mut packed);
                encode_packed_block_ref(*after, &mut packed);
            }
            PlacementAction::Detach => packed.push(2),
            PlacementAction::Tombstone => packed.push(3),
            PlacementAction::Restore {
                target,
                before,
                after,
            } => {
                packed.push(4);
                encode_packed_placement_target(target, &slot_idx, &mut packed)?;
                encode_packed_block_ref(*before, &mut packed);
                encode_packed_block_ref(*after, &mut packed);
            }
        }
    }

    Ok(CborValue::Array(vec![
        CborValue::Array(actors.into_iter().map(|a| a.to_cbor()).collect()),
        CborValue::Array(slots.into_iter().map(CborValue::Text).collect()),
        CborValue::Int(i128::from(count)),
        CborValue::Bytes(packed),
    ]))
}

fn encode_packed_placement_target(
    target: &PlacementTarget,
    slot_idx: &impl Fn(&str) -> Result<u32>,
    out: &mut Vec<u8>,
) -> Result<()> {
    match target {
        PlacementTarget::ScopeRoot => out.push(0),
        PlacementTarget::ComponentSlot { parent, slot } => {
            out.push(1);
            out.extend_from_slice(parent.as_bytes());
            encode_uvarint(u64::from(slot_idx(slot)?), out);
        }
    }
    Ok(())
}

fn encode_packed_block_ref(block_ref: BlockRef, out: &mut Vec<u8>) {
    match block_ref {
        BlockRef::Start => out.push(0),
        BlockRef::End => out.push(1),
        BlockRef::Component(id) => {
            out.push(2);
            out.extend_from_slice(id.as_bytes());
        }
    }
}

fn encode_packed_placement_diagnostics(diagnostics: &[PlacementDiagnostic]) -> Result<CborValue> {
    let count =
        u32::try_from(diagnostics.len()).map_err(|_| collab_types::CollabError::InvalidRange)?;
    let mut actors: Vec<ActorId> = diagnostics
        .iter()
        .map(|d| d.operation_id.actor_id)
        .collect();
    actors.sort_unstable();
    actors.dedup();
    let actor_idx = |actor: ActorId| -> Result<u32> {
        let idx = actors
            .binary_search(&actor)
            .map_err(|_| Error::InvalidPlacement)?;
        u32::try_from(idx).map_err(|_| collab_types::CollabError::InvalidRange)
    };

    let mut packed = Vec::with_capacity(diagnostics.len().saturating_mul(20));
    for diag in diagnostics {
        encode_uvarint(
            u64::from(actor_idx(diag.operation_id.actor_id)?),
            &mut packed,
        );
        encode_uvarint(diag.operation_id.actor_sequence, &mut packed);
        encode_uvarint(u64::from(diag.operation_id.operation_index), &mut packed);
        packed.extend_from_slice(diag.component_id.as_bytes());
        packed.push(match diag.reason {
            PlacementConflictReason::CycleDetected => 0,
            PlacementConflictReason::TargetUnavailable => 1,
            PlacementConflictReason::SlotConstraintViolation => 2,
            PlacementConflictReason::InvalidAnchorOrder => 3,
            PlacementConflictReason::InvalidLifecycleTransition => 4,
            PlacementConflictReason::DuplicateSiblingKey => 5,
        });
    }

    Ok(CborValue::Array(vec![
        CborValue::Array(actors.into_iter().map(|a| a.to_cbor()).collect()),
        CborValue::Int(i128::from(count)),
        CborValue::Bytes(packed),
    ]))
}

fn decode_packed_placement_actors(raw: CborValue, shape: &'static str) -> Result<Vec<ActorId>> {
    let items = super::expect_array_field(raw, shape)?;
    let mut actors = Vec::with_capacity(items.len());
    let mut prev: Option<ActorId> = None;
    for item in items {
        let actor = ActorId::from_cbor(item)?;
        if prev.is_some_and(|earlier| earlier >= actor) {
            return Err(Error::InvalidPlacement.into());
        }
        prev = Some(actor);
        actors.push(actor);
    }
    Ok(actors)
}

fn decode_packed_placement_op_id(
    actors: &[ActorId],
    used_actors: &mut [bool],
    bytes: &[u8],
    offset: &mut usize,
) -> Result<OperationId> {
    let actor_idx = usize::try_from(decode_uvarint_u32(bytes, offset).map_err(super::codec_error)?)
        .map_err(|_| Error::InvalidPlacement)?;
    let actor = *actors.get(actor_idx).ok_or(Error::InvalidPlacement)?;
    used_actors[actor_idx] = true;
    let actor_seq = decode_uvarint(bytes, offset).map_err(super::codec_error)?;
    if actor_seq == 0 {
        return Err(collab_types::CollabError::Structural(
            "packed placement actor sequence must be non-zero".into(),
        ));
    }
    let op_index = decode_uvarint_u32(bytes, offset).map_err(super::codec_error)?;
    OperationId::new(actor, actor_seq, op_index)
}

fn take_packed_u8(bytes: &[u8], offset: &mut usize) -> Result<u8> {
    let byte = *bytes
        .get(*offset)
        .ok_or_else(|| super::codec_error(CodecError::UnexpectedEof))?;
    *offset += 1;
    Ok(byte)
}

fn decode_packed_component_id(bytes: &[u8], offset: &mut usize) -> Result<ComponentId> {
    let end = offset
        .checked_add(16)
        .ok_or_else(|| super::codec_error(CodecError::UnexpectedEof))?;
    let slice = bytes
        .get(*offset..end)
        .ok_or_else(|| super::codec_error(CodecError::UnexpectedEof))?;
    let mut arr = [0u8; 16];
    arr.copy_from_slice(slice);
    *offset = end;
    Ok(ComponentId::from_bytes(arr))
}

fn decode_packed_placement_target(
    slots: &[String],
    used_slots: &mut [bool],
    bytes: &[u8],
    offset: &mut usize,
) -> Result<PlacementTarget> {
    match take_packed_u8(bytes, offset)? {
        0 => Ok(PlacementTarget::ScopeRoot),
        1 => {
            let parent = decode_packed_component_id(bytes, offset)?;
            let slot_idx =
                usize::try_from(decode_uvarint_u32(bytes, offset).map_err(super::codec_error)?)
                    .map_err(|_| Error::InvalidPlacement)?;
            let slot = slots.get(slot_idx).ok_or(Error::InvalidPlacement)?.clone();
            used_slots[slot_idx] = true;
            Ok(PlacementTarget::ComponentSlot { parent, slot })
        }
        _ => Err(Error::InvalidPlacement.into()),
    }
}

fn decode_packed_block_ref(bytes: &[u8], offset: &mut usize) -> Result<BlockRef> {
    match take_packed_u8(bytes, offset)? {
        0 => Ok(BlockRef::Start),
        1 => Ok(BlockRef::End),
        2 => Ok(BlockRef::Component(decode_packed_component_id(
            bytes, offset,
        )?)),
        _ => Err(Error::InvalidPlacement.into()),
    }
}

fn decode_packed_placement_log(raw: CborValue) -> Result<Vec<PlacementLogEntry>> {
    let [raw_actors, raw_slots, raw_count, raw_entries] =
        super::expect_fixed_array(raw, "component-placement-log")?;
    let actors = decode_packed_placement_actors(raw_actors, "placement-log-actors")?;
    let mut used_actors = vec![false; actors.len()];

    let slot_items = super::expect_array_field(raw_slots, "placement-log-slots")?;
    let mut slots = Vec::with_capacity(slot_items.len());
    let mut prev_slot: Option<&str> = None;
    for item in slot_items {
        let slot = collab_codec::expect_text(item, "placement-slot").map_err(super::codec_error)?;
        if slot.is_empty() {
            return Err(collab_types::CollabError::InvalidRange);
        }
        if prev_slot.is_some_and(|earlier| earlier >= slot.as_str()) {
            return Err(Error::InvalidPlacement.into());
        }
        slots.push(slot);
        prev_slot = slots.last().map(String::as_str);
    }
    let mut used_slots = vec![false; slots.len()];

    let raw_count_u64 =
        collab_codec::expect_u64(raw_count, "placement-log-count").map_err(super::codec_error)?;
    let bytes = collab_codec::expect_bytes(raw_entries, "placement-log-entries")
        .map_err(super::codec_error)?;
    let count = usize::try_from(
        u32::try_from(raw_count_u64).map_err(|_| collab_types::CollabError::InvalidRange)?,
    )
    .map_err(|_| collab_types::CollabError::InvalidRange)?;

    let mut entries = Vec::with_capacity(count.min(bytes.len() / 20));
    let mut offset = 0usize;
    let mut prev_op_id: Option<OperationId> = None;
    for _ in 0..count {
        let op_id = decode_packed_placement_op_id(&actors, &mut used_actors, &bytes, &mut offset)?;
        if prev_op_id.is_some_and(|prev| prev >= op_id) {
            return Err(Error::InvalidPlacement.into());
        }
        prev_op_id = Some(op_id);
        let comp_id = decode_packed_component_id(&bytes, &mut offset)?;
        let action_tag = take_packed_u8(&bytes, &mut offset)?;
        let action = match action_tag {
            0 | 1 | 4 => {
                let target =
                    decode_packed_placement_target(&slots, &mut used_slots, &bytes, &mut offset)?;
                let before = decode_packed_block_ref(&bytes, &mut offset)?;
                let after = decode_packed_block_ref(&bytes, &mut offset)?;
                if before == after {
                    return Err(collab_types::CollabError::InvalidRange);
                }
                match action_tag {
                    0 => PlacementAction::Attach {
                        target,
                        before,
                        after,
                    },
                    1 => PlacementAction::Move {
                        target,
                        before,
                        after,
                    },
                    4 => PlacementAction::Restore {
                        target,
                        before,
                        after,
                    },
                    _ => unreachable!(),
                }
            }
            2 => PlacementAction::Detach,
            3 => PlacementAction::Tombstone,
            _ => return Err(Error::InvalidPlacement.into()),
        };
        entries.push(PlacementLogEntry {
            operation_id: op_id,
            component_id: comp_id,
            action,
        });
    }
    if offset != bytes.len() {
        return Err(super::codec_error(CodecError::TrailingBytes));
    }
    if !used_actors.iter().all(|used| *used) || !used_slots.iter().all(|used| *used) {
        return Err(Error::InvalidPlacement.into());
    }
    Ok(entries)
}

fn decode_packed_placement_diagnostics(raw: CborValue) -> Result<Vec<PlacementDiagnostic>> {
    let [raw_actors, raw_count, raw_entries] =
        super::expect_fixed_array(raw, "component-placement-diagnostics")?;
    let actors = decode_packed_placement_actors(raw_actors, "placement-diagnostic-actors")?;
    let mut used_actors = vec![false; actors.len()];

    let raw_count_u64 = collab_codec::expect_u64(raw_count, "placement-diagnostic-count")
        .map_err(super::codec_error)?;
    let bytes = collab_codec::expect_bytes(raw_entries, "placement-diagnostic-entries")
        .map_err(super::codec_error)?;
    let count = usize::try_from(
        u32::try_from(raw_count_u64).map_err(|_| collab_types::CollabError::InvalidRange)?,
    )
    .map_err(|_| collab_types::CollabError::InvalidRange)?;

    let mut diagnostics = Vec::with_capacity(count.min(bytes.len() / 20));
    let mut offset = 0usize;
    for _ in 0..count {
        let op_id = decode_packed_placement_op_id(&actors, &mut used_actors, &bytes, &mut offset)?;
        let comp_id = decode_packed_component_id(&bytes, &mut offset)?;
        let reason = match take_packed_u8(&bytes, &mut offset)? {
            0 => PlacementConflictReason::CycleDetected,
            1 => PlacementConflictReason::TargetUnavailable,
            2 => PlacementConflictReason::SlotConstraintViolation,
            3 => PlacementConflictReason::InvalidAnchorOrder,
            4 => PlacementConflictReason::InvalidLifecycleTransition,
            5 => PlacementConflictReason::DuplicateSiblingKey,
            _ => return Err(Error::InvalidPlacement.into()),
        };
        diagnostics.push(PlacementDiagnostic {
            operation_id: op_id,
            component_id: comp_id,
            reason,
        });
    }
    if offset != bytes.len() {
        return Err(super::codec_error(CodecError::TrailingBytes));
    }
    if !used_actors.iter().all(|used| *used) {
        return Err(Error::InvalidPlacement.into());
    }
    Ok(diagnostics)
}

#[cfg(test)]
mod review_rm42_cost {
    use super::*;

    /// Failure detected (RM4.2 item 11): the per-call placement graph construction processes
    /// a number of changes other than the clock size, so the cost recorded as RM4.6 input
    /// would be wrong. The chain below has one change per sequence; the test fails if the
    /// counter does not equal the history length for any length, and it prints the measured
    /// series for the evidence entry.
    #[test]
    fn placement_graph_construction_processes_one_unit_per_change() {
        let actor = ActorId::from_bytes([9; 16]);
        for length in [8u64, 64, 512, 4096] {
            let ids: Vec<ChangeId> = (1..=length)
                .map(|sequence| {
                    let mut bytes = [0u8; 32];
                    bytes[..8].copy_from_slice(&sequence.to_be_bytes());
                    bytes[31] = 0x5a;
                    ChangeId::from_bytes(bytes)
                })
                .collect();
            let clock: BTreeMap<(ActorId, u64), ChangeId> = ids
                .iter()
                .enumerate()
                .map(|(index, id)| ((actor, index as u64 + 1), *id))
                .collect();
            let dependencies: BTreeMap<ChangeId, BTreeSet<ChangeId>> = ids
                .iter()
                .enumerate()
                .map(|(index, id)| {
                    let deps: BTreeSet<ChangeId> = if index == 0 {
                        BTreeSet::new()
                    } else {
                        BTreeSet::from([ids[index - 1]])
                    };
                    (*id, deps)
                })
                .collect();
            reset_placement_graph_changes();
            placement_causal_graph(&clock, &dependencies)
                .expect("a chain is a valid placement graph");
            let processed = placement_graph_changes();
            println!("placement graph history length {length}: changes processed {processed}");
            assert_eq!(
                processed, length as usize,
                "one unit per change at length {length}"
            );
        }
    }
}

#[cfg(test)]
mod registry_append_tests {
    //! Operation 131 at the kernel level (ADR-0022 rules R-a to R-i, B-1, B-2, B-4). Every
    //! definition that a test admits enters through `append_registry_definitions`, the same
    //! function the runtime calls when it applies operation 131.
    use super::*;
    use collab_text::CausalContext;
    use collab_types::{CanonicalValue, CollabError, ComponentKernelError};

    /// The causal relation of a test. Operations of one actor are a chain ordered by
    /// (sequence, index); other pairs are related only when listed.
    #[derive(Default)]
    struct Precedes {
        pairs: BTreeSet<(OperationId, OperationId)>,
    }

    impl Precedes {
        fn with(pairs: &[(OperationId, OperationId)]) -> Self {
            Self {
                pairs: pairs.iter().copied().collect(),
            }
        }
    }

    impl CausalContext for Precedes {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            if candidate.actor_id == current.actor_id {
                return (candidate.actor_sequence, candidate.operation_index)
                    < (current.actor_sequence, current.operation_index);
            }
            self.pairs.contains(&(candidate, current))
        }
    }

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn op(actor_byte: u8, sequence: u64, index: u32) -> OperationId {
        OperationId::new(actor(actor_byte), sequence, index).unwrap()
    }

    fn text(value: &str) -> CanonicalValue {
        CanonicalValue::Text(value.into())
    }

    fn key_value(type_id: &str, schema_version: u64) -> CanonicalValue {
        CanonicalValue::Map(vec![
            (text("type_id"), text(type_id)),
            (
                text("schema_version"),
                CanonicalValue::Int(schema_version.into()),
            ),
        ])
    }

    /// The official manifest of `builtin@version`, as the value a 131 carries.
    fn template(builtin: &str, schema_version: u32) -> CanonicalValue {
        ComponentRegistry::official()
            .definition(&ComponentDefinitionKey {
                type_id: builtin.into(),
                schema_version,
            })
            .unwrap()
            .manifest()
            .unwrap()
    }

    /// A `core.generic.v1` manifest with one owned text and no slots, the base of the slot cases
    /// (RM4.5 R2b: the official paragraph carries no slots, so the slot cases name their own).
    fn generic_template(type_id: &str) -> CanonicalValue {
        let value = serde_json::json!({
            "manifest_format": 1,
            "type_id": type_id,
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "fields": {"text": {"kind": "owned_resource", "state_class": "replicated",
                                "required": true, "primitive": "RText", "text_policy": "rich"}},
            "slots": {},
            "commands": [],
            "anchors": [],
            "capabilities": [],
            "migration_policy": "explicit_only"
        });
        canonical_value_from_cbor(json_to_cbor(&value).unwrap()).unwrap()
    }

    /// The generic template with one `children` slot that admits `core.heading@1`.
    fn generic_template_with_children(type_id: &str) -> CanonicalValue {
        let mut value = generic_template(type_id);
        set(
            &mut value,
            &["slots"],
            CanonicalValue::Map(vec![(
                text("children"),
                CanonicalValue::Map(vec![
                    (text("min"), CanonicalValue::Int(0)),
                    (text("max"), CanonicalValue::Null),
                    (
                        text("allowed_definitions"),
                        CanonicalValue::Array(vec![key_value("core.heading", 1)]),
                    ),
                ]),
            )]),
        );
        value
    }

    /// Replaces the value under `path`; every key of the path must exist.
    fn set(value: &mut CanonicalValue, path: &[&str], replacement: CanonicalValue) {
        let mut current = value;
        for (index, key) in path.iter().enumerate() {
            let CanonicalValue::Map(entries) = current else {
                panic!("manifest path leaves a map at {key}")
            };
            let entry = entries
                .iter_mut()
                .find(|(candidate, _)| candidate == &text(key))
                .unwrap_or_else(|| panic!("manifest has no key {key}"));
            if index + 1 == path.len() {
                entry.1 = replacement;
                return;
            }
            current = &mut entry.1;
        }
    }

    /// Adds a key to a manifest map, keeping the canonical order (text keys sort by
    /// encoded length, then bytes).
    fn insert(value: &mut CanonicalValue, path: &[&str], key: &str, new: CanonicalValue) {
        let mut current = value;
        for name in path {
            let CanonicalValue::Map(entries) = current else {
                panic!()
            };
            let index = entries
                .iter()
                .position(|(candidate, _)| candidate == &text(name))
                .unwrap();
            current = &mut entries[index].1;
        }
        let CanonicalValue::Map(entries) = current else {
            panic!()
        };
        entries.push((text(key), new));
        entries.sort_by(|a, b| match (&a.0, &b.0) {
            (CanonicalValue::Text(x), CanonicalValue::Text(y)) => {
                x.len().cmp(&y.len()).then_with(|| x.cmp(y))
            }
            _ => std::cmp::Ordering::Equal,
        });
    }

    /// A dataset-profile definition with its own identity and the official shape.
    fn dataset(type_id: &str) -> CanonicalValue {
        let mut manifest = template("core.dataset", 1);
        set(&mut manifest, &["type_id"], text(type_id));
        manifest
    }

    /// A dataset-profile definition with one slot whose allowed definitions are `targets`: the key
    /// references that rule R-h judges. RM4.5 R2c: the derived-view profile admits only the
    /// dataset as its source target (rule R-f step 8), so the visibility cases use the slot keys.
    fn holder(type_id: &str, targets: &[(&str, u64)]) -> CanonicalValue {
        let allowed: Vec<(String, u64)> = targets
            .iter()
            .map(|(name, version)| ((*name).to_owned(), *version))
            .collect();
        dataset_with_slots(type_id, &[&allowed])
    }

    /// A table view whose source names `targets` (its own kernel shape otherwise unchanged).
    fn table_view(type_id: &str, targets: &[(&str, u64)]) -> CanonicalValue {
        let mut manifest = template("core.table-view", 1);
        set(&mut manifest, &["type_id"], text(type_id));
        set(
            &mut manifest,
            &["fields", "source", "target_definitions"],
            CanonicalValue::Array(
                targets
                    .iter()
                    .map(|(name, version)| key_value(name, *version))
                    .collect(),
            ),
        );
        manifest
    }

    fn definition_hash_of(value: &CanonicalValue) -> [u8; 32] {
        ComponentDefinition::from_manifest(value.clone())
            .unwrap()
            .hash()
    }

    fn official_key(builtin: &str, version: u32) -> ComponentDefinitionKey {
        ComponentDefinitionKey {
            type_id: builtin.into(),
            schema_version: version,
        }
    }

    fn fresh_kernel() -> ComponentKernelMetadata {
        ComponentKernelMetadata::default()
    }

    #[test]
    fn official_file_refuses_two_definitions_with_one_key() {
        // ADR-0022 decision 6: ComponentDefinitionConflict remains for duplicate keys inside
        // the single official file.
        let official = official_definitions().unwrap().clone();
        let duplicated = vec![official[0].clone(), official[0].clone()];
        assert_eq!(
            ComponentRegistry::official_from(&duplicated).unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::ComponentDefinitionConflict)
        );
        assert_eq!(
            ComponentRegistry::official_from(&official).unwrap(),
            ComponentRegistry::official()
        );
    }

    #[test]
    fn registry_append_refuses_each_r_f_step_with_its_class() {
        enum Expect {
            Kernel(ComponentKernelError),
            Limit(&'static str),
        }
        let mut cases: Vec<(&str, Vec<CanonicalValue>, Expect)> = Vec::new();

        // Step 1: a value schema outside the closed decision-4 grammar.
        let mut integer_field = dataset("example.integer-field");
        set(
            &mut integer_field,
            &["fields", "columns", "value_schema"],
            CanonicalValue::Map(vec![(text("type"), text("integer"))]),
        );
        cases.push((
            "step 1: JSON-schema value schema",
            vec![integer_field],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));

        // Step 1: migration_policy other than explicit_only.
        let mut automatic = dataset("example.automatic");
        set(&mut automatic, &["migration_policy"], text("automatic"));
        cases.push((
            "step 1: migration policy",
            vec![automatic],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));

        // Step 1: more than 32 slots.
        let mut many_slots = generic_template("example.many-slots");
        let slot = CanonicalValue::Map(vec![
            (text("min"), CanonicalValue::Int(0)),
            (text("max"), CanonicalValue::Null),
            (
                text("allowed_definitions"),
                CanonicalValue::Array(vec![key_value("core.heading", 1)]),
            ),
        ]);
        set(
            &mut many_slots,
            &["slots"],
            CanonicalValue::Map(
                (0..33)
                    .map(|index| (text(&format!("slot{index:02}")), slot.clone()))
                    .collect(),
            ),
        );
        cases.push((
            "step 1: slot limit",
            vec![many_slots],
            Expect::Limit("component slots"),
        ));

        // Step 1: a manifest over 64 KiB. Thirty-two slots of sixty-four distinct allowed
        // keys each carry more than 64 KiB of JSON, and the slot shape is otherwise valid.
        let mut oversized = generic_template("example.oversized");
        let long_key = |slot: usize, index: usize| {
            key_value(
                &format!("example.slot{slot:02}-{index:03}-{}", "x".repeat(96)),
                1,
            )
        };
        set(
            &mut oversized,
            &["slots"],
            CanonicalValue::Map(
                (0..32)
                    .map(|slot| {
                        (
                            text(&format!("slot{slot:02}")),
                            CanonicalValue::Map(vec![
                                (text("min"), CanonicalValue::Int(0)),
                                (text("max"), CanonicalValue::Null),
                                (
                                    text("allowed_definitions"),
                                    CanonicalValue::Array(
                                        (0..64).map(|index| long_key(slot, index)).collect(),
                                    ),
                                ),
                            ]),
                        )
                    })
                    .collect(),
            ),
        );
        cases.push((
            "step 1: manifest bytes",
            vec![oversized],
            Expect::Limit("manifest bytes"),
        ));

        // Step 2: a state profile outside the implemented set. RM4.5 R1 admits core.generic.v1, so
        // the case names a profile that stays outside the set (the expected class is unchanged).
        let mut generic = dataset("example.generic");
        set(&mut generic, &["state_profile"], text("core.generic.v2"));
        cases.push((
            "step 2: state profile",
            vec![generic],
            Expect::Kernel(ComponentKernelError::UnsupportedStateProfile),
        ));

        // Step 3: identifier grammar and length, at the 128 and 129 byte boundary.
        let at_limit = format!("example.{}", "a".repeat(120));
        assert_eq!(at_limit.len(), 128);
        let over_limit = format!("example.{}", "a".repeat(121));
        assert_eq!(over_limit.len(), 129);
        cases.push((
            "step 3: type id of 129 bytes",
            vec![dataset(&over_limit)],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));
        cases.push((
            "step 3: uppercase type id",
            vec![dataset("example.Gen")],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));
        cases.push((
            "step 3: one-segment type id",
            vec![dataset("example")],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));

        // Step 4: a core. identifier whose hash is not in O.
        cases.push((
            "step 4: core reservation",
            vec![dataset("core.example")],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));

        // Step 5: the same hash twice inside one operation.
        cases.push((
            "step 5: repeated hash in one operation",
            vec![dataset("example.repeated"), dataset("example.repeated")],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));

        // Step 7: a command that the profile does not list.
        let mut extra_command = dataset("example.extra-command");
        insert(&mut extra_command, &[], "unused", CanonicalValue::Null);
        cases.push((
            "step 7 and 8: manifest key outside the profile",
            vec![extra_command],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));
        let mut bad_capability = dataset("example.bad-capability");
        set(
            &mut bad_capability,
            &["capabilities"],
            CanonicalValue::Array(vec![text("Bad Capability")]),
        );
        cases.push((
            "step 7: capability identifier",
            vec![bad_capability],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));

        // Step 8: a profile shape with an extra field.
        let mut extra_field = dataset("example.extra-field");
        insert(
            &mut extra_field,
            &["fields"],
            "notes",
            CanonicalValue::Map(vec![(text("kind"), text("local"))]),
        );
        cases.push((
            "step 8: profile shape",
            vec![extra_field],
            Expect::Kernel(ComponentKernelError::InvalidDefinition),
        ));

        for (label, definitions, expected) in cases {
            let mut kernel = fresh_kernel();
            let before = kernel.clone();
            let error = kernel
                .append_registry_definitions(&definitions, op(1, 1, 0), &Precedes::default())
                .unwrap_err();
            match expected {
                Expect::Kernel(class) => {
                    assert_eq!(error, CollabError::ComponentKernel(class), "{label}")
                }
                Expect::Limit(resource) => assert!(
                    matches!(
                        &error,
                        CollabError::ComponentKernel(ComponentKernelError::LimitExceeded {
                            resource: found,
                            ..
                        }) if *found == resource
                    ),
                    "{label}: {error:?}"
                ),
            }
            assert_eq!(kernel, before, "{label} leaves the registry unchanged");
        }
    }

    #[test]
    fn registry_append_admits_valid_boundary_identifiers() {
        let at_limit = format!("example.{}", "a".repeat(120));
        let mut kernel = fresh_kernel();
        kernel
            .append_registry_definitions(&[dataset(&at_limit)], op(1, 1, 0), &Precedes::default())
            .expect("a 128 byte type id is admitted");
        assert!(kernel
            .registry()
            .definition(&ComponentDefinitionKey {
                type_id: at_limit,
                schema_version: 1,
            })
            .is_ok());
    }

    #[test]
    fn registry_append_adds_provenance_without_changing_definition_bytes() {
        // Rule R-p: a second operation 131 with the same hash adds its OperationId, and the
        // definition bytes do not change.
        let mut kernel = fresh_kernel();
        let custom = dataset("example.provenance");
        let hash = definition_hash_of(&custom);
        let first = op(1, 1, 0);
        let second = op(2, 1, 0);
        kernel
            .append_registry_definitions(std::slice::from_ref(&custom), first, &Precedes::default())
            .unwrap();
        let after_first = kernel.registry().clone();
        kernel
            .append_registry_definitions(
                std::slice::from_ref(&custom),
                second,
                &Precedes::default(),
            )
            .unwrap();
        assert_eq!(
            kernel.registry().definitions().count(),
            ComponentRegistry::official().definitions().count() + 1
        );
        assert_eq!(
            kernel.registry().introduced_by(&hash).unwrap(),
            &BTreeSet::from([first, second])
        );
        assert_eq!(
            kernel
                .registry()
                .definition(&official_key("example.provenance", 1))
                .unwrap(),
            after_first
                .definition(&official_key("example.provenance", 1))
                .unwrap()
        );

        // A definition of O carried by a 131 is admitted and adds nothing (ADR-0022 amendment
        // RR1): O has no provenance, so the registry is unchanged and equals its snapshot form.
        let official_dataset = ComponentRegistry::official()
            .definition(&official_key("core.dataset", 1))
            .unwrap()
            .manifest()
            .unwrap();
        let official_hash = definition_hash_of(&official_dataset);
        let third = op(3, 1, 4);
        let before = kernel.registry().clone();
        kernel
            .append_registry_definitions(&[official_dataset], third, &Precedes::default())
            .unwrap();
        assert_eq!(
            kernel.registry().definitions().count(),
            ComponentRegistry::official().definitions().count() + 1
        );
        assert_eq!(kernel.registry(), &before);
        assert!(kernel
            .registry()
            .introduced_by(&official_hash)
            .unwrap()
            .is_empty());
        let round_trip =
            ComponentRegistry::from_cbor(kernel.registry().to_cbor().unwrap()).unwrap();
        assert_eq!(&round_trip, kernel.registry());
    }

    #[test]
    fn registry_append_keeps_both_definitions_of_a_shared_key_with_a_conflict_each() {
        // Rule R-e: two different definitions of one (type_id, schema_version) are both kept,
        // and each gets a DefinitionKeyConflict diagnostic.
        let mut kernel = fresh_kernel();
        let as_dataset = dataset("example.shared");
        let as_view = table_view("example.shared", &[("core.dataset", 1)]);
        let dataset_hash = definition_hash_of(&as_dataset);
        let view_hash = definition_hash_of(&as_view);
        kernel
            .append_registry_definitions(&[as_dataset, as_view], op(1, 1, 0), &Precedes::default())
            .unwrap();
        let registry = kernel.registry();
        assert_eq!(
            registry
                .definition(&official_key("example.shared", 1))
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::ComponentDefinitionConflict),
            "a key-only lookup is ambiguous"
        );
        let mut expected: Vec<RegistryDiagnostic> = [dataset_hash, view_hash]
            .into_iter()
            .map(|definition_hash| RegistryDiagnostic {
                definition_hash,
                reason: RegistryDiagnosticReason::DefinitionKeyConflict,
            })
            .collect();
        expected.sort_by_key(|diagnostic| diagnostic.definition_hash);
        assert_eq!(registry.diagnostics(), expected);
        assert_eq!(registry.diagnostics().len(), 2);
    }

    /// The `registry-keys` list that a host reads, decoded independently of the encoder.
    fn decoded_registry_keys(bytes: &[u8]) -> Vec<([u8; 32], String, i128)> {
        let CborValue::Array(items) = collab_codec::decode_canonical(bytes).unwrap() else {
            panic!("registry-keys is an array")
        };
        items
            .into_iter()
            .map(|item| {
                let CborValue::Array(parts) = item else {
                    panic!("a registry key is an array")
                };
                let [CborValue::Bytes(hash), CborValue::Text(type_id), CborValue::Int(version)] =
                    parts.as_slice()
                else {
                    panic!("a registry key is [hash, type_id, schema_version]")
                };
                (
                    hash.as_slice().try_into().unwrap(),
                    type_id.clone(),
                    *version,
                )
            })
            .collect()
    }

    #[test]
    fn registry_keys_cbor_lists_every_entry_sorted_by_hash() {
        // S2: the official registry, a registry after an append, and a registry with two
        // definitions that share one key each list every entry once, sorted by hash bytes.
        let expected = |registry: &ComponentRegistry| {
            let mut keys: Vec<([u8; 32], String, i128)> = registry
                .definitions()
                .map(|definition| {
                    (
                        definition.hash(),
                        definition.key().type_id.clone(),
                        i128::from(definition.key().schema_version),
                    )
                })
                .collect();
            keys.sort();
            keys
        };
        let official = ComponentRegistry::official();
        let listed = decoded_registry_keys(&official.keys_cbor().unwrap());
        assert_eq!(listed, expected(&official));
        assert_eq!(listed.len(), official.definitions().count());
        assert!(listed.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for type_id in [
            "core.paragraph",
            "core.heading",
            "core.dataset",
            "core.table-view",
            "core.chart-view",
        ] {
            assert_eq!(
                listed.iter().filter(|key| key.1 == type_id).count(),
                1,
                "{type_id} is listed once"
            );
        }

        let mut kernel = fresh_kernel();
        let custom = dataset("example.keys");
        kernel
            .append_registry_definitions(
                std::slice::from_ref(&custom),
                op(1, 1, 0),
                &Precedes::default(),
            )
            .unwrap();
        let appended = decoded_registry_keys(&kernel.registry().keys_cbor().unwrap());
        assert_eq!(appended, expected(kernel.registry()));
        assert_eq!(appended.len(), listed.len() + 1);
        assert!(appended
            .iter()
            .any(|key| key.0 == definition_hash_of(&custom) && key.1 == "example.keys"));

        let mut shared = fresh_kernel();
        shared
            .append_registry_definitions(
                &[
                    dataset("example.shared"),
                    table_view("example.shared", &[("core.dataset", 1)]),
                ],
                op(1, 1, 0),
                &Precedes::default(),
            )
            .unwrap();
        let conflicting = decoded_registry_keys(&shared.registry().keys_cbor().unwrap());
        assert_eq!(conflicting, expected(shared.registry()));
        assert_eq!(
            conflicting
                .iter()
                .filter(|key| key.1 == "example.shared")
                .count(),
            2,
            "a shared key is listed once for each of its two hashes"
        );
    }

    #[test]
    fn registry_state_round_trips_and_refuses_any_diagnostic_mismatch() {
        // Rule R-i: diagnostics are recomputed from the entries, so a missing, extra,
        // duplicated, or reordered diagnostic is refused with InvalidComponentDefinition.
        let mut kernel = fresh_kernel();
        kernel
            .append_registry_definitions(
                &[
                    dataset("example.shared"),
                    table_view("example.shared", &[("core.dataset", 1)]),
                ],
                op(1, 1, 0),
                &Precedes::default(),
            )
            .unwrap();
        let registry = kernel.registry().clone();
        let state = registry.to_cbor().unwrap();
        let decoded = ComponentRegistry::from_cbor(state.clone()).unwrap();
        assert_eq!(decoded, registry);
        assert_eq!(decoded.to_cbor().unwrap(), state);

        let CborValue::Array(parts) = state else {
            panic!()
        };
        let official = parts[0].clone();
        let CborValue::Array(entries) = parts[1].clone() else {
            panic!()
        };
        let CborValue::Array(diagnostics) = parts[2].clone() else {
            panic!()
        };
        assert_eq!(diagnostics.len(), 2);
        let rebuild = |diagnostics: Vec<CborValue>| {
            CborValue::Array(vec![
                official.clone(),
                CborValue::Array(entries.clone()),
                CborValue::Array(diagnostics),
            ])
        };
        let official_hash =
            CborValue::Bytes(definition_hash_of(&template("core.dataset", 1)).to_vec());
        let mutations = [
            ("missing", rebuild(vec![diagnostics[0].clone()])),
            (
                "extra",
                rebuild(vec![
                    diagnostics[0].clone(),
                    diagnostics[1].clone(),
                    CborValue::Array(vec![official_hash, CborValue::Int(0)]),
                ]),
            ),
            (
                "duplicated",
                rebuild(vec![diagnostics[0].clone(), diagnostics[0].clone()]),
            ),
            (
                "reordered",
                rebuild(vec![diagnostics[1].clone(), diagnostics[0].clone()]),
            ),
            ("none", rebuild(Vec::new())),
        ];
        for (label, state) in mutations {
            assert_eq!(
                ComponentRegistry::from_cbor(state).unwrap_err(),
                CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition),
                "{label} diagnostics are refused"
            );
        }
    }

    #[test]
    fn registry_hash_visibility_follows_rule_r_h_for_each_case() {
        let mut kernel = fresh_kernel();
        let custom = dataset("example.visible");
        let hash = definition_hash_of(&custom);
        let introducer = op(1, 1, 2);
        kernel
            .append_registry_definitions(&[custom], introducer, &Precedes::default())
            .unwrap();
        let registry = kernel.registry();
        let official_hash = definition_hash_of(&template("core.dataset", 1));

        // O hashes are always valid, whatever their provenance list holds.
        assert!(registry.hash_visible(&official_hash, op(9, 1, 0), &Precedes::default()));

        // A later operation of the same change, after the introducer at index 2.
        assert!(registry.hash_visible(&hash, op(1, 1, 3), &Precedes::default()));
        // An earlier operation of the same change is not preceded by the introducer.
        assert!(!registry.hash_visible(&hash, op(1, 1, 1), &Precedes::default()));

        // A causally past introducer from another actor.
        let causally_past = Precedes::with(&[(introducer, op(2, 1, 0))]);
        assert!(registry.hash_visible(&hash, op(2, 1, 0), &causally_past));

        // A concurrent introducer is not usable.
        assert!(!registry.hash_visible(&hash, op(2, 1, 0), &Precedes::default()));
    }

    #[test]
    fn registry_append_refuses_a_reference_to_a_key_no_visible_entry_defines() {
        // Dangling slot keys are refused at admission, so a state that the registry admits can
        // always be snapshotted. RM4.5 R2c: the derived-view profile admits exactly one source
        // target, `core.dataset@1` (rule R-f step 8), so a table view that names another target is
        // refused by the shape rule, before the key is looked up; the key references that remain
        // are the slot keys.
        let mut kernel = fresh_kernel();
        let before = kernel.clone();
        assert_eq!(
            kernel
                .append_registry_definitions(
                    &[table_view("example.view", &[("example.missing", 1)])],
                    op(1, 1, 0),
                    &Precedes::default()
                )
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
        );
        let dangling_holder = vec![holder("example.holder", &[("example.missing", 1)])];
        assert_eq!(
            kernel
                .append_registry_definitions(&dangling_holder, op(1, 1, 0), &Precedes::default())
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
        );
        assert_eq!(kernel, before);

        let mut dangling_slot = generic_template_with_children("example.slotted");
        set(
            &mut dangling_slot,
            &["slots", "children", "allowed_definitions"],
            CanonicalValue::Array(vec![key_value("example.missing", 1)]),
        );
        assert_eq!(
            kernel
                .append_registry_definitions(&[dangling_slot], op(1, 1, 0), &Precedes::default())
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
        );
        assert_eq!(kernel, before);
    }

    #[test]
    fn registry_append_refers_to_a_key_only_through_a_causally_earlier_introducer() {
        // A concurrent introducer of the referenced key does not make the reference visible.
        let introduce_key = dataset("example.key");
        let refer = holder("example.view", &[("example.key", 1)]);
        let concurrent = Precedes::default();
        let mut kernel = fresh_kernel();
        kernel
            .append_registry_definitions(
                std::slice::from_ref(&introduce_key),
                op(1, 1, 0),
                &concurrent,
            )
            .unwrap();
        assert_eq!(
            kernel
                .append_registry_definitions(std::slice::from_ref(&refer), op(2, 1, 0), &concurrent)
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition),
            "a concurrent introducer is not visible"
        );

        let causal = Precedes::with(&[(op(1, 1, 0), op(2, 1, 0))]);
        kernel
            .append_registry_definitions(std::slice::from_ref(&refer), op(2, 1, 0), &causal)
            .expect("a causally earlier introducer is visible");
    }

    #[test]
    fn registry_append_admits_a_reference_to_a_key_its_own_operation_introduces() {
        // Rule R-h: the introducer of a key may be the operation that names it.
        let mut kernel = fresh_kernel();
        let key = dataset("example.key");
        let view = holder("example.view", &[("example.key", 1)]);
        kernel
            .append_registry_definitions(&[key, view], op(1, 1, 0), &Precedes::default())
            .expect("a self-referencing operation is admitted");
        assert_eq!(
            kernel.registry().definitions().count(),
            ComponentRegistry::official().definitions().count() + 2
        );
    }

    #[test]
    fn registry_append_visibility_is_the_same_on_both_arrival_orders() {
        // RM4.4 run 8 (R1): a re-carried hash is a no-op for the definition, but the operation is
        // still subject to the visibility of the keys it names, judged by its own causal past.
        let key = dataset("example.key");
        let view = holder("example.view", &[("example.key", 1)]);
        let c0 = op(1, 1, 0);
        let c1 = op(2, 1, 0);
        let c2 = op(3, 1, 0);
        let causal = Precedes::with(&[(c0, c1)]);

        // Replica A: key at c0, view at c1, then the view again at c2 (a re-carried hash).
        let mut a = fresh_kernel();
        a.append_registry_definitions(std::slice::from_ref(&key), c0, &causal)
            .unwrap();
        a.append_registry_definitions(std::slice::from_ref(&view), c1, &causal)
            .unwrap();
        let a_c2 = a.append_registry_definitions(std::slice::from_ref(&view), c2, &causal);

        // Replica B: the view at c2 first, then the key at c0, then the view at c1.
        let mut b = fresh_kernel();
        let b_c2 = b.append_registry_definitions(std::slice::from_ref(&view), c2, &causal);
        b.append_registry_definitions(std::slice::from_ref(&key), c0, &causal)
            .unwrap();
        b.append_registry_definitions(std::slice::from_ref(&view), c1, &causal)
            .unwrap();

        assert_eq!(
            a_c2, b_c2,
            "c2 is decided by its own causal past on both replicas"
        );
        assert_eq!(
            a_c2.unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition),
            "c0 is concurrent with c2, so the key is not visible to c2"
        );
    }

    #[test]
    fn registry_append_is_atomic_per_operation() {
        // Rule R-f: one refused definition refuses the whole operation, so no earlier
        // definition of the same operation is appended.
        let mut kernel = fresh_kernel();
        let before = kernel.clone();
        // RM4.5 R2c: a dataset template under core.generic.v1 is a valid generic definition, so the
        // refused definition names a profile outside the three.
        let mut unsupported = dataset("example.unsupported");
        set(
            &mut unsupported,
            &["state_profile"],
            text("core.generic.v2"),
        );
        assert!(kernel
            .append_registry_definitions(
                &[dataset("example.valid"), unsupported],
                op(1, 1, 0),
                &Precedes::default()
            )
            .is_err());
        assert_eq!(kernel, before);
    }

    /// A dataset-profile definition whose slots name the given key lists, in order.
    fn dataset_with_slots(type_id: &str, slots: &[&[(String, u64)]]) -> CanonicalValue {
        let mut manifest = template("core.dataset", 1);
        set(&mut manifest, &["type_id"], text(type_id));
        let slot = |allowed: &[(String, u64)]| {
            CanonicalValue::Map(vec![
                (
                    text("allowed_definitions"),
                    CanonicalValue::Array(
                        allowed
                            .iter()
                            .map(|(name, version)| key_value(name, *version))
                            .collect(),
                    ),
                ),
                (text("min"), CanonicalValue::Int(0.into())),
                (text("max"), CanonicalValue::Null),
            ])
        };
        let entries = slots
            .iter()
            .enumerate()
            .map(|(index, allowed)| (text(&format!("slot{index:02}")), slot(allowed)))
            .collect();
        set(&mut manifest, &["slots"], CanonicalValue::Map(entries));
        manifest
    }

    #[test]
    fn value_schema_grammar_boundaries_follow_decision_4() {
        // ADR-0022 decision 4 and schemas/wire-protocol.cddl are the single source of the closed
        // value-schema grammar (RM4.4 run 8, R6). Admission reaches validate_value_schema before the
        // template comparison, so the grammar is tested on the schema itself.
        use serde_json::json;
        let accepts = |value: Json| validate_value_schema(&value, 1).is_ok();
        // record: `open` is true or absent; a false or non-boolean `open` is not in the grammar.
        assert!(accepts(
            json!({"type": "record", "fields": {}, "open": true})
        ));
        assert!(accepts(json!({"type": "record", "fields": {}})));
        assert!(!accepts(
            json!({"type": "record", "fields": {}, "open": false})
        ));
        assert!(!accepts(
            json!({"type": "record", "fields": {}, "open": "yes"})
        ));
        // record field names are tstr, so any text key is a field name.
        assert!(accepts(json!({
            "type": "record",
            "fields": {"Upper-Case 1": {"schema": {"type": "null"}, "optional": false}}
        })));
        // bytes: exact_size is a uint with no cap; max_bytes is capped at 65,536.
        assert!(accepts(json!({"type": "bytes", "exact_size": 65537})));
        assert!(accepts(json!({"type": "bytes", "max_bytes": 65536})));
        assert!(!accepts(json!({"type": "bytes", "max_bytes": 65537})));
        assert!(!accepts(json!({"type": "bytes", "exact_size": -1})));
        // one_of: two or more options, with no upper cap.
        assert!(accepts(json!({
            "type": "one_of",
            "options": (0..65).map(|_| json!({"type": "null"})).collect::<Vec<_>>()
        })));
        assert!(!accepts(
            json!({"type": "one_of", "options": [{"type": "null"}]})
        ));
        // text: max_bytes is capped at 65,536; text formats are not in the grammar yet.
        assert!(accepts(json!({"type": "text", "max_bytes": 65536})));
        assert!(!accepts(json!({"type": "text", "max_bytes": 65537})));
        assert!(!accepts(json!({"type": "text", "format": "any"})));
        // int: signed 64-bit bounds only.
        assert!(accepts(
            json!({"type": "int", "min": i64::MIN, "max": i64::MAX})
        ));
        assert!(!accepts(json!({"type": "int", "min": 1.5})));
    }

    #[test]
    fn manifest_size_limit_counts_canonical_cbor_bytes() {
        // ADR-0022 decision 10: the 64 KiB limit is on the canonical CBOR of a definition, the bytes
        // that its hash covers (rule R-b), not on its JSON text. At the boundary the JSON text is
        // above 64 KiB, and the definition is still admitted because its CBOR is within the limit.
        const LIMIT: usize = 64 * 1024;
        let full: Vec<(String, u64)> = (0..64).map(|i| (format!("example.k-{i:02}"), 1)).collect();
        let definition_with = |extra: usize| {
            let last: Vec<(String, u64)> = full[..extra].to_vec();
            let mut slots: Vec<&[(String, u64)]> = vec![full.as_slice(); 26];
            if extra > 0 {
                slots.push(last.as_slice());
            }
            dataset_with_slots("example.wide", &slots)
        };
        let cbor_size = |extra: usize| {
            encoded_size(&unvalidated_manifest_cbor(&definition_with(extra)).unwrap())
        };
        let json_size = |extra: usize| {
            let json =
                json_from_cbor(canonical_value_to_cbor(&definition_with(extra)).unwrap()).unwrap();
            serde_json::to_vec(&json).unwrap().len()
        };
        let boundary = (1..=64)
            .rev()
            .find(|&extra| cbor_size(extra) <= LIMIT)
            .expect("a boundary inside the range");
        assert!(boundary < 64, "the boundary lies inside the range");
        assert!(cbor_size(boundary + 1) > LIMIT);
        assert!(
            json_size(boundary) > LIMIT,
            "the JSON text is above 64 KiB at the boundary"
        );
        ComponentDefinition::from_manifest(definition_with(boundary))
            .expect("admitted: the canonical CBOR is within 64 KiB");
        assert_eq!(
            ComponentDefinition::from_manifest(definition_with(boundary + 1)).unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::LimitExceeded {
                resource: "manifest bytes",
                actual: cbor_size(boundary + 1),
                maximum: LIMIT,
            })
        );
    }

    /// A dataset-profile definition whose twenty slots each name `keys`. The slots are the only
    /// part of a manifest that may vary, so this is the template-heavy shape of the value budget.
    #[test]
    fn with_appended_shares_untouched_entries() {
        // RM4.4 run 8 (R8a): an append copies the map of entries and clones only the entries it
        // changes. An untouched definition is the same allocation in the predecessor registry.
        let before = ComponentRegistry::official();
        let after = before
            .with_appended(
                &[dataset("example.shared")],
                op(1, 1, 0),
                &Precedes::default(),
            )
            .unwrap();
        let official_dataset = definition_hash_of(&template("core.dataset", 1));
        assert!(before.shares_entry_with(&after, &official_dataset));
        let fresh = definition_hash_of(&dataset("example.shared"));
        assert!(!before.entries.contains_key(&fresh));
    }

    #[test]
    fn registry_budget_admits_1024_definitions_and_refuses_1025_at_admission() {
        // Rule B-4 and decision 10: the decode admits exactly 1,024 definitions.
        let mut kernel = fresh_kernel();
        // The fill is counted from the official set, so the registry holds exactly 1,024.
        let official = ComponentRegistry::official().definitions().count();
        let fill: Vec<CanonicalValue> = (0..1024 - official)
            .map(|index| dataset(&format!("example.budget-{index:04}")))
            .collect();
        kernel
            .append_registry_definitions(&fill, op(1, 1, 0), &Precedes::default())
            .unwrap();
        assert_eq!(kernel.registry().definitions().count(), 1024);
        let state = kernel.registry().to_cbor().unwrap();
        ComponentRegistry::from_cbor(state.clone()).expect("1,024 definitions are admitted");

        // Rule B-1: the registry itself takes the 1,025th definition; only admission refuses it.
        kernel
            .append_registry_definitions(
                &[dataset("example.budget-over")],
                op(1, 1, 1),
                &Precedes::default(),
            )
            .expect("change admission does not check the budget");
        assert_eq!(kernel.registry().definitions().count(), 1025);
        assert!(matches!(
            ComponentRegistry::from_cbor(kernel.registry().to_cbor().unwrap()),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::LimitExceeded {
                    resource: "component definitions",
                    actual: 1025,
                    maximum: 1024,
                }
            ))
        ));
    }

    #[test]
    fn a_decoded_registry_shares_the_official_entries_instead_of_copying_them() {
        // RR1: the state names O by its hash, so a decode must not copy the official definitions.
        let official = ComponentRegistry::official();
        let decoded = ComponentRegistry::from_cbor(official.to_cbor().unwrap()).unwrap();
        assert!(Arc::ptr_eq(&decoded.entries, &official.entries));

        let mut kernel = fresh_kernel();
        kernel
            .append_registry_definitions(
                &[dataset("example.shared-decode")],
                op(1, 1, 0),
                &Precedes::default(),
            )
            .unwrap();
        let carried = ComponentRegistry::from_cbor(kernel.registry().to_cbor().unwrap()).unwrap();
        assert_eq!(&carried, kernel.registry());
        let official_dataset = definition_hash_of(&template("core.dataset", 1));
        assert!(official.shares_entry_with(&carried, &official_dataset));
    }

    #[test]
    fn an_entry_without_provenance_is_refused_before_the_budget_of_the_effective_registry() {
        // Review finding R2: a state past the budget whose entry also lacks provenance is refused
        // for the entry, as the oracle refuses it.
        let mut kernel = fresh_kernel();
        let official = ComponentRegistry::official().definitions().count();
        let fill: Vec<CanonicalValue> = (0..1025 - official)
            .map(|index| dataset(&format!("example.order-{index:04}")))
            .collect();
        kernel
            .append_registry_definitions(&fill, op(1, 1, 0), &Precedes::default())
            .unwrap();
        let mut state = kernel.registry().to_cbor().unwrap();
        assert!(matches!(
            ComponentRegistry::from_cbor(state.clone()),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::LimitExceeded { .. }
            ))
        ));
        let CborValue::Array(parts) = &mut state else {
            panic!("the registry state is an array")
        };
        let CborValue::Array(entries) = &mut parts[1] else {
            panic!("the entries are an array")
        };
        let CborValue::Array(entry) = &mut entries[0] else {
            panic!("an entry is an array")
        };
        entry[2] = CborValue::Array(Vec::new());
        assert!(matches!(
            ComponentRegistry::from_cbor(state),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::InvalidDefinition
            ))
        ));
    }

    #[test]
    fn pinned_definition_resolves_only_the_exact_key_and_hash() {
        // Rule R-c: a pin with the right key and another hash, or the right hash and another
        // key, never resolves to a definition.
        let mut kernel = fresh_kernel();
        let custom = dataset("example.pinned");
        kernel
            .append_registry_definitions(
                std::slice::from_ref(&custom),
                op(1, 1, 0),
                &Precedes::default(),
            )
            .unwrap();
        let hash = definition_hash_of(&custom);
        let registry = kernel.registry();
        let envelope =
            |key: ComponentDefinitionKey, definition_hash: [u8; 32]| ComponentEnvelopeV1 {
                component_id: ComponentId::from_bytes([7; 16]),
                definition: key,
                state_scope_id: ScopeId::from_bytes([0; 16]),
                created_by: op(1, 1, 0),
                definition_hash,
                durable_state: BTreeMap::new(),
                owned_resources: BTreeMap::new(),
                references: BTreeMap::new(),
                extensions: BTreeMap::new(),
            };
        let key = official_key("example.pinned", 1);
        assert!(registry
            .pinned_definition(&envelope(key.clone(), hash))
            .is_ok());
        assert!(registry
            .pinned_definition(&envelope(key, [0xee; 32]))
            .is_err());
        assert!(registry
            .pinned_definition(&envelope(official_key("core.dataset", 1), hash))
            .is_err());
    }
}

#[cfg(test)]
mod generic_profile_tests {
    //! ADR-0022 decisions 4 and 5 and rule R-f steps 1 to 8 for the three profiles of RM4.5 R1.
    //! Each refusal names the rule it enforces. The legacy typed profiles keep their template
    //! admission until RM4.5 R2 re-expresses the official registry O.
    use super::*;
    use collab_types::{CanonicalValue, CollabError, ComponentKernelError};
    use serde_json::json;

    /// A manifest edit of one generated case.
    type Mutation = Box<dyn Fn(&mut Json)>;

    fn manifest(value: Json) -> CanonicalValue {
        canonical_value_from_cbor(json_to_cbor(&value).unwrap()).unwrap()
    }

    fn generic_json(type_id: &str) -> Json {
        json!({
            "manifest_format": 1,
            "type_id": type_id,
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "fields": {
                "title": {"kind": "profile_state", "state_class": "replicated", "required": true,
                          "immutable": false, "value_schema": {"type": "text", "max_bytes": 256}},
                "tags": {"kind": "profile_map", "state_class": "replicated", "required": false,
                         "key_schema": {"type": "text", "max_bytes": 64},
                         "value_schema": {"type": "int", "min": 0, "max": 9}},
                "body": {"kind": "owned_resource", "state_class": "replicated", "required": true,
                         "primitive": "RText", "text_policy": "rich"},
                "notes": {"kind": "owned_resource", "state_class": "replicated", "required": false,
                          "primitive": "RText", "text_policy": "plain"},
                "link": {"kind": "reference", "state_class": "replicated", "required": false,
                         "target_definitions": [{"type_id": "core.paragraph", "schema_version": 2}],
                         "integrity": "soft_loadable", "scope_policy": "same_document", "immutable": false},
                "cache": {"kind": "local", "state_class": "derived", "required": false}
            },
            "slots": {},
            "commands": [{"name": "set_title", "runtime_command": "SetField", "atomic": true}],
            "anchors": ["text_point", "text_range"],
            "capabilities": ["core.text-input"],
            "migration_policy": "explicit_only"
        })
    }

    fn dataset_v3_json(type_id: &str) -> Json {
        json!({
            "manifest_format": 1,
            "type_id": type_id,
            "schema_version": 1,
            "state_profile": "core.dataset.v3",
            "fields": {
                "columns": {"kind": "profile_state", "state_class": "replicated", "required": true,
                    "immutable": true, "value_schema": {"type": "array", "max_items": 256,
                        "items": {"type": "record", "fields": {
                            "field_id": {"schema": {"type": "text", "max_bytes": 64}, "optional": false},
                            "type": {"schema": {"type": "text", "enum": ["text", "int"]}, "optional": false}
                        }}}},
                "cells": {"kind": "profile_map", "state_class": "replicated", "required": false,
                    "key_schema": {"type": "text", "max_bytes": 266},
                    "value_schema": {"type": "one_of", "options": [
                        {"type": "text", "max_bytes": 65536},
                        {"type": "int", "min": i64::MIN, "max": i64::MAX}]}}
            },
            "slots": {},
            "commands": [{"name": "create", "runtime_command": "CreateComponent", "atomic": true}],
            "anchors": [],
            "capabilities": [],
            "migration_policy": "explicit_only"
        })
    }

    fn derived_view_json(type_id: &str) -> Json {
        json!({
            "manifest_format": 1,
            "type_id": type_id,
            "schema_version": 1,
            "state_profile": "core.derived-view.v1",
            "fields": {
                "source": {"kind": "reference", "state_class": "replicated", "required": true,
                    "target_definitions": [{"type_id": "core.dataset", "schema_version": 1}],
                    "integrity": "strong_local", "scope_policy": "same_scope", "immutable": true},
                "projection": {"kind": "local", "state_class": "derived", "required": false}
            },
            "slots": {},
            "commands": [{"name": "create", "runtime_command": "CreateComponent", "atomic": true}],
            "anchors": [],
            "capabilities": ["core.dataset-view"],
            "migration_policy": "explicit_only"
        })
    }

    /// Any refusal: the grammar classes (InvalidDefinition) and the limit classes both count.
    fn refused(value: Json) -> bool {
        ComponentDefinition::from_manifest(manifest(value)).is_err()
    }

    /// Steps into one path segment: an index for arrays, a key otherwise.
    fn step<'a>(value: &'a mut Json, key: &str) -> &'a mut Json {
        match key.parse::<usize>() {
            Ok(index) => &mut value[index],
            Err(_) => &mut value[key],
        }
    }

    fn set(value: &mut Json, path: &[&str], replacement: Json) {
        let mut current = value;
        for key in &path[..path.len() - 1] {
            current = step(current, key);
        }
        *step(current, path[path.len() - 1]) = replacement;
    }

    fn remove(value: &mut Json, path: &[&str]) {
        let mut current = value;
        for key in &path[..path.len() - 1] {
            current = &mut current[*key];
        }
        current
            .as_object_mut()
            .unwrap()
            .remove(path[path.len() - 1]);
    }

    #[test]
    fn generic_profile_manifest_is_admitted_with_its_fields() {
        let definition =
            ComponentDefinition::from_manifest(manifest(generic_json("com.example.card")))
                .expect("core.generic.v1 is admitted for definitions appended by 131");
        assert_eq!(definition.profile(), ComponentProfile::Generic);
        assert_eq!(definition.state_profile_id(), "core.generic.v1");
        assert_eq!(definition.fields().len(), 6);
    }

    #[test]
    fn registry_append_profile_field_grammar() {
        // Valid as a baseline.
        assert!(
            ComponentDefinition::from_manifest(manifest(generic_json("com.example.card"))).is_ok()
        );
        let cases: Vec<(&str, Mutation)> = vec![
            (
                "owned field without text_policy",
                Box::new(|v| remove(v, &["fields", "body", "text_policy"])),
            ),
            (
                "text_policy outside rich and plain",
                Box::new(|v| set(v, &["fields", "body", "text_policy"], json!("bold"))),
            ),
            (
                "profile_state without immutable",
                Box::new(|v| remove(v, &["fields", "title", "immutable"])),
            ),
            (
                "profile_map that is required",
                Box::new(|v| set(v, &["fields", "tags", "required"], json!(true))),
            ),
            (
                "profile_map key beyond 512 bytes",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "tags", "key_schema", "max_bytes"],
                        json!(513),
                    )
                }),
            ),
            (
                "reference integrity outside the closed set",
                Box::new(|v| set(v, &["fields", "link", "integrity"], json!("weak"))),
            ),
            (
                "local state class outside the closed set",
                Box::new(|v| set(v, &["fields", "cache", "state_class"], json!("global"))),
            ),
            (
                "unknown field kind",
                Box::new(|v| set(v, &["fields", "cache", "kind"], json!("computed"))),
            ),
            (
                "field name with a dot",
                Box::new(|v| {
                    let field = v["fields"]["cache"].clone();
                    v["fields"].as_object_mut().unwrap().remove("cache");
                    v["fields"]["a.b"] = field;
                }),
            ),
            (
                "extra key on a field",
                Box::new(|v| set(v, &["fields", "title", "default"], json!("x"))),
            ),
            (
                "typed runtime command on a generic profile",
                Box::new(|v| {
                    set(
                        v,
                        &["commands", "0", "runtime_command"],
                        json!("CreateTextBlock"),
                    )
                }),
            ),
            (
                "unknown anchor family",
                Box::new(|v| set(v, &["anchors"], json!(["text_word"]))),
            ),
            (
                "capability outside the identifier grammar",
                Box::new(|v| set(v, &["capabilities"], json!(["Core.Input"]))),
            ),
            (
                "migration policy other than explicit_only",
                Box::new(|v| set(v, &["migration_policy"], json!("auto"))),
            ),
            (
                "more than 256 fields",
                Box::new(|v| {
                    for index in 0..256 {
                        v["fields"][format!("f{index}")] = v["fields"]["cache"].clone();
                    }
                }),
            ),
        ];
        for (name, mutate) in cases {
            let mut value = generic_json("com.example.card");
            mutate(&mut value);
            assert!(refused(value), "R-f step 1 and grammar refuse: {name}");
        }
    }

    #[test]
    fn generic_profile_owned_fields_are_bounded_at_64() {
        let mut value = generic_json("com.example.card");
        for index in 0..65 {
            value["fields"][format!("text{index}")] = json!({"kind": "owned_resource",
                "state_class": "replicated", "required": false, "primitive": "RText", "text_policy": "rich"});
        }
        assert!(
            refused(value),
            "decision 5: owned_resource is at most 64 per component"
        );
    }

    #[test]
    fn registry_append_dataset_v3_shape() {
        assert!(
            ComponentDefinition::from_manifest(manifest(dataset_v3_json("com.example.table")))
                .is_ok()
        );
        let cases: Vec<(&str, Mutation)> = vec![
            (
                "no columns field",
                Box::new(|v| remove(v, &["fields", "columns"])),
            ),
            (
                "no cells field",
                Box::new(|v| remove(v, &["fields", "cells"])),
            ),
            (
                "an extra profile_state field",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "notes"],
                        json!({"kind": "profile_state", "state_class": "replicated", "required": false, "immutable": false, "value_schema": {"type": "text", "max_bytes": 8}}),
                    )
                }),
            ),
            (
                "columns that are not immutable",
                Box::new(|v| set(v, &["fields", "columns", "immutable"], json!(false))),
            ),
            (
                "columns with another type",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "columns", "value_schema", "max_items"],
                        json!(255),
                    )
                }),
            ),
            (
                "cells with a key beyond 266 bytes",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "cells", "key_schema", "max_bytes"],
                        json!(267),
                    )
                }),
            ),
            (
                "cells value without the one_of of text and int",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "cells", "value_schema"],
                        json!({"type": "int"}),
                    )
                }),
            ),
            (
                "cells int without the signed 64-bit bounds",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "cells", "value_schema"],
                        json!({"type": "one_of", "options": [
                            {"type": "text", "max_bytes": 65536}, {"type": "int"}]}),
                    )
                }),
            ),
            (
                "a reference field beside the dataset fields",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "other"],
                        json!({"kind": "reference", "state_class": "replicated", "required": false, "target_definitions": [{"type_id": "core.dataset", "schema_version": 1}], "integrity": "strong_local", "scope_policy": "same_scope", "immutable": true}),
                    )
                }),
            ),
        ];
        for (name, mutate) in cases {
            let mut value = dataset_v3_json("com.example.table");
            mutate(&mut value);
            assert!(refused(value), "R-f step 8 refuses core.dataset.v3: {name}");
        }
    }

    #[test]
    fn registry_append_derived_view_shape() {
        assert!(
            ComponentDefinition::from_manifest(manifest(derived_view_json("com.example.view")))
                .is_ok()
        );
        let cases: Vec<(&str, Mutation)> = vec![
            (
                "source integrity soft_loadable",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "source", "integrity"],
                        json!("soft_loadable"),
                    )
                }),
            ),
            (
                "source scope same_document",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "source", "scope_policy"],
                        json!("same_document"),
                    )
                }),
            ),
            (
                "source not immutable",
                Box::new(|v| set(v, &["fields", "source", "immutable"], json!(false))),
            ),
            (
                "source targets core.dataset@2",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "source", "target_definitions"],
                        json!([{"type_id": "core.dataset", "schema_version": 2}]),
                    )
                }),
            ),
            (
                "source renamed",
                Box::new(|v| {
                    let field = v["fields"]["source"].clone();
                    v["fields"].as_object_mut().unwrap().remove("source");
                    v["fields"]["origin"] = field;
                }),
            ),
            (
                "a second reference field",
                Box::new(|v| {
                    set(
                        v,
                        &["fields", "second"],
                        json!({"kind": "reference", "state_class": "replicated", "required": false, "target_definitions": [{"type_id": "core.dataset", "schema_version": 1}], "integrity": "strong_local", "scope_policy": "same_scope", "immutable": true}),
                    )
                }),
            ),
            (
                "no source field",
                Box::new(|v| remove(v, &["fields", "source"])),
            ),
        ];
        for (name, mutate) in cases {
            let mut value = derived_view_json("com.example.view");
            mutate(&mut value);
            assert!(
                refused(value),
                "R-f step 8 refuses core.derived-view.v1: {name}"
            );
        }
    }

    #[test]
    fn registry_append_refuses_profile_outside_the_three() {
        for profile in ["core.generic.v2", "core.dataset.v4", "example.profile.v1"] {
            let mut value = generic_json("com.example.card");
            set(&mut value, &["state_profile"], json!(profile));
            assert_eq!(
                ComponentDefinition::from_manifest(manifest(value)),
                Err(CollabError::ComponentKernel(
                    ComponentKernelError::UnsupportedStateProfile
                )),
                "R-f step 2: {profile}"
            );
        }
    }
}

#[cfg(test)]
mod r2b_text_block_registry_tests {
    //! RM4.5 R2b (failure list H1 and H17): paragraphs and headings are `core.generic.v1`
    //! definitions of the official set O, and the typed text-block profile is no longer admitted.
    use super::*;
    use collab_types::{CanonicalValue, CollabError, ComponentKernelError};
    use serde_json::json;

    fn key(type_id: &str, schema_version: u32) -> ComponentDefinitionKey {
        ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version,
        }
    }

    fn text_field() -> ComponentFieldSpec {
        ComponentFieldSpec {
            required: true,
            kind: ComponentFieldKind::OwnedResource {
                text_policy: TextPolicy::rich_all(),
            },
        }
    }

    #[test]
    fn official_text_blocks_are_generic_v1() {
        let registry = ComponentRegistry::official();
        let paragraph = registry.definition(&key("core.paragraph", 1)).unwrap();
        assert_eq!(paragraph.profile(), ComponentProfile::Generic);
        assert!(paragraph.slots().is_empty());
        // The text, the four block styles, and the seven list fields (ADR-0023 decisions 3 and 4).
        assert_eq!(paragraph.fields().len(), 12);
        assert_eq!(paragraph.fields()["text"], text_field());

        let heading = registry.definition(&key("core.heading", 1)).unwrap();
        assert_eq!(heading.profile(), ComponentProfile::Generic);
        assert!(heading.slots().is_empty());
        assert_eq!(heading.fields().len(), 13);
        assert_eq!(heading.fields()["text"], text_field());
        assert_eq!(
            heading.fields()["level"],
            ComponentFieldSpec {
                required: true,
                kind: ComponentFieldKind::ProfileState {
                    immutable: false,
                    unique_among_siblings: false,
                    value_schema: json!({"type": "int", "min": 1, "max": 6}),
                },
            }
        );

        // ADR-0023 decisions 3 and 4: the block styles and the list fields are optional fields.
        for name in [
            "text_align",
            "line_height",
            "indent",
            "text_indent",
            "list_type",
            "list_style",
            "list_id",
            "list_start",
            "list_restart",
            "checked",
            "list_levels",
        ] {
            assert!(!paragraph.fields()[name].required, "paragraph {name}");
            assert!(!heading.fields()[name].required, "heading {name}");
        }
        for type_id in ["core.paragraph", "core.heading"] {
            assert!(
                registry.definition(&key(type_id, 2)).is_err(),
                "{type_id}@2 is no longer official"
            );
        }
    }

    #[test]
    fn a_definition_written_as_json_becomes_the_manifest_value_of_operation_131() {
        let registry = ComponentRegistry::official();
        let paragraph = registry.definition(&key("core.paragraph", 1)).unwrap();
        let json = json_from_cbor(canonical_value_to_cbor(&paragraph.manifest().unwrap()).unwrap())
            .unwrap();
        let value = ComponentDefinition::manifest_from_json(&json).unwrap();
        assert_eq!(value, paragraph.manifest().unwrap());
        assert_eq!(
            ComponentDefinition::from_manifest(value).unwrap().hash(),
            paragraph.hash()
        );
        // A manifest outside the closed grammar is refused.
        assert!(ComponentDefinition::manifest_from_json(&json!({"type_id": "example.x"})).is_err());
    }

    #[test]
    fn registry_append_refuses_text_block_profile() {
        // Rule R-f step 2: the typed profile identifier is not one of the three profiles.
        let value = json!({
            "manifest_format": 1,
            "type_id": "com.example.note",
            "schema_version": 1,
            "state_profile": "core.text-block.v1",
            "fields": {
                "text": {"kind": "owned_resource", "state_class": "replicated",
                         "required": true, "primitive": "RText", "text_policy": "rich"}
            },
            "slots": {},
            "commands": [],
            "anchors": [],
            "capabilities": [],
            "migration_policy": "explicit_only"
        });
        let manifest: CanonicalValue =
            canonical_value_from_cbor(json_to_cbor(&value).unwrap()).unwrap();
        assert_eq!(
            ComponentDefinition::from_manifest(manifest),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::UnsupportedStateProfile
            ))
        );
    }
}

#[cfg(test)]
mod r2c_dataset_registry_tests {
    //! RM4.5 R2c (failure list N1 to N3): the official dataset and view definitions are on the
    //! generic profiles, the executed profile set is the three generic profiles, and the legacy
    //! typed profile identifiers are refused at operation 131.
    use super::*;
    use collab_types::{CanonicalValue, CollabError, ComponentKernelError};
    use serde_json::json;

    fn key(type_id: &str, schema_version: u32) -> ComponentDefinitionKey {
        ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version,
        }
    }

    fn profile_state(immutable: bool, value_schema: Json) -> ComponentFieldSpec {
        ComponentFieldSpec {
            required: true,
            kind: ComponentFieldKind::ProfileState {
                immutable,
                unique_among_siblings: false,
                value_schema,
            },
        }
    }

    fn source_reference() -> ComponentFieldSpec {
        ComponentFieldSpec {
            required: true,
            kind: ComponentFieldKind::Reference {
                targets: vec![key("core.dataset", 1)],
                integrity: ReferenceIntegrity::StrongLocal,
                scope_policy: ReferenceScope::SameScope,
                immutable: true,
            },
        }
    }

    #[test]
    fn official_dataset_and_views_are_generic_profiles() {
        let registry = ComponentRegistry::official();
        let dataset = registry.definition(&key("core.dataset", 1)).unwrap();
        assert_eq!(dataset.profile(), ComponentProfile::DatasetV3);
        assert_eq!(dataset.fields().len(), 2);
        assert_eq!(
            dataset.fields()["columns"],
            profile_state(
                true,
                json!({"type": "array", "max_items": 256, "items": {"type": "record", "fields": {
                    "field_id": {"schema": {"type": "text", "max_bytes": 64}, "optional": false},
                    "type": {"schema": {"type": "text", "enum": ["text", "int"]}, "optional": false}
                }}})
            )
        );
        assert_eq!(
            dataset.fields()["cells"],
            ComponentFieldSpec {
                required: false,
                kind: ComponentFieldKind::ProfileMap {
                    key_schema: json!({"type": "text", "max_bytes": 266}),
                    value_schema: json!({"type": "one_of", "options": [
                        {"type": "text", "max_bytes": 65536},
                        {"type": "int", "min": i64::MIN, "max": i64::MAX}]}),
                },
            }
        );
        assert!(dataset.slots().is_empty());

        let table = registry.definition(&key("core.table-view", 1)).unwrap();
        assert_eq!(table.profile(), ComponentProfile::DerivedView);
        assert_eq!(table.fields()["source"], source_reference());
        assert!(table.slots().is_empty());

        let chart = registry.definition(&key("core.chart-view", 1)).unwrap();
        assert_eq!(chart.profile(), ComponentProfile::DerivedView);
        assert_eq!(chart.fields()["source"], source_reference());
        for field in ["label_field", "value_field"] {
            assert_eq!(
                chart.fields()[field],
                profile_state(true, json!({"type": "text", "max_bytes": 64})),
                "{field} is an immutable required text naming a column (ADR-0023 rule V2)"
            );
        }
        for definition in [dataset, table, chart] {
            assert!(
                ["core.dataset.v3", "core.derived-view.v1"]
                    .contains(&definition.state_profile_id()),
                "no legacy profile identifier remains in an official definition"
            );
        }
    }

    #[test]
    fn state_profile_ids_are_the_three_generic_profiles() {
        assert_eq!(
            STATE_PROFILE_IDS.as_slice(),
            ["core.dataset.v3", "core.derived-view.v1", "core.generic.v1"].as_slice()
        );
        let registry = ComponentRegistry::official();
        assert_eq!(
            registry.state_profile_ids(),
            vec!["core.dataset.v3", "core.derived-view.v1", "core.generic.v1"],
            "the official registry uses all three executed profiles (rule H3)"
        );
    }

    fn legacy(profile: &str) -> CanonicalValue {
        let value = json!({
            "manifest_format": 1,
            "type_id": "com.example.legacy",
            "schema_version": 1,
            "state_profile": profile,
            "fields": {
                "fields": {"kind": "profile_state", "state_class": "replicated", "required": true,
                           "immutable": true, "value_schema": {"type": "any"}},
                "registers": {"kind": "profile_state", "state_class": "replicated",
                              "required": true, "immutable": false, "value_schema": {"type": "any"}}
            },
            "slots": {},
            "commands": [],
            "anchors": [],
            "capabilities": [],
            "migration_policy": "explicit_only"
        });
        canonical_value_from_cbor(json_to_cbor(&value).unwrap()).unwrap()
    }

    #[test]
    fn create_generic_refuses_an_identity_that_exists() {
        // ADR-0022 rule C1: a derived identity that is already in use is refused. Through the
        // runtime the identity can only be reached by applying the same operation, so the guard is
        // checked on the store: a second creation under one operation is refused, and the first
        // component is unchanged.
        use collab_text::NoCausalContext;
        use collab_types::ComponentCreate;
        let mut kernel = ComponentKernelMetadata::default();
        let registry = ComponentRegistry::official();
        let definition = registry.definition(&key("core.dataset", 1)).unwrap();
        let create = ComponentCreate {
            definition: collab_types::PinnedDefinitionKey {
                type_id: "core.dataset".into(),
                schema_version: 1,
                definition_hash: definition.hash(),
            },
            initial_fields: BTreeMap::from([(
                "columns".to_owned(),
                CanonicalValue::Array(Vec::new()),
            )]),
            references: BTreeMap::new(),
        };
        let at = OperationId::new(ActorId::from_bytes([1; 16]), 1, 0).unwrap();
        kernel
            .create_generic(&create, at, ScopeId::default(), &NoCausalContext)
            .unwrap();
        let before = kernel.clone();
        assert_eq!(
            kernel
                .create_generic(&create, at, ScopeId::default(), &NoCausalContext)
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidEnvelope)
        );
        assert_eq!(kernel, before);
    }

    #[test]
    fn registry_append_refuses_the_legacy_typed_profiles() {
        // N3: the four typed identifiers are not among the three profiles (rule R-f step 2).
        for profile in [
            "core.dataset.v2",
            "core.table-view.v1",
            "core.chart-view.v1",
            "core.text-block.v1",
        ] {
            assert_eq!(
                ComponentDefinition::from_manifest(legacy(profile)),
                Err(CollabError::ComponentKernel(
                    ComponentKernelError::UnsupportedStateProfile
                )),
                "{profile} is refused"
            );
        }
    }
}

#[cfg(test)]
mod staged_change_tests {
    //! RM4.6 P3 (BK5): the stage of a kernel. A stage written in place (a commit, an undo, a remote
    //! apply) is undone by `abort_window`, and a stage held apart (a transaction, a silent batch) is
    //! mounted for one step and installed by `absorb`.
    use super::*;
    use collab_text::NoCausalContext;
    use collab_types::{ComponentCreate, ComponentPlacementOp, PinnedDefinitionKey};

    fn op(sequence: u64, index: u32) -> OperationId {
        OperationId::new(ActorId::from_bytes([1; 16]), sequence, index).unwrap()
    }

    fn pinned(type_id: &str) -> PinnedDefinitionKey {
        let key = ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
        };
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: ComponentRegistry::official()
                .definition(&key)
                .unwrap()
                .hash(),
        }
    }

    fn paragraph(kernel: &mut ComponentKernelMetadata, at: OperationId) -> ComponentId {
        kernel
            .create_generic(
                &ComponentCreate {
                    definition: pinned("core.paragraph"),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
                at,
                ScopeId::default(),
                &NoCausalContext,
            )
            .unwrap()
            .component_id
    }

    fn attach(kernel: &mut ComponentKernelMetadata, component: ComponentId, at: OperationId) {
        let placement = ComponentPlacementOp {
            component_id: component,
            action: PlacementAction::Attach {
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        };
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: at,
                    component_id: placement.component_id,
                    action: placement.action,
                },
                &NoCausalContext,
            )
            .unwrap();
    }

    #[test]
    fn an_aborted_stage_leaves_the_kernel_as_it_was_and_a_committed_stage_keeps_every_write() {
        let mut kernel = ComponentKernelMetadata::default();
        let first = paragraph(&mut kernel, op(1, 0));
        attach(&mut kernel, first, op(1, 1));
        // A stage starts from flat stores, as a runtime's kernel is.
        kernel.flatten_layers();
        let before = kernel.clone();
        let state_before = kernel
            .placement_children(&PlacementTarget::ScopeRoot)
            .unwrap()
            .to_vec();

        // A stage that creates a component, places it, creates a root text, and appends a
        // definition, then is refused.
        kernel.begin_window();
        let second = paragraph(&mut kernel, op(2, 0));
        attach(&mut kernel, second, op(2, 1));
        kernel.create_root_text(op(2, 2)).unwrap();
        assert_eq!(
            kernel
                .placement_children(&PlacementTarget::ScopeRoot)
                .unwrap()
                .len(),
            2
        );
        kernel.abort_window(&NoCausalContext).unwrap();
        assert_eq!(
            kernel, before,
            "the stores, the registry, and the reducer are as they were"
        );
        assert_eq!(
            kernel
                .placement_children(&PlacementTarget::ScopeRoot)
                .unwrap(),
            state_before.as_slice()
        );
        assert!(kernel.generic_component(second).is_none());

        // The same stage, kept.
        kernel.begin_window();
        let second = paragraph(&mut kernel, op(2, 0));
        attach(&mut kernel, second, op(2, 1));
        kernel.commit_window();
        assert!(kernel.generic_component(second).is_some());
        assert_eq!(
            kernel
                .placement_children(&PlacementTarget::ScopeRoot)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(kernel.lifecycle_counts(), Some((2, 0)));
    }

    #[test]
    fn a_mounted_transaction_sees_its_writes_and_the_base_never_does_until_absorbed() {
        let mut kernel = ComponentKernelMetadata::default();
        let first = paragraph(&mut kernel, op(1, 0));
        attach(&mut kernel, first, op(1, 1));
        kernel.flatten_layers();
        let before = kernel.clone();

        let mut layers = KernelLayers::default();
        // The transaction forks the reducer before its first placement.
        kernel.fork_placement(&mut layers);
        assert!(layers.has_placement_fork());
        let mounted = kernel.mount(&mut layers);
        let second = paragraph(&mut kernel, op(2, 0));
        attach(&mut kernel, second, op(2, 1));
        assert!(kernel.generic_component(second).is_some());
        assert_eq!(
            kernel
                .placement_children(&PlacementTarget::ScopeRoot)
                .unwrap()
                .len(),
            2
        );
        kernel.unmount(&mut layers, mounted);

        // Unmounted, the kernel is exactly what it was: the transaction's writes live in its layers.
        assert_eq!(kernel, before);
        assert!(kernel.generic_component(second).is_none());
        assert_eq!(
            kernel
                .placement_children(&PlacementTarget::ScopeRoot)
                .unwrap()
                .len(),
            1
        );

        // Mounted again, the writes are back.
        let mounted = kernel.mount(&mut layers);
        assert!(kernel.generic_component(second).is_some());
        kernel.unmount(&mut layers, mounted);

        // Absorbed, they are the kernel's.
        kernel.absorb(layers);
        assert!(kernel.generic_component(second).is_some());
        assert_eq!(
            kernel
                .placement_children(&PlacementTarget::ScopeRoot)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn an_aborted_stage_clears_active_placement_delta_tracker() {
        let mut kernel = ComponentKernelMetadata::default();
        let first = paragraph(&mut kernel, op(1, 0));
        attach(&mut kernel, first, op(1, 1));
        kernel.flatten_layers();

        // (a) Early error path: begin_placement_delta() called inside a window before any
        // placement operation lands, then abort_window() runs without take_placement_delta().
        kernel.begin_window();
        kernel.begin_placement_delta();
        kernel.abort_window(&NoCausalContext).unwrap();

        // Subsequent untracked placement must not observe a stale tracker left behind by the
        // aborted window.
        let second = paragraph(&mut kernel, op(2, 0));
        attach(&mut kernel, second, op(2, 1));
        assert_eq!(
            kernel.take_placement_delta(),
            PlacementDelta::default(),
            "abort_window must clear an active placement delta tracker even with zero placed ops"
        );
        kernel.flatten_layers();

        // (b) Placement ops landed inside the window while delta tracking was active, then
        // abort_window() runs without calling take_placement_delta().
        kernel.begin_window();
        kernel.begin_placement_delta();
        let third = paragraph(&mut kernel, op(3, 0));
        attach(&mut kernel, third, op(3, 1));
        kernel.abort_window(&NoCausalContext).unwrap();

        let fourth = paragraph(&mut kernel, op(4, 0));
        attach(&mut kernel, fourth, op(4, 1));
        assert_eq!(
            kernel.take_placement_delta(),
            PlacementDelta::default(),
            "abort_window must clear an active placement delta tracker after rolling back ops"
        );
    }
}

#[cfg(test)]
mod generic_command_tests {
    use super::*;

    #[test]
    fn the_generic_vocabulary_holds_only_implemented_commands() {
        // ADR-0022 decision 5: every command of the generic table has an operation.
        assert_eq!(GENERIC_COMMANDS.len(), 16);
        for name in GENERIC_COMMANDS {
            assert!(generic_command_is_implemented(name), "{name}");
        }
        // The suggestion commands of the deferred ADR-0024 decision 6 are not in the vocabulary.
        for name in ["ProposeSuggestion", "ProposeFieldValue", "DecideSuggestion"] {
            assert!(!GENERIC_COMMANDS.contains(&name), "{name}");
            assert!(!generic_command_is_implemented(name), "{name}");
        }
        // A name outside the generic table is not a generic command.
        assert!(!generic_command_is_implemented("CreateTextBlock"));
    }
}

#[cfg(test)]
mod text_format_tests {
    use super::*;
    use serde_json::json;

    fn all(format: &str, texts: &[&str], expected: bool) {
        for text in texts {
            assert_eq!(
                text_matches_format(format, text),
                expected,
                "{format}: {text:?}"
            );
        }
    }

    #[test]
    fn each_text_format_follows_its_rule() {
        all(
            "decimal",
            &["0", "7", "10", "0.5", "12.25", "100.001"],
            true,
        );
        all(
            "decimal",
            &[
                "", "00", "01", "1.", ".5", "1.50", "0.0", "-1", "+1", "1e3", "1,5", " 1", "1 ",
            ],
            false,
        );
        all("positive_decimal", &["1", "0.5", "12.25", "0.001"], true);
        all(
            "positive_decimal",
            &["0", "0.0", "00.5", "-1", "1.0", ""],
            false,
        );
        all(
            "signed_decimal",
            &["1", "-1", "0.5", "-0.5", "-12.25"],
            true,
        );
        all(
            "signed_decimal",
            &["0", "-0", "--1", "+1", "-", "1e3", "-1.0", ""],
            false,
        );
        all("decimal_percent", &["0%", "50%", "33.3%"], true);
        all(
            "decimal_percent",
            &["50", "%", "50%%", "-5%", "050%", "5.0%", ""],
            false,
        );
        let sixty_four = "x".repeat(64);
        let sixty_five = "x".repeat(65);
        all(
            "ascii",
            &[" ", "#ff00aa", "rgb(1, 2, 3)", &sixty_four],
            true,
        );
        all("ascii", &["", "\t", "\u{7f}", "é", &sixty_five], false);
        all("ascii_token", &["a", "note-1", "~!@", &sixty_four], true);
        all("ascii_token", &["", " ", "a b", "é", &sixty_five], false);
        // A format outside the closed set matches nothing.
        all("hex_color", &["#fff"], false);
    }

    #[test]
    fn a_text_schema_accepts_only_a_closed_format() {
        for format in TEXT_FORMATS {
            assert!(validate_value_schema(&json!({"type": "text", "format": format}), 0).is_ok());
        }
        assert!(validate_value_schema(
            &json!({"type": "text", "max_bytes": 16, "format": "positive_decimal"}),
            0
        )
        .is_ok());
        assert!(validate_value_schema(&json!({"type": "text", "format": "hex_color"}), 0).is_err());
        assert!(validate_value_schema(&json!({"type": "text", "format": 1}), 0).is_err());
        assert!(validate_value_schema(&json!({"type": "int", "format": "decimal"}), 0).is_err());
    }

    #[test]
    fn a_text_value_is_checked_against_the_format_of_its_schema() {
        use collab_types::CanonicalValue;
        let schema = json!({"type": "text", "format": "decimal_percent"});
        let text = |value: &str| CanonicalValue::Text(value.into());
        assert!(generic::value_matches_schema(&text("50%"), &schema));
        assert!(!generic::value_matches_schema(&text("50"), &schema));
        assert!(!generic::value_matches_schema(&text("5.0%"), &schema));
        // A schema without a format accepts what it accepted before.
        assert!(generic::value_matches_schema(
            &text("5.0%"),
            &json!({"type": "text", "max_bytes": 8})
        ));
    }
}

#[cfg(test)]
mod registry_reference_tests {
    use super::*;

    fn bytes_of(value: &CborValue) -> Vec<u8> {
        collab_codec::encode(value).unwrap()
    }

    fn parts_of(registry: &ComponentRegistry) -> Vec<CborValue> {
        match registry.to_cbor().unwrap() {
            CborValue::Array(parts) => parts,
            _ => panic!("the registry state is an array"),
        }
    }

    #[test]
    fn the_official_registry_is_encoded_as_a_reference() {
        let parts = parts_of(&ComponentRegistry::official());
        assert_eq!(parts.len(), 3);
        assert_eq!(
            bytes_of(&parts[0]),
            bytes_of(&CborValue::Bytes(official_registry_sha256().to_vec()))
        );
        assert_eq!(bytes_of(&parts[1]), bytes_of(&CborValue::Array(Vec::new())));
        assert_eq!(bytes_of(&parts[2]), bytes_of(&CborValue::Array(Vec::new())));
        // The whole state of an untouched document registry is under 64 bytes.
        assert!(bytes_of(&CborValue::Array(parts.clone())).len() < 64);
        // It decodes to the official registry and encodes to the same bytes.
        let decoded = ComponentRegistry::from_cbor(CborValue::Array(parts.clone())).unwrap();
        assert_eq!(
            bytes_of(&decoded.to_cbor().unwrap()),
            bytes_of(&CborValue::Array(parts))
        );
        assert_eq!(
            decoded.entries.len(),
            ComponentRegistry::official().entries.len()
        );
    }

    #[test]
    fn another_official_value_is_a_registry_mismatch() {
        let mut parts = parts_of(&ComponentRegistry::official());
        let mut other = official_registry_sha256();
        other[0] ^= 0x01;
        parts[0] = CborValue::Bytes(other.to_vec());
        assert_eq!(
            ComponentRegistry::from_cbor(CborValue::Array(parts)).err(),
            Some(Error::RegistryMismatch.into())
        );
        // A value that is not 32 bytes is structurally invalid.
        let mut short = parts_of(&ComponentRegistry::official());
        short[0] = CborValue::Bytes(vec![0; 31]);
        assert_eq!(
            ComponentRegistry::from_cbor(CborValue::Array(short)).err(),
            Some(Error::InvalidDefinition.into())
        );
        // The earlier two-element shape is refused.
        let old_shape = CborValue::Array(vec![
            CborValue::Array(Vec::new()),
            CborValue::Array(Vec::new()),
        ]);
        assert!(ComponentRegistry::from_cbor(old_shape).is_err());
    }

    #[test]
    fn an_official_definition_carried_as_an_entry_is_refused() {
        let manifest = &official_definitions().unwrap()[0];
        let entry = CborValue::Array(vec![
            CborValue::Bytes(definition_hash(manifest).unwrap().to_vec()),
            json_to_cbor(manifest).unwrap(),
            CborValue::Array(Vec::new()),
        ]);
        let mut parts = parts_of(&ComponentRegistry::official());
        parts[1] = CborValue::Array(vec![entry]);
        assert_eq!(
            ComponentRegistry::from_cbor(CborValue::Array(parts)).err(),
            Some(Error::InvalidDefinition.into())
        );
    }

    #[test]
    fn kernel_32_byte_digest_decoders_pin_codec_and_kernel_classes() {
        use crate::Snapshot;
        use collab_codec::{canonical_map, decode_canonical, encode};
        use collab_types::{CollabError, ComponentKernelError};

        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/conformance/vectors/block-kernel-v4-goldens.json"
        );
        let goldens: Json = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let hex = goldens["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "supported-profile-aliases-v4")
            .unwrap()["snapshot_blob_hex"]
            .as_str()
            .unwrap();
        let base_blob: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        Snapshot::decode_canonical(&base_blob).expect("control alias golden must decode");

        fn field_mut<'a>(
            entries: &'a mut [(CborValue, CborValue)],
            name: &str,
        ) -> &'a mut CborValue {
            &mut entries
                .iter_mut()
                .find(|(key, _)| key == &CborValue::Text(name.into()))
                .unwrap_or_else(|| panic!("missing field {name}"))
                .1
        }

        fn array_mut(value: &mut CborValue) -> &mut Vec<CborValue> {
            let CborValue::Array(items) = value else {
                panic!("expected CBOR array")
            };
            items
        }

        fn edit_state(blob: &[u8], edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>)) -> Vec<u8> {
            let CborValue::Map(mut wrapper) = decode_canonical(blob).unwrap() else {
                panic!("snapshot wrapper must be a map")
            };
            let CborValue::Bytes(state_bytes) = field_mut(&mut wrapper, "canonical_state").clone()
            else {
                panic!("canonical_state must be bytes")
            };
            let CborValue::Map(mut state) = decode_canonical(&state_bytes).unwrap() else {
                panic!("canonical_state payload must be a map")
            };
            edit(&mut state);
            *field_mut(&mut wrapper, "canonical_state") =
                CborValue::Bytes(encode(&canonical_map(state).unwrap()).unwrap());
            encode(&canonical_map(wrapper).unwrap()).unwrap()
        }

        // Build a valid control snapshot that also has a non-empty diagnostics list by adding a
        // second definition under the first carried entry's key, introduced by the same carrier.
        let diag_base_blob = edit_state(&base_blob, |state| {
            let registry = array_mut(field_mut(state, "component_registry"));
            let entries = array_mut(&mut registry[1]);
            let first = array_mut(&mut entries[0]);
            let CborValue::Bytes(orig_hash) = first[0].clone() else {
                panic!("entry hash must be bytes")
            };
            let mut variant_json = json_from_cbor(first[1].clone()).unwrap();
            variant_json["capabilities"]
                .as_array_mut()
                .unwrap()
                .push(json!("example.variant"));
            let variant_hash = definition_hash(&variant_json).unwrap().to_vec();
            let carrier = first[2].clone();
            entries.push(CborValue::Array(vec![
                CborValue::Bytes(variant_hash.clone()),
                json_to_cbor(&variant_json).unwrap(),
                carrier,
            ]));
            entries.sort_by(|left, right| {
                let (CborValue::Array(l), CborValue::Array(r)) = (left, right) else {
                    panic!("registry entry array")
                };
                let (CborValue::Bytes(lh), CborValue::Bytes(rh)) = (&l[0], &r[0]) else {
                    panic!("registry entry hash")
                };
                lh.cmp(rh)
            });
            let mut diag_hashes = vec![orig_hash, variant_hash];
            diag_hashes.sort();
            registry[2] = CborValue::Array(
                diag_hashes
                    .into_iter()
                    .map(|h| CborValue::Array(vec![CborValue::Bytes(h), CborValue::Int(0)]))
                    .collect(),
            );
        });
        Snapshot::decode_canonical(&diag_base_blob)
            .expect("control snapshot with diagnostics must decode");

        type Mutator = fn(&[u8], CborValue) -> Vec<u8>;
        let sites: &[(&str, &[u8], Mutator, ComponentKernelError, &str)] = &[
            (
                "component_registry[0] official",
                &base_blob,
                |blob, replacement| {
                    edit_state(blob, |state| {
                        array_mut(field_mut(state, "component_registry"))[0] = replacement;
                    })
                },
                ComponentKernelError::InvalidDefinition,
                "InvalidComponentDefinition",
            ),
            (
                "component_registry[1][0][0] entry definition-hash",
                &base_blob,
                |blob, replacement| {
                    edit_state(blob, |state| {
                        let entries = &mut array_mut(field_mut(state, "component_registry"))[1];
                        array_mut(&mut array_mut(entries)[0])[0] = replacement;
                    })
                },
                ComponentKernelError::InvalidDefinition,
                "InvalidComponentDefinition",
            ),
            (
                "component_registry[2][0][0] diagnostic definition-hash",
                &diag_base_blob,
                |blob, replacement| {
                    edit_state(blob, |state| {
                        let diagnostics = &mut array_mut(field_mut(state, "component_registry"))[2];
                        array_mut(&mut array_mut(diagnostics)[0])[0] = replacement;
                    })
                },
                ComponentKernelError::InvalidDefinition,
                "InvalidComponentDefinition",
            ),
            (
                "components[0][6] envelope definition-hash",
                &base_blob,
                |blob, replacement| {
                    edit_state(blob, |state| {
                        let components = array_mut(field_mut(state, "components"));
                        array_mut(&mut components[0])[6] = replacement;
                    })
                },
                ComponentKernelError::InvalidEnvelope,
                "InvalidComponentEnvelope",
            ),
        ];

        for (label, source_blob, mutate, expected_kernel_err, expected_code) in sites {
            for non_bytes in [CborValue::Int(7), CborValue::Text("x".into())] {
                let mutated = mutate(source_blob, non_bytes.clone());
                let err = Snapshot::decode_canonical(&mutated).unwrap_err();
                assert!(
                    matches!(err, CollabError::Codec(_)),
                    "{label} with {non_bytes:?} expected CollabError::Codec, got {err:?}"
                );
                assert_eq!(err.code(), "Codec", "{label} non-bytes code");
            }
            for bad_len in [31_usize, 33_usize] {
                let mutated = mutate(source_blob, CborValue::Bytes(vec![0; bad_len]));
                let err = Snapshot::decode_canonical(&mutated).unwrap_err();
                assert_eq!(
                    err,
                    CollabError::ComponentKernel(expected_kernel_err.clone()),
                    "{label} with {bad_len}-byte digest"
                );
                assert_eq!(err.code(), *expected_code, "{label} {bad_len}-byte code");
            }
        }
    }
}

#[cfg(test)]
mod packed_placement_tests {
    use super::*;
    use crate::{base_state_fields, SnapshotMaterializedRefs, TextEntry};
    use collab_codec::{encode_uvarint, CborValue};
    use collab_text::{CausalContext, ProductionTextState};
    use collab_types::{
        CollabError, ComponentCreate, ComponentKernelError, DocumentId, PinnedDefinitionKey,
    };

    struct TotalOrderCausal;
    impl CausalContext for TotalOrderCausal {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            (
                candidate.actor_id,
                candidate.actor_sequence,
                candidate.operation_index,
            ) < (
                current.actor_id,
                current.actor_sequence,
                current.operation_index,
            )
        }
    }

    fn official_pinned(type_id: &str) -> PinnedDefinitionKey {
        let reg = ComponentRegistry::official();
        let key = ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
        };
        let def = reg.definition(&key).unwrap();
        let hash = reg
            .entries
            .iter()
            .find_map(|(h, e)| (e.definition.key == key).then_some(*h))
            .unwrap();
        let _ = def;
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: hash,
        }
    }

    struct BuiltPlacementFixture {
        scope: ScopeId,
        texts: BTreeMap<TextId, TextEntry>,
        clock: BTreeMap<(ActorId, u64), ChangeId>,
        deps: BTreeMap<ChangeId, BTreeSet<ChangeId>>,
        version: collab_history::Version,
        encoded_state: CborValue,
        actor_a: ActorId,
        actor_b: ActorId,
        comp_details: ComponentId,
        comp_p1: ComponentId,
    }

    fn build_fixture() -> BuiltPlacementFixture {
        let doc = DocumentId::from_bytes([0x01; 16]);
        let scope = ScopeId::from_bytes([0x02; 16]);
        let actor_a = ActorId::from_bytes([0x0a; 16]);
        let actor_b = ActorId::from_bytes([0x0b; 16]);
        let causal = TotalOrderCausal;

        let mut kernel = ComponentKernelMetadata::default();
        let mut texts: BTreeMap<TextId, TextEntry> = BTreeMap::new();
        let mut clock: BTreeMap<(ActorId, u64), ChangeId> = BTreeMap::new();
        let mut deps: BTreeMap<ChangeId, BTreeSet<ChangeId>> = BTreeMap::new();
        let mut prev_change: Option<ChangeId> = None;
        let mut record_step = |actor: ActorId, seq: u64, tag: u8| {
            let cid = ChangeId::from_bytes([tag; 32]);
            clock.insert((actor, seq), cid);
            let mut set = BTreeSet::new();
            if let Some(prev) = prev_change {
                set.insert(prev);
            }
            deps.insert(cid, set);
            prev_change = Some(cid);
        };

        // (actor_a, 1): create core.details@1 + two core.paragraph@1
        record_step(actor_a, 1, 0x11);
        let details_created = kernel
            .create_generic(
                &ComponentCreate {
                    definition: official_pinned("core.details"),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
                OperationId::new(actor_a, 1, 0).unwrap(),
                scope,
                &causal,
            )
            .unwrap();
        for (_, tid) in &details_created.owned_texts {
            texts.insert(*tid, Arc::new(ProductionTextState::new(*tid)));
        }
        let p1_created = kernel
            .create_generic(
                &ComponentCreate {
                    definition: official_pinned("core.paragraph"),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
                OperationId::new(actor_a, 1, 1).unwrap(),
                scope,
                &causal,
            )
            .unwrap();
        for (_, tid) in &p1_created.owned_texts {
            texts.insert(*tid, Arc::new(ProductionTextState::new(*tid)));
        }
        let p2_created = kernel
            .create_generic(
                &ComponentCreate {
                    definition: official_pinned("core.paragraph"),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
                OperationId::new(actor_a, 1, 2).unwrap(),
                scope,
                &causal,
            )
            .unwrap();
        for (_, tid) in &p2_created.owned_texts {
            texts.insert(*tid, Arc::new(ProductionTextState::new(*tid)));
        }
        kernel.flatten_layers();

        let comp_details = details_created.component_id;
        let comp_p1 = p1_created.component_id;
        let comp_p2 = p2_created.component_id;

        // (actor_a, 2): Attach details to ScopeRoot, Attach p1 to details.summary, Attach p2 to details.content
        record_step(actor_a, 2, 0x22);
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: OperationId::new(actor_a, 2, 0).unwrap(),
                    component_id: comp_details,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                },
                &causal,
            )
            .unwrap();
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: OperationId::new(actor_a, 2, 1).unwrap(),
                    component_id: comp_p1,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ComponentSlot {
                            parent: comp_details,
                            slot: "summary".into(),
                        },
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                },
                &causal,
            )
            .unwrap();
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: OperationId::new(actor_a, 2, 2).unwrap(),
                    component_id: comp_p2,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ComponentSlot {
                            parent: comp_details,
                            slot: "content".into(),
                        },
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                },
                &causal,
            )
            .unwrap();

        // (actor_b, 1): Move p1 into details.content after p2, Detach p2, Tombstone p2,
        // Detach tombstoned p2 (skipped diagnostic!), Restore p2 into ScopeRoot after details.
        record_step(actor_b, 1, 0x33);
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: OperationId::new(actor_b, 1, 0).unwrap(),
                    component_id: comp_p1,
                    action: PlacementAction::Move {
                        target: PlacementTarget::ComponentSlot {
                            parent: comp_details,
                            slot: "content".into(),
                        },
                        before: BlockRef::Component(comp_p2),
                        after: BlockRef::End,
                    },
                },
                &causal,
            )
            .unwrap();
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: OperationId::new(actor_b, 1, 1).unwrap(),
                    component_id: comp_p2,
                    action: PlacementAction::Detach,
                },
                &causal,
            )
            .unwrap();
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: OperationId::new(actor_b, 1, 2).unwrap(),
                    component_id: comp_p2,
                    action: PlacementAction::Tombstone,
                },
                &causal,
            )
            .unwrap();
        // Detaching a tombstoned component is skipped with InvalidLifecycleTransition.
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: OperationId::new(actor_b, 1, 3).unwrap(),
                    component_id: comp_p2,
                    action: PlacementAction::Detach,
                },
                &causal,
            )
            .unwrap();
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: OperationId::new(actor_b, 1, 4).unwrap(),
                    component_id: comp_p2,
                    action: PlacementAction::Restore {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(comp_details),
                        after: BlockRef::End,
                    },
                },
                &causal,
            )
            .unwrap();

        let version = collab_history::Version {
            actor_max: BTreeMap::from([(actor_a, 2), (actor_b, 1)]),
            heads: BTreeSet::from([prev_change.unwrap()]),
        };
        let comments = BTreeMap::new();
        let base = base_state_fields(
            doc,
            scope,
            &version,
            SnapshotMaterializedRefs {
                texts: &texts,
                comments: &comments,
            },
            &[],
        )
        .unwrap();
        let (encoded_state, _) = kernel
            .encode_state_admitting(
                base,
                scope,
                SnapshotMaterializedRefs {
                    texts: &texts,
                    comments: &comments,
                },
                Some(&clock),
                Some(&deps),
                false,
                false,
            )
            .unwrap();

        BuiltPlacementFixture {
            scope,
            texts,
            clock,
            deps,
            version,
            encoded_state,
            actor_a,
            actor_b,
            comp_details,
            comp_p1,
        }
    }

    fn decode_state_map(value: &CborValue) -> Result<ComponentKernelMetadata> {
        let mut map = crate::map_fields(value.clone(), "canonical-state")?;
        ComponentKernelMetadata::decode_state(&mut map)
    }

    fn mutate_placement(value: &CborValue, f: impl FnOnce(&mut [CborValue; 3])) -> CborValue {
        let CborValue::Map(mut entries) = value.clone() else {
            panic!("expected canonical-state map");
        };
        let (_, placement_val) = entries
            .iter_mut()
            .find(|(k, _)| k == &CborValue::Text("component_placement".into()))
            .unwrap();
        let CborValue::Array(items) = placement_val else {
            panic!("component_placement must be array");
        };
        let mut fixed: [CborValue; 3] = std::mem::take(items).try_into().unwrap();
        f(&mut fixed);
        *items = fixed.into();
        CborValue::Map(entries)
    }

    #[test]
    fn packed_component_placement_round_trips_all_actions_targets_refs_and_diagnostics() {
        let fx = build_fixture();
        let CborValue::Map(fields) = &fx.encoded_state else {
            panic!("expected state map");
        };
        let (_, CborValue::Array(placement)) = fields
            .iter()
            .find(|(k, _)| k == &CborValue::Text("component_placement".into()))
            .unwrap()
        else {
            panic!("expected component_placement array");
        };
        assert_eq!(placement.len(), 3);

        // log = [actors, slots, count, entries]
        let CborValue::Array(log) = &placement[0] else {
            panic!("expected packed log array");
        };
        assert_eq!(log.len(), 4);
        assert_eq!(
            log[0],
            CborValue::Array(vec![fx.actor_a.to_cbor(), fx.actor_b.to_cbor()])
        );
        assert_eq!(
            log[1],
            CborValue::Array(vec![
                CborValue::Text("content".into()),
                CborValue::Text("summary".into()),
            ])
        );
        assert_eq!(log[2], CborValue::Int(8));
        assert!(matches!(log[3], CborValue::Bytes(_)));

        // diagnostics = [actors, count, entries]
        let CborValue::Array(diag) = &placement[2] else {
            panic!("expected packed diagnostics array");
        };
        assert_eq!(diag.len(), 3);
        assert_eq!(diag[0], CborValue::Array(vec![fx.actor_b.to_cbor()]));
        assert_eq!(diag[1], CborValue::Int(1));
        assert!(matches!(diag[2], CborValue::Bytes(_)));

        let mut decoded = decode_state_map(&fx.encoded_state).unwrap();
        let comments = BTreeMap::new();
        let base = base_state_fields(
            DocumentId::from_bytes([0x01; 16]),
            fx.scope,
            &fx.version,
            SnapshotMaterializedRefs {
                texts: &fx.texts,
                comments: &comments,
            },
            &[],
        )
        .unwrap();
        let (reencoded, built) = decoded
            .encode_state_admitting(
                base,
                fx.scope,
                SnapshotMaterializedRefs {
                    texts: &fx.texts,
                    comments: &comments,
                },
                Some(&fx.clock),
                Some(&fx.deps),
                false,
                true,
            )
            .unwrap();
        decoded.install_reduction(built.unwrap());
        assert_eq!(
            encode(&reencoded).unwrap(),
            encode(&fx.encoded_state).unwrap()
        );
    }

    #[test]
    fn packed_component_placement_rejects_malformed_packed_logs_and_diagnostics() {
        let fx = build_fixture();
        let actor_c = ActorId::from_bytes([0x0c; 16]);

        // 1. Non-shortest uvarint or trailing byte in log.entries or diagnostics.entries -> Codec
        let non_shortest_log = mutate_placement(&fx.encoded_state, |p| {
            let CborValue::Array(log) = &mut p[0] else {
                unreachable!()
            };
            let CborValue::Bytes(bytes) = &mut log[3] else {
                unreachable!()
            };
            let mut mutated = vec![0x80, 0x00];
            mutated.extend_from_slice(&bytes[1..]);
            *bytes = mutated;
        });
        assert!(matches!(
            decode_state_map(&non_shortest_log),
            Err(CollabError::Codec(_))
        ));

        let trailing_log = mutate_placement(&fx.encoded_state, |p| {
            let CborValue::Array(log) = &mut p[0] else {
                unreachable!()
            };
            let CborValue::Bytes(bytes) = &mut log[3] else {
                unreachable!()
            };
            bytes.push(0x00);
        });
        assert!(matches!(
            decode_state_map(&trailing_log),
            Err(CollabError::Codec(_))
        ));

        let non_shortest_diag = mutate_placement(&fx.encoded_state, |p| {
            let CborValue::Array(diag) = &mut p[2] else {
                unreachable!()
            };
            let CborValue::Bytes(bytes) = &mut diag[2] else {
                unreachable!()
            };
            let mut mutated = vec![0x80, 0x00];
            mutated.extend_from_slice(&bytes[1..]);
            *bytes = mutated;
        });
        assert!(matches!(
            decode_state_map(&non_shortest_diag),
            Err(CollabError::Codec(_))
        ));

        let trailing_diag = mutate_placement(&fx.encoded_state, |p| {
            let CborValue::Array(diag) = &mut p[2] else {
                unreachable!()
            };
            let CborValue::Bytes(bytes) = &mut diag[2] else {
                unreachable!()
            };
            bytes.push(0x00);
        });
        assert!(matches!(
            decode_state_map(&trailing_diag),
            Err(CollabError::Codec(_))
        ));

        // 2. Forged count = u32::MAX -> Codec without OOM
        let forged_log = mutate_placement(&fx.encoded_state, |p| {
            p[0] = CborValue::Array(vec![
                CborValue::Array(vec![]),
                CborValue::Array(vec![]),
                CborValue::Int(i128::from(u32::MAX)),
                CborValue::Bytes(vec![]),
            ]);
        });
        assert!(matches!(
            decode_state_map(&forged_log),
            Err(CollabError::Codec(_))
        ));

        let forged_diag = mutate_placement(&fx.encoded_state, |p| {
            p[2] = CborValue::Array(vec![
                CborValue::Array(vec![]),
                CborValue::Int(i128::from(u32::MAX)),
                CborValue::Bytes(vec![]),
            ]);
        });
        assert!(matches!(
            decode_state_map(&forged_diag),
            Err(CollabError::Codec(_))
        ));

        // 3. Unused/unsorted/duplicate actors or slots, out-of-bounds indices, unknown tags -> InvalidPlacement
        let assert_invalid_placement = |candidate: CborValue, label: &str| {
            assert_eq!(
                decode_state_map(&candidate).err(),
                Some(CollabError::ComponentKernel(
                    ComponentKernelError::InvalidPlacement
                )),
                "{label}"
            );
        };

        // unused actor in log.actors
        assert_invalid_placement(
            mutate_placement(&fx.encoded_state, |p| {
                let CborValue::Array(log) = &mut p[0] else {
                    unreachable!()
                };
                log[0] = CborValue::Array(vec![
                    fx.actor_a.to_cbor(),
                    fx.actor_b.to_cbor(),
                    actor_c.to_cbor(),
                ]);
            }),
            "unused log actor",
        );
        // unsorted log.actors
        assert_invalid_placement(
            mutate_placement(&fx.encoded_state, |p| {
                let CborValue::Array(log) = &mut p[0] else {
                    unreachable!()
                };
                log[0] = CborValue::Array(vec![fx.actor_b.to_cbor(), fx.actor_a.to_cbor()]);
            }),
            "unsorted log actors",
        );
        // duplicate log.actors
        assert_invalid_placement(
            mutate_placement(&fx.encoded_state, |p| {
                let CborValue::Array(log) = &mut p[0] else {
                    unreachable!()
                };
                log[0] = CborValue::Array(vec![fx.actor_a.to_cbor(), fx.actor_a.to_cbor()]);
            }),
            "duplicate log actors",
        );
        // unused slot in log.slots
        assert_invalid_placement(
            mutate_placement(&fx.encoded_state, |p| {
                let CborValue::Array(log) = &mut p[0] else {
                    unreachable!()
                };
                log[1] = CborValue::Array(vec![
                    CborValue::Text("content".into()),
                    CborValue::Text("summary".into()),
                    CborValue::Text("zzz".into()),
                ]);
            }),
            "unused slot",
        );
        // unsorted slots
        assert_invalid_placement(
            mutate_placement(&fx.encoded_state, |p| {
                let CborValue::Array(log) = &mut p[0] else {
                    unreachable!()
                };
                log[1] = CborValue::Array(vec![
                    CborValue::Text("summary".into()),
                    CborValue::Text("content".into()),
                ]);
            }),
            "unsorted slots",
        );
        // duplicate slots
        assert_invalid_placement(
            mutate_placement(&fx.encoded_state, |p| {
                let CborValue::Array(log) = &mut p[0] else {
                    unreachable!()
                };
                log[1] = CborValue::Array(vec![
                    CborValue::Text("content".into()),
                    CborValue::Text("content".into()),
                ]);
            }),
            "duplicate slots",
        );
        // unused actor in diagnostics.actors
        assert_invalid_placement(
            mutate_placement(&fx.encoded_state, |p| {
                let CborValue::Array(diag) = &mut p[2] else {
                    unreachable!()
                };
                diag[0] = CborValue::Array(vec![fx.actor_a.to_cbor(), fx.actor_b.to_cbor()]);
            }),
            "unused diag actor",
        );

        // Single-entry log mutations for out-of-bounds actor_idx, slot_idx, action_tag, target_tag, ref_tag
        let make_single_log_entry =
            |actors: Vec<CborValue>, slots: Vec<CborValue>, entry_bytes: Vec<u8>| {
                mutate_placement(&fx.encoded_state, |p| {
                    p[0] = CborValue::Array(vec![
                        CborValue::Array(actors),
                        CborValue::Array(slots),
                        CborValue::Int(1),
                        CborValue::Bytes(entry_bytes),
                    ]);
                })
            };

        // out-of-bounds actor_idx (1 when actors.len() == 1)
        let mut oob_actor = Vec::new();
        encode_uvarint(1, &mut oob_actor);
        encode_uvarint(2, &mut oob_actor);
        encode_uvarint(0, &mut oob_actor);
        oob_actor.extend_from_slice(fx.comp_details.as_bytes());
        oob_actor.push(2); // Detach
        assert_invalid_placement(
            make_single_log_entry(vec![fx.actor_a.to_cbor()], vec![], oob_actor),
            "out-of-bounds actor_idx",
        );

        // out-of-bounds slot_idx (1 when slots.len() == 1)
        let mut oob_slot = Vec::new();
        encode_uvarint(0, &mut oob_slot);
        encode_uvarint(2, &mut oob_slot);
        encode_uvarint(0, &mut oob_slot);
        oob_slot.extend_from_slice(fx.comp_p1.as_bytes());
        oob_slot.push(0); // Attach
        oob_slot.push(1); // ComponentSlot
        oob_slot.extend_from_slice(fx.comp_details.as_bytes());
        encode_uvarint(1, &mut oob_slot); // slot_idx = 1 (out of bounds)
        oob_slot.push(0); // Start
        oob_slot.push(1); // End
        assert_invalid_placement(
            make_single_log_entry(
                vec![fx.actor_a.to_cbor()],
                vec![CborValue::Text("summary".into())],
                oob_slot,
            ),
            "out-of-bounds slot_idx",
        );

        // unknown action_tag (5)
        let mut bad_action = Vec::new();
        encode_uvarint(0, &mut bad_action);
        encode_uvarint(2, &mut bad_action);
        encode_uvarint(0, &mut bad_action);
        bad_action.extend_from_slice(fx.comp_details.as_bytes());
        bad_action.push(5);
        assert_invalid_placement(
            make_single_log_entry(vec![fx.actor_a.to_cbor()], vec![], bad_action),
            "unknown action_tag",
        );

        // unknown target_tag (2)
        let mut bad_target = Vec::new();
        encode_uvarint(0, &mut bad_target);
        encode_uvarint(2, &mut bad_target);
        encode_uvarint(0, &mut bad_target);
        bad_target.extend_from_slice(fx.comp_details.as_bytes());
        bad_target.push(0); // Attach
        bad_target.push(2); // unknown target_tag
        bad_target.push(0);
        bad_target.push(1);
        assert_invalid_placement(
            make_single_log_entry(vec![fx.actor_a.to_cbor()], vec![], bad_target),
            "unknown target_tag",
        );

        // unknown ref_tag (3)
        let mut bad_ref = Vec::new();
        encode_uvarint(0, &mut bad_ref);
        encode_uvarint(2, &mut bad_ref);
        encode_uvarint(0, &mut bad_ref);
        bad_ref.extend_from_slice(fx.comp_details.as_bytes());
        bad_ref.push(0); // Attach
        bad_ref.push(0); // ScopeRoot
        bad_ref.push(3); // unknown ref_tag
        bad_ref.push(1);
        assert_invalid_placement(
            make_single_log_entry(vec![fx.actor_a.to_cbor()], vec![], bad_ref),
            "unknown ref_tag",
        );

        // unknown diagnostic reason (6; 5 is DuplicateSiblingKey per ADR-0027)
        let mut bad_reason = Vec::new();
        encode_uvarint(0, &mut bad_reason);
        encode_uvarint(3, &mut bad_reason);
        encode_uvarint(2, &mut bad_reason);
        bad_reason.extend_from_slice(fx.comp_p1.as_bytes());
        bad_reason.push(6);
        assert_invalid_placement(
            mutate_placement(&fx.encoded_state, |p| {
                p[2] = CborValue::Array(vec![
                    CborValue::Array(vec![fx.actor_b.to_cbor()]),
                    CborValue::Int(1),
                    CborValue::Bytes(bad_reason),
                ]);
            }),
            "unknown diagnostic reason",
        );

        // 4. Empty slot string "" in log.slots or before == after in Attach/Move/Restore -> InvalidRange
        assert_eq!(
            decode_state_map(&mutate_placement(&fx.encoded_state, |p| {
                let CborValue::Array(log) = &mut p[0] else {
                    unreachable!()
                };
                log[1] = CborValue::Array(vec![
                    CborValue::Text(String::new()),
                    CborValue::Text("content".into()),
                    CborValue::Text("summary".into()),
                ]);
            }))
            .err(),
            Some(CollabError::InvalidRange),
            "empty slot string"
        );

        for action_tag in [0u8, 1, 4] {
            let mut same_bounds = Vec::new();
            encode_uvarint(0, &mut same_bounds);
            encode_uvarint(2, &mut same_bounds);
            encode_uvarint(0, &mut same_bounds);
            same_bounds.extend_from_slice(fx.comp_details.as_bytes());
            same_bounds.push(action_tag);
            same_bounds.push(0); // ScopeRoot
            same_bounds.push(0); // before = Start
            same_bounds.push(0); // after = Start (before == after!)
            assert_eq!(
                decode_state_map(&make_single_log_entry(
                    vec![fx.actor_a.to_cbor()],
                    vec![],
                    same_bounds
                ))
                .err(),
                Some(CollabError::InvalidRange),
                "before == after for action_tag {action_tag}"
            );
        }

        // 5. actor_seq == 0 in log or diagnostics -> Structural
        let mut zero_seq_log = Vec::new();
        encode_uvarint(0, &mut zero_seq_log);
        encode_uvarint(0, &mut zero_seq_log); // seq == 0
        encode_uvarint(0, &mut zero_seq_log);
        zero_seq_log.extend_from_slice(fx.comp_details.as_bytes());
        zero_seq_log.push(2); // Detach
        assert!(matches!(
            decode_state_map(&make_single_log_entry(
                vec![fx.actor_a.to_cbor()],
                vec![],
                zero_seq_log
            )),
            Err(CollabError::Structural(_))
        ));

        let mut zero_seq_diag = Vec::new();
        encode_uvarint(0, &mut zero_seq_diag);
        encode_uvarint(0, &mut zero_seq_diag); // seq == 0
        encode_uvarint(0, &mut zero_seq_diag);
        zero_seq_diag.extend_from_slice(fx.comp_p1.as_bytes());
        zero_seq_diag.push(4);
        assert!(matches!(
            decode_state_map(&mutate_placement(&fx.encoded_state, |p| {
                p[2] = CborValue::Array(vec![
                    CborValue::Array(vec![fx.actor_b.to_cbor()]),
                    CborValue::Int(1),
                    CborValue::Bytes(zero_seq_diag.clone()),
                ]);
            })),
            Err(CollabError::Structural(_))
        ));

        // 6. B2/B3: CBOR element shapes precede u32 count overflow, and stream-order decoding
        // checks entry 0 (`actor_seq == 0 -> Structural`) even when `count == 2` and `bytes.len() == 20`.
        let over_u32 = i128::from(u32::MAX) + 1;
        assert!(matches!(
            decode_state_map(&mutate_placement(&fx.encoded_state, |p| {
                p[0] = CborValue::Array(vec![
                    CborValue::Array(Vec::new()),
                    CborValue::Array(Vec::new()),
                    CborValue::Int(over_u32),
                    CborValue::Text("not-bytes".into()),
                ]);
            })),
            Err(CollabError::Codec(_))
        ));
        assert!(matches!(
            decode_state_map(&mutate_placement(&fx.encoded_state, |p| {
                p[2] = CborValue::Array(vec![
                    CborValue::Array(Vec::new()),
                    CborValue::Int(over_u32),
                    CborValue::Text("not-bytes".into()),
                ]);
            })),
            Err(CollabError::Codec(_))
        ));
        let mut zero_seq_log_2 = Vec::new();
        encode_uvarint(0, &mut zero_seq_log_2);
        encode_uvarint(0, &mut zero_seq_log_2);
        encode_uvarint(0, &mut zero_seq_log_2);
        zero_seq_log_2.extend_from_slice(fx.comp_details.as_bytes());
        zero_seq_log_2.push(2);
        assert!(matches!(
            decode_state_map(&mutate_placement(&fx.encoded_state, |p| {
                p[0] = CborValue::Array(vec![
                    CborValue::Array(vec![fx.actor_a.to_cbor()]),
                    CborValue::Array(Vec::new()),
                    CborValue::Int(2),
                    CborValue::Bytes(zero_seq_log_2),
                ]);
            })),
            Err(CollabError::Structural(_))
        ));
        assert!(matches!(
            decode_state_map(&mutate_placement(&fx.encoded_state, |p| {
                p[2] = CborValue::Array(vec![
                    CborValue::Array(vec![fx.actor_b.to_cbor()]),
                    CborValue::Int(2),
                    CborValue::Bytes(zero_seq_diag),
                ]);
            })),
            Err(CollabError::Structural(_))
        ));
    }

    #[test]
    fn resolve_reference_returns_inaccessible_on_cross_scope_target() {
        let registry = ComponentRegistry::official();
        let table_def = registry
            .definition(&ComponentDefinitionKey {
                type_id: "core.table-view".into(),
                schema_version: 1,
            })
            .unwrap();
        let owner_scope = ScopeId::from_bytes([0x10; 16]);
        let other_scope = ScopeId::from_bytes([0x20; 16]);
        let comp_id = ComponentId::from_bytes([0x01; 16]);
        let target_id = ComponentId::from_bytes([0x02; 16]);
        let envelope = ComponentEnvelopeV1 {
            component_id: comp_id,
            definition: table_def.key().clone(),
            state_scope_id: owner_scope,
            created_by: OperationId::new(ActorId::from_bytes([1; 16]), 1, 0).unwrap(),
            definition_hash: table_def.hash(),
            durable_state: BTreeMap::new(),
            owned_resources: BTreeMap::new(),
            references: BTreeMap::from([(
                "source".to_owned(),
                ComponentReference {
                    target_scope: other_scope,
                    target_component: target_id,
                },
            )]),
            extensions: BTreeMap::new(),
        };
        let state = ComponentState {
            components: BTreeMap::from([(comp_id, envelope)]),
            root_owned_resources: BTreeSet::new(),
            owners: BTreeMap::new(),
            lifecycles: BTreeMap::from([(comp_id, ComponentLifecycleState::Detached)]),
            slot_children: BTreeMap::new(),
            placement_diagnostics: Vec::new(),
        };
        assert_eq!(
            state.resolve_reference(&registry, comp_id, "source"),
            Some(ReferenceResolutionState::Inaccessible)
        );
    }
}

#[cfg(test)]
mod wave1_tests {
    use super::*;
    use crate::{Snapshot, SnapshotMaterializedRefs, TextEntry};
    use collab_codec::{decode_canonical, CborValue};
    use collab_history::{ChangeGraph, Version};
    use collab_text::{CausalContext, ProductionTextState};
    use collab_types::inline_catalog::InlineKind;
    use collab_types::{
        ActorId, AnchorAssociation, AtomRef, CanonicalValue, ChangeId, CollabError,
        ComponentCreate, ComponentKernelError, DocumentId, MarkBoundaryMode, MarkValue,
        OperationId, PlacementAction, PlacementConflictReason, PlacementTarget, ScopeId,
        ScopePolicyEntry, ScopePolicyState, ScopePolicyV1, ScopeRootPolicy, SnapshotInvariant,
        TextAnchor, TextId, TextInsertInline, TextInsertRun, TextMarkSpan,
    };
    use serde_json::json;

    struct LinearOrder;
    impl CausalContext for LinearOrder {
        fn operation_happens_before(&self, a: OperationId, b: OperationId) -> bool {
            a.actor_id == b.actor_id
                && (a.actor_sequence, a.operation_index) < (b.actor_sequence, b.operation_index)
        }
    }

    fn json_to_canonical(value: serde_json::Value) -> CanonicalValue {
        match value {
            serde_json::Value::Null => CanonicalValue::Null,
            serde_json::Value::Bool(b) => CanonicalValue::Bool(b),
            serde_json::Value::Number(n) => CanonicalValue::Int(n.as_i64().unwrap() as i128),
            serde_json::Value::String(s) => CanonicalValue::Text(s),
            serde_json::Value::Array(items) => {
                CanonicalValue::Array(items.into_iter().map(json_to_canonical).collect())
            }
            serde_json::Value::Object(map) => {
                let mut entries: Vec<(CanonicalValue, CanonicalValue)> = map
                    .into_iter()
                    .map(|(k, v)| (CanonicalValue::Text(k), json_to_canonical(v)))
                    .collect();
                entries.sort_by(|(a, _), (b, _)| {
                    let (CanonicalValue::Text(ak), CanonicalValue::Text(bk)) = (a, b) else {
                        unreachable!()
                    };
                    ak.len().cmp(&bk.len()).then_with(|| ak.cmp(bk))
                });
                CanonicalValue::Map(entries)
            }
        }
    }

    fn parse_def(value: serde_json::Value) -> Result<ComponentDefinition> {
        ComponentDefinition::from_manifest(json_to_canonical(value))
    }

    #[test]
    fn manifest_accepts_wave1_capabilities_unique_and_text_subsets_and_rejects_invalid_forms() {
        // Capability-only slot (empty allowed_definitions + non-empty allowed_capabilities) is valid.
        let cap_only = parse_def(json!({
            "manifest_format": 1,
            "type_id": "com.example.container",
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "capabilities": ["core.flow-block"],
            "fields": {},
            "slots": {
                "body": {
                    "allowed_definitions": [],
                    "allowed_capabilities": ["core.flow-block"],
                    "min": 0,
                    "max": null
                }
            },
            "commands": [],
            "anchors": [],
            "migration_policy": "explicit_only"
        }))
        .unwrap();
        assert!(cap_only.capabilities().contains("core.flow-block"));
        assert!(cap_only.slots()["body"].allowed_definitions.is_empty());
        assert!(cap_only.slots()["body"]
            .allowed_capabilities
            .contains("core.flow-block"));

        // Both allowed_definitions and allowed_capabilities empty -> InvalidDefinition.
        assert_eq!(
            parse_def(json!({
                "manifest_format": 1,
                "type_id": "com.example.empty-slot",
                "schema_version": 1,
                "state_profile": "core.generic.v1",
                "capabilities": [],
                "fields": {},
                "slots": {
                    "body": {
                        "allowed_definitions": [],
                        "min": 0,
                        "max": null
                    }
                },
                "commands": [],
                "anchors": [],
                "migration_policy": "explicit_only"
            }))
            .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
        );

        // unique_among_siblings valid when required && immutable, invalid otherwise.
        let unique_ok = parse_def(json!({
            "manifest_format": 1,
            "type_id": "com.example.section",
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "capabilities": [],
            "fields": {
                "section_key": {
                    "kind": "profile_state",
                    "state_class": "replicated",
                    "value_schema": { "type": "text", "max_bytes": 64 },
                    "required": true,
                    "immutable": true,
                    "unique_among_siblings": true
                }
            },
            "slots": {},
            "commands": [],
            "anchors": [],
            "migration_policy": "explicit_only"
        }))
        .unwrap();
        let key_spec = &unique_ok.fields()["section_key"];
        assert!(key_spec.required);
        assert!(matches!(
            key_spec.kind,
            ComponentFieldKind::ProfileState {
                immutable: true,
                unique_among_siblings: true,
                ..
            }
        ));

        for (required, immutable) in [(false, true), (true, false), (false, false)] {
            assert_eq!(
                parse_def(json!({
                    "manifest_format": 1,
                    "type_id": "com.example.bad-unique",
                    "schema_version": 1,
                    "state_profile": "core.generic.v1",
                    "capabilities": [],
                    "fields": {
                        "k": {
                            "kind": "profile_state",
                            "state_class": "replicated",
                            "value_schema": { "type": "text", "max_bytes": 64 },
                            "required": required,
                            "immutable": immutable,
                            "unique_among_siblings": true
                        }
                    },
                    "slots": {},
                    "commands": [],
                    "anchors": [],
                    "migration_policy": "explicit_only"
                }))
                .unwrap_err(),
                CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition),
                "unique_among_siblings must fail for required={required} immutable={immutable}"
            );
        }

        // allowed_marks / allowed_inlines valid on rich, forbidden on plain.
        let rich_subset = parse_def(json!({
            "manifest_format": 1,
            "type_id": "com.example.note",
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "capabilities": [],
            "fields": {
                "content": {
                    "kind": "owned_resource",
                    "state_class": "replicated",
                    "required": true,
                    "primitive": "RText",
                    "text_policy": "rich",
                    "allowed_marks": ["core.bold"],
                    "allowed_inlines": ["core.mention"]
                }
            },
            "slots": {},
            "commands": [],
            "anchors": [],
            "migration_policy": "explicit_only"
        }))
        .unwrap();
        let ComponentFieldKind::OwnedResource { text_policy } =
            rich_subset.fields()["content"].kind
        else {
            panic!("expected owned_resource");
        };
        assert!(text_policy.allows_mark("core.bold"));
        assert!(!text_policy.allows_mark("core.italic"));
        assert!(text_policy.allows_inline(InlineKind::Mention));
        assert!(!text_policy.allows_inline(InlineKind::Date));

        for bad_plain in [
            json!({
                "manifest_format": 1,
                "type_id": "com.example.plain-marks",
                "schema_version": 1,
                "state_profile": "core.generic.v1",
                "capabilities": [],
                "fields": {
                    "content": {
                        "kind": "owned_resource",
                        "state_class": "replicated",
                        "required": true,
                        "primitive": "RText",
                        "text_policy": "plain",
                        "allowed_marks": ["core.bold"]
                    }
                },
                "slots": {},
                "commands": [],
                "anchors": [],
                "migration_policy": "explicit_only"
            }),
            json!({
                "manifest_format": 1,
                "type_id": "com.example.plain-inlines",
                "schema_version": 1,
                "state_profile": "core.generic.v1",
                "capabilities": [],
                "fields": {
                    "content": {
                        "kind": "owned_resource",
                        "state_class": "replicated",
                        "required": true,
                        "primitive": "RText",
                        "text_policy": "plain",
                        "allowed_inlines": ["core.mention"]
                    }
                },
                "slots": {},
                "commands": [],
                "anchors": [],
                "migration_policy": "explicit_only"
            }),
        ] {
            assert_eq!(
                parse_def(bad_plain).unwrap_err(),
                CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
            );
        }
    }

    #[test]
    fn manifest_reserves_undeclared_core_capabilities_and_allows_official_and_vendor_caps() {
        // Custom definitions declaring undeclared `core.*` capabilities must be refused.
        let bad_def_cap = json!({
            "manifest_format": 1,
            "type_id": "com.example.evil-cap-block",
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "capabilities": ["core.evil-cap"],
            "fields": {},
            "slots": {},
            "commands": [],
            "anchors": [],
            "migration_policy": "explicit_only"
        });
        assert_eq!(
            parse_def(bad_def_cap).unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition),
            "undeclared core.* capability in capabilities must be refused"
        );

        // Custom definitions referencing undeclared `core.*` capabilities in slot `allowed_capabilities` must be refused.
        let bad_slot_cap = json!({
            "manifest_format": 1,
            "type_id": "com.example.evil-slot-cap-container",
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "capabilities": [],
            "fields": {},
            "slots": {
                "body": {
                    "allowed_definitions": [],
                    "allowed_capabilities": ["core.evil-cap"],
                    "min": 0,
                    "max": null
                }
            },
            "commands": [],
            "anchors": [],
            "migration_policy": "explicit_only"
        });
        assert_eq!(
            parse_def(bad_slot_cap).unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition),
            "undeclared core.* capability in slot allowed_capabilities must be refused"
        );

        // Custom definitions declaring official `core.*` capabilities and vendor capabilities must be accepted.
        let all_official_core_caps = [
            "core.chart-projection",
            "core.comments",
            "core.container",
            "core.dataset-view",
            "core.flow-block",
            "core.shared-views",
            "core.structured-data",
            "core.table-projection",
            "core.text-input",
            "core.text-marks",
        ];
        let mut allowed_caps: Vec<&str> = all_official_core_caps.to_vec();
        allowed_caps.push("com.vendor.cap");
        let valid_def = parse_def(json!({
            "manifest_format": 1,
            "type_id": "com.vendor.custom-container",
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "capabilities": allowed_caps,
            "fields": {},
            "slots": {
                "body": {
                    "allowed_definitions": [],
                    "allowed_capabilities": ["core.flow-block", "core.container", "com.vendor.cap"],
                    "min": 0,
                    "max": null
                }
            },
            "commands": [],
            "anchors": [],
            "migration_policy": "explicit_only"
        }))
        .expect("official core.* and vendor capabilities must be accepted");
        assert!(valid_def.capabilities().contains("core.flow-block"));
        assert!(valid_def.capabilities().contains("core.container"));
        assert!(valid_def.capabilities().contains("com.vendor.cap"));
        assert!(valid_def.slots()["body"]
            .allowed_capabilities
            .contains("core.flow-block"));
        assert!(valid_def.slots()["body"]
            .allowed_capabilities
            .contains("com.vendor.cap"));
    }

    #[test]
    fn snapshot_admission_enforces_rich_mark_and_inline_subsets_and_unified_plain() {
        let actor = ActorId::from_bytes([0x11; 16]);
        let scope = ScopeId::from_bytes([0x22; 16]);
        let def_op = OperationId::new(actor, 1, 0).unwrap();
        let create_op = OperationId::new(actor, 2, 0).unwrap();
        let text_op = OperationId::new(actor, 3, 0).unwrap();
        let mark_or_inline_op = OperationId::new(actor, 4, 0).unwrap();

        let def_val = json_to_canonical(json!({
            "manifest_format": 1,
            "type_id": "com.example.strict-note",
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "capabilities": [],
            "fields": {
                "content": {
                    "kind": "owned_resource",
                    "state_class": "replicated",
                    "required": true,
                    "primitive": "RText",
                    "text_policy": "rich",
                    "allowed_marks": ["core.bold"],
                    "allowed_inlines": ["core.mention"]
                },
                "plain_title": {
                    "kind": "owned_resource",
                    "state_class": "replicated",
                    "required": true,
                    "primitive": "RText",
                    "text_policy": "plain"
                }
            },
            "slots": {},
            "commands": [],
            "anchors": [],
            "migration_policy": "explicit_only"
        }));
        let def = ComponentDefinition::from_manifest(def_val.clone()).unwrap();
        let def_key = def.key().clone();
        let def_hash = def.hash();

        let mut kernel = ComponentKernelMetadata::new(ComponentRegistry::official());
        kernel
            .append_registry_definitions(&[def_val], def_op, &LinearOrder)
            .unwrap();
        let created = kernel
            .create_generic(
                &ComponentCreate {
                    definition: collab_types::PinnedDefinitionKey {
                        type_id: def_key.type_id.clone(),
                        schema_version: def_key.schema_version,
                        definition_hash: def_hash,
                    },
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
                create_op,
                scope,
                &LinearOrder,
            )
            .unwrap();
        let rich_text_id: TextId = created
            .owned_texts
            .iter()
            .find(|(f, _)| f == "content")
            .unwrap()
            .1;
        let plain_text_id: TextId = created
            .owned_texts
            .iter()
            .find(|(f, _)| f == "plain_title")
            .unwrap()
            .1;

        let mut clock = BTreeMap::new();
        let mut deps = BTreeMap::new();
        let mut prev: Option<ChangeId> = None;
        for seq in 1..=4u64 {
            let cid = ChangeId::from_bytes([seq as u8; 32]);
            clock.insert((actor, seq), cid);
            deps.insert(cid, prev.into_iter().collect());
            prev = Some(cid);
        }
        let graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
            Version {
                actor_max: BTreeMap::from([(actor, 4)]),
                heads: BTreeSet::from([ChangeId::from_bytes([4; 32])]),
            },
            clock,
            deps,
            std::iter::empty(),
        )
        .unwrap();
        let doc = DocumentId::from_bytes([0x21; 16]);
        let empty_comments = BTreeMap::new();
        let make_snap = |texts: &BTreeMap<TextId, TextEntry>| {
            Snapshot::from_parts(
                doc,
                scope,
                &graph,
                SnapshotMaterializedRefs {
                    texts,
                    comments: &empty_comments,
                },
                kernel.clone(),
            )
        };

        let mk_span = |text_id: TextId, key: &str| TextMarkSpan {
            text_id,
            start: TextAnchor {
                text_id,
                left: AtomRef::Start,
                right: AtomRef::End,
                association: AnchorAssociation::AfterConcurrent,
            },
            end: TextAnchor {
                text_id,
                left: AtomRef::Start,
                right: AtomRef::End,
                association: AnchorAssociation::BeforeConcurrent,
            },
            key: key.into(),
            value: MarkValue::Set(CanonicalValue::Bool(true)),
            boundary_mode: MarkBoundaryMode::Expanding,
            explicit_start_association: None,
            explicit_end_association: None,
        };

        // 1. Disallowed mark ("core.italic") on rich subset text is refused at snapshot admission.
        let mut rtext_bad_mark = ProductionTextState::new(rich_text_id);
        rtext_bad_mark
            .apply_insert_run(
                text_op,
                &TextInsertRun {
                    text_id: rich_text_id,
                    left_origin: AtomRef::Start,
                    right_origin: AtomRef::End,
                    utf8: "hello".into(),
                },
                &LinearOrder,
            )
            .unwrap();
        rtext_bad_mark
            .apply_mark_span(
                mark_or_inline_op,
                mk_span(rich_text_id, "core.italic"),
                &LinearOrder,
            )
            .unwrap();
        let mut texts: BTreeMap<TextId, TextEntry> = BTreeMap::from([
            (rich_text_id, Arc::new(rtext_bad_mark)),
            (
                plain_text_id,
                Arc::new(ProductionTextState::new(plain_text_id)),
            ),
        ]);
        let bad_mark_snap = make_snap(&texts);
        let bad_mark_blob = bad_mark_snap.snapshot_blob_bytes().unwrap();
        assert_eq!(
            bad_mark_snap.validate().unwrap_err(),
            CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::TextOwnership
            }
        );
        assert_eq!(
            Snapshot::decode_canonical(&bad_mark_blob).unwrap_err(),
            CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::TextOwnership
            }
        );

        // 2. Disallowed inline (Date) on rich subset text is refused at snapshot admission.
        let mut rtext_bad_inline = ProductionTextState::new(rich_text_id);
        rtext_bad_inline
            .apply_insert_inline(
                mark_or_inline_op,
                &TextInsertInline {
                    text_id: rich_text_id,
                    left_origin: AtomRef::Start,
                    right_origin: AtomRef::End,
                    kind: InlineKind::Date,
                    value: CanonicalValue::Map(vec![(
                        CanonicalValue::Text("value".into()),
                        CanonicalValue::Text("2026-01-01".into()),
                    )]),
                },
                &LinearOrder,
            )
            .unwrap();
        texts.insert(rich_text_id, Arc::new(rtext_bad_inline));
        let bad_inline_snap = make_snap(&texts);
        let bad_inline_blob = bad_inline_snap.snapshot_blob_bytes().unwrap();
        assert_eq!(
            bad_inline_snap.validate().unwrap_err(),
            CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::TextOwnership
            }
        );
        assert_eq!(
            Snapshot::decode_canonical(&bad_inline_blob).unwrap_err(),
            CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::TextOwnership
            }
        );

        // 3. Plain owned text rejects marks consistently (including suggestion keys via TextPolicy::Plain).
        assert!(!TextPolicy::Plain.allows_mark("core.bold"));
        assert!(!TextPolicy::Plain.allows_mark("core.suggestion:0123456789abcdef0123456789abcdef"));
        assert!(!TextPolicy::Plain.allows_inline(InlineKind::Mention));
        let mut plain_marked = ProductionTextState::new(plain_text_id);
        plain_marked
            .apply_insert_run(
                text_op,
                &TextInsertRun {
                    text_id: plain_text_id,
                    left_origin: AtomRef::Start,
                    right_origin: AtomRef::End,
                    utf8: "title".into(),
                },
                &LinearOrder,
            )
            .unwrap();
        plain_marked
            .apply_mark_span(
                mark_or_inline_op,
                mk_span(plain_text_id, "core.bold"),
                &LinearOrder,
            )
            .unwrap();
        texts.insert(
            rich_text_id,
            Arc::new(ProductionTextState::new(rich_text_id)),
        );
        texts.insert(plain_text_id, Arc::new(plain_marked));
        let plain_snap = make_snap(&texts);
        let plain_blob = plain_snap.snapshot_blob_bytes().unwrap();
        assert_eq!(
            plain_snap.validate().unwrap_err(),
            CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::TextOwnership
            }
        );
        assert_eq!(
            Snapshot::decode_canonical(&plain_blob).unwrap_err(),
            CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::TextOwnership
            }
        );

        // 4. Allowed mark ("core.bold") + allowed inline (Mention) on rich + clean plain is admitted!
        let mut rtext_ok = ProductionTextState::new(rich_text_id);
        rtext_ok
            .apply_insert_inline(
                text_op,
                &TextInsertInline {
                    text_id: rich_text_id,
                    left_origin: AtomRef::Start,
                    right_origin: AtomRef::End,
                    kind: InlineKind::Mention,
                    value: CanonicalValue::Map(vec![(
                        CanonicalValue::Text("ref".into()),
                        CanonicalValue::Text("user:1".into()),
                    )]),
                },
                &LinearOrder,
            )
            .unwrap();
        rtext_ok
            .apply_mark_span(
                mark_or_inline_op,
                mk_span(rich_text_id, "core.bold"),
                &LinearOrder,
            )
            .unwrap();
        texts.insert(rich_text_id, Arc::new(rtext_ok));
        texts.insert(
            plain_text_id,
            Arc::new(ProductionTextState::new(plain_text_id)),
        );
        let ok_snap = make_snap(&texts);
        let ok_blob = ok_snap.snapshot_blob_bytes().unwrap();
        ok_snap
            .validate()
            .expect("allowed mark and inline must validate");
        Snapshot::decode_canonical(&ok_blob).expect("allowed mark and inline must decode");
    }

    #[test]
    fn scope_policy_omitted_when_empty_round_trips_and_enforces_sp4_and_duplicate_sibling_key() {
        let doc = DocumentId::from_bytes([1; 16]);
        let scope = ScopeId::from_bytes([2; 16]);
        let actor_a = ActorId::from_bytes([0x0a; 16]);
        let actor_b = ActorId::from_bytes([0x0b; 16]);

        // 1. Empty scope_policy omits the "scope_policy" key from canonical_state.
        let empty_graph = ChangeGraph::default();
        let empty_texts = BTreeMap::new();
        let empty_comments = BTreeMap::new();
        let empty = Snapshot::from_parts(
            doc,
            scope,
            &empty_graph,
            SnapshotMaterializedRefs {
                texts: &empty_texts,
                comments: &empty_comments,
            },
            ComponentKernelMetadata::new(ComponentRegistry::official()),
        );
        let state_bytes = empty.canonical_state_bytes().unwrap();
        let CborValue::Map(entries) = decode_canonical(&state_bytes).unwrap() else {
            panic!("canonical_state must be a map");
        };
        assert!(
            entries
                .iter()
                .all(|(k, _)| k != &CborValue::Text("scope_policy".into())),
            "empty scope_policy must be omitted from canonical_state"
        );

        // 2. Non-empty scope_policy + DuplicateSiblingKey packed diagnostic survive Snapshot round-trip.
        let op_policy_a = OperationId::new(actor_a, 1, 0).unwrap();
        let op_def = OperationId::new(actor_a, 2, 0).unwrap();
        let op_create_1 = OperationId::new(actor_a, 3, 0).unwrap();
        let op_attach_1 = OperationId::new(actor_a, 3, 1).unwrap();
        let op_create_2 = OperationId::new(actor_b, 1, 0).unwrap();
        let op_attach_2 = OperationId::new(actor_b, 1, 1).unwrap();

        let cid_a1 = ChangeId::from_bytes([0x11; 32]);
        let cid_a2 = ChangeId::from_bytes([0x12; 32]);
        let cid_a3 = ChangeId::from_bytes([0x13; 32]);
        let cid_b1 = ChangeId::from_bytes([0x21; 32]);
        let actor_clock = BTreeMap::from([
            ((actor_a, 1), cid_a1),
            ((actor_a, 2), cid_a2),
            ((actor_a, 3), cid_a3),
            ((actor_b, 1), cid_b1),
        ]);
        let actor_deps = BTreeMap::from([
            (cid_a1, BTreeSet::new()),
            (cid_a2, BTreeSet::from([cid_a1])),
            (cid_a3, BTreeSet::from([cid_a2])),
            (cid_b1, BTreeSet::from([cid_a2])),
        ]);
        let graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
            Version {
                actor_max: BTreeMap::from([(actor_a, 3), (actor_b, 1)]),
                heads: BTreeSet::from([cid_a3, cid_b1]),
            },
            actor_clock.clone(),
            actor_deps.clone(),
            std::iter::empty(),
        )
        .unwrap();

        struct GraphCtx;
        impl CausalContext for GraphCtx {
            fn operation_happens_before(&self, a: OperationId, b: OperationId) -> bool {
                if a.actor_id == b.actor_id {
                    return (a.actor_sequence, a.operation_index)
                        < (b.actor_sequence, b.operation_index);
                }
                a.actor_id == ActorId::from_bytes([0x0a; 16])
                    && a.actor_sequence <= 2
                    && b.actor_id == ActorId::from_bytes([0x0b; 16])
            }
        }

        let section_def_val = json_to_canonical(json!({
            "manifest_format": 1,
            "type_id": "com.irrumpe.section",
            "schema_version": 1,
            "state_profile": "core.generic.v1",
            "capabilities": [],
            "fields": {
                "section_key": {
                    "kind": "profile_state",
                    "state_class": "replicated",
                    "value_schema": { "type": "text", "max_bytes": 64 },
                    "required": true,
                    "immutable": true,
                    "unique_among_siblings": true
                }
            },
            "slots": {},
            "commands": [],
            "anchors": [],
            "migration_policy": "explicit_only"
        }));
        let section_def = ComponentDefinition::from_manifest(section_def_val.clone()).unwrap();
        let section_pinned = collab_types::PinnedDefinitionKey {
            type_id: section_def.key().type_id.clone(),
            schema_version: section_def.key().schema_version,
            definition_hash: section_def.hash(),
        };

        let policy = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![section_def.key().clone()],
                allowed_capabilities: Vec::new(),
                max: Some(16),
                leading: None,
            }),
            protected_definitions: Vec::new(),
            text_policy_overrides: Vec::new(),
        };

        let mut kernel = ComponentKernelMetadata::new(ComponentRegistry::official());
        kernel
            .set_scope_policy(op_policy_a, policy.clone(), &GraphCtx)
            .unwrap();
        kernel
            .append_registry_definitions(&[section_def_val], op_def, &GraphCtx)
            .unwrap();
        let comp_1 = kernel
            .create_generic(
                &ComponentCreate {
                    definition: section_pinned.clone(),
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("intro".into()),
                    )]),
                    references: BTreeMap::new(),
                },
                op_create_1,
                scope,
                &GraphCtx,
            )
            .unwrap()
            .component_id;
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: op_attach_1,
                    component_id: comp_1,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: collab_types::BlockRef::Start,
                        after: collab_types::BlockRef::End,
                    },
                },
                &GraphCtx,
            )
            .unwrap();
        let comp_2 = kernel
            .create_generic(
                &ComponentCreate {
                    definition: section_pinned,
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("intro".into()),
                    )]),
                    references: BTreeMap::new(),
                },
                op_create_2,
                scope,
                &GraphCtx,
            )
            .unwrap()
            .component_id;
        kernel
            .insert_placement(
                PlacementLogEntry {
                    operation_id: op_attach_2,
                    component_id: comp_2,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: collab_types::BlockRef::Start,
                        after: collab_types::BlockRef::End,
                    },
                },
                &GraphCtx,
            )
            .unwrap();

        let expected_diag = [collab_types::PlacementDiagnostic {
            operation_id: op_attach_2,
            component_id: comp_2,
            reason: PlacementConflictReason::DuplicateSiblingKey,
        }];
        assert_eq!(
            kernel.placement_diagnostics(),
            Some(expected_diag.as_slice())
        );

        let snap = Snapshot::from_parts(
            doc,
            scope,
            &graph,
            SnapshotMaterializedRefs {
                texts: &empty_texts,
                comments: &empty_comments,
            },
            kernel,
        );
        let blob = snap.snapshot_blob_bytes().unwrap();
        let decoded = Snapshot::decode_canonical(&blob).unwrap().0;
        assert_eq!(decoded.scope_policy().effective(), Some(&policy));
        assert_eq!(
            decoded.component_kernel.placement_diagnostics(),
            Some(expected_diag.as_slice())
        );
        decoded.clone().validate().unwrap();

        // 3. SP4: causally ordered pair of scope_policy entries is refused by validate().
        let mut bad_causal_pair = decoded.clone();
        bad_causal_pair.component_kernel.scope_policy =
            ScopePolicyState::from_sorted_entries(vec![
                ScopePolicyEntry {
                    operation_id: op_policy_a,
                    policy: policy.clone(),
                },
                ScopePolicyEntry {
                    operation_id: op_def, // actor_a seq 2, causally after op_policy_a (seq 1)!
                    policy: policy.clone(),
                },
            ])
            .unwrap();
        assert!(bad_causal_pair.validate().is_err());

        // 4. SP4: uncovered OperationId in scope_policy is refused by validate().
        let mut bad_uncovered = decoded.clone();
        bad_uncovered.component_kernel.scope_policy =
            ScopePolicyState::from_sorted_entries(vec![ScopePolicyEntry {
                operation_id: OperationId::new(ActorId::from_bytes([0xff; 16]), 1, 0).unwrap(),
                policy: policy.clone(),
            }])
            .unwrap();
        assert!(bad_uncovered.validate().is_err());

        // 5. SP4: ScopeRoot placement causally preceding op 132 is refused by validate().
        let mut bad_order_clock = actor_clock;
        let mut bad_order_deps = actor_deps;
        let cid_a4 = ChangeId::from_bytes([0x14; 32]);
        bad_order_clock.insert((actor_a, 4), cid_a4);
        bad_order_deps.insert(cid_a4, BTreeSet::from([cid_a3]));
        let bad_graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
            Version {
                actor_max: BTreeMap::from([(actor_a, 4), (actor_b, 1)]),
                heads: BTreeSet::from([cid_a4, cid_b1]),
            },
            bad_order_clock,
            bad_order_deps,
            std::iter::empty(),
        )
        .unwrap();
        let mut bad_kernel = decoded.component_kernel.clone();
        bad_kernel.scope_policy = ScopePolicyState::from_sorted_entries(vec![ScopePolicyEntry {
            operation_id: OperationId::new(actor_a, 4, 0).unwrap(),
            policy,
        }])
        .unwrap();
        let bad_order = Snapshot::from_parts(
            doc,
            scope,
            &bad_graph,
            SnapshotMaterializedRefs {
                texts: &empty_texts,
                comments: &empty_comments,
            },
            bad_kernel,
        );
        assert!(
            bad_order.validate().is_err(),
            "ScopeRoot placement causally preceding op 132 must be refused by SP4"
        );
    }

    #[test]
    fn item_15a_diagnose_manifest_refusal_reports_specific_sanitized_rules() {
        let to_cv = |v: Json| canonical_value_from_cbor(json_to_cbor(&v).unwrap()).unwrap();
        let base = || {
            json!({
                "manifest_format": 1,
                "type_id": "com.example.section",
                "schema_version": 1,
                "state_profile": "core.generic.v1",
                "fields": {},
                "slots": {},
                "commands": [],
                "anchors": [],
                "capabilities": ["core.flow-block"],
                "migration_policy": "explicit_only"
            })
        };

        // Valid manifest returns None.
        assert_eq!(
            ComponentDefinition::diagnose_manifest_refusal(&to_cv(base())),
            None
        );

        // 1. unique_among_siblings on optional or mutable field.
        for (required, immutable) in [(false, true), (true, false), (false, false)] {
            let mut m = base();
            m["fields"] = json!({
                "section_key": {
                    "kind": "profile_state",
                    "state_class": "replicated",
                    "required": required,
                    "immutable": immutable,
                    "unique_among_siblings": true,
                    "value_schema": { "type": "text", "max_bytes": 64 }
                }
            });
            let cv = to_cv(m);
            assert_eq!(
                ComponentDefinition::from_manifest(cv.clone()).unwrap_err(),
                CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
            );
            let detail = ComponentDefinition::diagnose_manifest_refusal(&cv).unwrap();
            assert_eq!(detail.code, "InvalidComponentDefinition");
            assert_eq!(
                detail.message,
                "reason=unique_among_siblings_requires_required_immutable; type_id=com.example.section; field=section_key;"
            );
        }

        // 2. plain text with allowed_marks or allowed_inlines.
        for key in ["allowed_marks", "allowed_inlines"] {
            let mut m = base();
            m["fields"] = json!({
                "title": {
                    "kind": "owned_resource",
                    "state_class": "replicated",
                    "required": true,
                    "primitive": "RText",
                    "text_policy": "plain",
                    key: []
                }
            });
            let cv = to_cv(m);
            assert_eq!(
                ComponentDefinition::from_manifest(cv.clone()).unwrap_err(),
                CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
            );
            let detail = ComponentDefinition::diagnose_manifest_refusal(&cv).unwrap();
            assert_eq!(
                detail.message,
                "reason=plain_text_forbids_allowed_marks_or_inlines; type_id=com.example.section; field=title;"
            );
        }

        // 3. unknown mark key (never echoes raw untrusted mark key string).
        {
            let mut m = base();
            m["fields"] = json!({
                "body": {
                    "kind": "owned_resource",
                    "state_class": "replicated",
                    "required": true,
                    "primitive": "RText",
                    "text_policy": "rich",
                    "allowed_marks": ["core.bold", "secret.evil-mark"]
                }
            });
            let cv = to_cv(m);
            assert_eq!(
                ComponentDefinition::from_manifest(cv.clone()).unwrap_err(),
                CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
            );
            let detail = ComponentDefinition::diagnose_manifest_refusal(&cv).unwrap();
            assert_eq!(
                detail.message,
                "reason=unknown_mark_key; type_id=com.example.section; field=body;"
            );
            assert!(!detail.message.contains("secret.evil-mark"));
        }

        // 4. unknown inline kind (never echoes raw untrusted inline string).
        {
            let mut m = base();
            m["fields"] = json!({
                "body": {
                    "kind": "owned_resource",
                    "state_class": "replicated",
                    "required": true,
                    "primitive": "RText",
                    "text_policy": "rich",
                    "allowed_inlines": ["core.secret-inline"]
                }
            });
            let cv = to_cv(m);
            assert_eq!(
                ComponentDefinition::from_manifest(cv.clone()).unwrap_err(),
                CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
            );
            let detail = ComponentDefinition::diagnose_manifest_refusal(&cv).unwrap();
            assert_eq!(
                detail.message,
                "reason=unknown_inline_kind; type_id=com.example.section; field=body;"
            );
            assert!(!detail.message.contains("core.secret-inline"));
        }

        // 5. undeclared core.* capability in capabilities and in slot allowed_capabilities.
        {
            let mut m = base();
            m["capabilities"] = json!(["core.evil"]);
            let cv = to_cv(m);
            let detail = ComponentDefinition::diagnose_manifest_refusal(&cv).unwrap();
            assert_eq!(
                detail.message,
                "reason=undeclared_core_capability; type_id=com.example.section;"
            );
            assert!(!detail.message.contains("core.evil"));
        }
        {
            let mut m = base();
            m["slots"] = json!({
                "children": {
                    "min": 0,
                    "max": null,
                    "allowed_definitions": [],
                    "allowed_capabilities": ["core.evil"]
                }
            });
            let cv = to_cv(m);
            let detail = ComponentDefinition::diagnose_manifest_refusal(&cv).unwrap();
            assert_eq!(
                detail.message,
                "reason=undeclared_core_capability; type_id=com.example.section; slot=children;"
            );
            assert!(!detail.message.contains("core.evil"));
        }

        // 6. empty slot admission.
        {
            let mut m = base();
            m["slots"] = json!({
                "children": {
                    "min": 0,
                    "max": null,
                    "allowed_definitions": []
                }
            });
            let cv = to_cv(m);
            let detail = ComponentDefinition::diagnose_manifest_refusal(&cv).unwrap();
            assert_eq!(
                detail.message,
                "reason=empty_slot_admission; type_id=com.example.section; slot=children;"
            );
        }

        // 7. invalid type_id (never leaks raw untrusted string), invalid_schema_version,
        // missing_or_unknown_manifest_key, invalid_value_schema, invalid_commands, invalid_anchors,
        // invalid_profile_shape, invalid_capability_id.
        {
            let mut m = base();
            m["type_id"] = json!("SECRET_INVALID_TYPE;foo=bar");
            let detail = ComponentDefinition::diagnose_manifest_refusal(&to_cv(m)).unwrap();
            assert_eq!(detail.message, "reason=invalid_type_id;");
            assert!(!detail.message.contains("SECRET_INVALID_TYPE"));
        }
        {
            let mut m = base();
            m["schema_version"] = json!(0);
            let detail = ComponentDefinition::diagnose_manifest_refusal(&to_cv(m)).unwrap();
            assert_eq!(
                detail.message,
                "reason=invalid_schema_version; type_id=com.example.section;"
            );
        }
        {
            let mut m = base();
            m["extra_unexpected"] = json!(true);
            let detail = ComponentDefinition::diagnose_manifest_refusal(&to_cv(m)).unwrap();
            assert_eq!(
                detail.message,
                "reason=missing_or_unknown_manifest_key; type_id=com.example.section;"
            );
        }
        {
            let mut m = base();
            m["fields"] = json!({
                "count": {
                    "kind": "profile_state",
                    "state_class": "replicated",
                    "required": false,
                    "immutable": false,
                    "value_schema": { "type": "integer", "minimum": 0 }
                }
            });
            let detail = ComponentDefinition::diagnose_manifest_refusal(&to_cv(m)).unwrap();
            assert_eq!(
                detail.message,
                "reason=invalid_value_schema; type_id=com.example.section; field=count;"
            );
        }
        {
            let mut m = base();
            m["commands"] =
                json!([{ "name": "bad", "runtime_command": "NotACommand", "atomic": true }]);
            let detail = ComponentDefinition::diagnose_manifest_refusal(&to_cv(m)).unwrap();
            assert_eq!(
                detail.message,
                "reason=invalid_commands; type_id=com.example.section;"
            );
        }
        {
            let mut m = base();
            m["anchors"] = json!(["unknown_anchor"]);
            let detail = ComponentDefinition::diagnose_manifest_refusal(&to_cv(m)).unwrap();
            assert_eq!(
                detail.message,
                "reason=invalid_anchors; type_id=com.example.section;"
            );
        }
        {
            let mut m = base();
            m["state_profile"] = json!("core.dataset.v3");
            let detail = ComponentDefinition::diagnose_manifest_refusal(&to_cv(m)).unwrap();
            assert_eq!(
                detail.message,
                "reason=invalid_profile_shape; type_id=com.example.section;"
            );
        }
        {
            let mut m = base();
            m["capabilities"] = json!(["INVALID_CAP_NAME"]);
            let detail = ComponentDefinition::diagnose_manifest_refusal(&to_cv(m)).unwrap();
            assert_eq!(
                detail.message,
                "reason=invalid_capability_id; type_id=com.example.section;"
            );
            assert!(!detail.message.contains("INVALID_CAP_NAME"));
        }
    }
}
