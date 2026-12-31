use collab_history::{
    decode_bulk_host_command, decode_bulk_host_step, decode_host_command,
    decode_successor_id_map as decode_successor_id_map_core, decode_successor_reapply_plan,
    decode_text_anchor, encode_created_identities, encode_placement_diagnostics_view,
    encode_predecessor_link, encode_seal_link, encode_successor_id_map,
    encode_successor_reapply_plan, encode_text_anchor_v1, PlacementDiagnosticView,
    PlacementDiagnosticsView, TEXT_ANCHOR_FORMAT_VERSION,
};
use collab_runtime::{
    BudgetMetric, BudgetReport, BudgetUsage, BudgetWarningLevel, DocumentRuntime,
};
use collab_snapshot::Snapshot;
use collab_types::{
    ActorId, AnchorAssociation, ArtifactKind, BatchDisposition, CanonicalValue, ChartProjection,
    CollabError, Command, CommandResult, CommentId, ComponentId, ComponentKernelError,
    CreatedIdentity, DatasetCellValue, DatasetFieldType, DocumentId, LimitKind, MarkBoundaryMode,
    MetadataValue, Patch, PatchBatchV1, PatchTarget, PlacementTarget, ProjectionCursor,
    ProjectionDiagnostic, ProjectionInstance, ProjectionRevision, RemovedState, ResyncReason,
    ScopeId, SnapshotInvariant, TableProjection, TextId, TransactionHandle, TransactionMetadata,
    UndoReason, CHANGE_FORMAT_VERSION, MAX_SNAPSHOT_BYTES_V1, PATCH_FORMAT_VERSION_V1,
    PROJECTION_PATCH_BATCH_VERSION, SYNC_PROTOCOL_FRAME_VERSION,
};
use wasm_bindgen::prelude::*;

/// Native C ABI generation version mirrored by this WebAssembly binding (`schemas/native-abi-v1.json`).
pub const NATIVE_ABI_VERSION_MAJOR: u16 = 1;
pub const NATIVE_ABI_VERSION_MINOR: u16 = 2;

/// The size of `ArcaCommand` in the native C ABI 1.2 generation that this binding belongs to.
pub const NATIVE_ABI_COMMAND_SIZE: u32 = 112;
/// The size of `ArcaCommitResult` in the native C ABI 1.2 generation that this binding belongs to.
pub const NATIVE_ABI_COMMIT_RESULT_SIZE: u32 = 144;

/// Capability flags matching `ARCA_CAP_ALL` (`0x000000E5`) in `collab-ffi`.
pub const WASM_ABI_CAP_CAUSAL_DATASET_REGISTERS: u32 = 1 << 0;
pub const WASM_ABI_CAP_PROJECTION_REVISIONS_V1: u32 = 1 << 2;
pub const WASM_ABI_CAP_COMPONENT_REGISTRY_ATTESTATION: u32 = 1 << 5;
pub const WASM_ABI_CAP_GENERIC_HOST_COMMANDS: u32 = 1 << 6;
pub const WASM_ABI_CAP_GENERIC_READS: u32 = 1 << 7;
pub const WASM_ABI_CAP_ALL: u32 = WASM_ABI_CAP_CAUSAL_DATASET_REGISTERS
    | WASM_ABI_CAP_PROJECTION_REVISIONS_V1
    | WASM_ABI_CAP_COMPONENT_REGISTRY_ATTESTATION
    | WASM_ABI_CAP_GENERIC_HOST_COMMANDS
    | WASM_ABI_CAP_GENERIC_READS;

const fn version_mask(version: u16) -> u32 {
    1 << (version - 1)
}

/// The layout record of the native ABI generation that this binding belongs to (RM4.5 review fix
/// F2). The WASM surface passes bytes and has no struct layout of its own, so the record exists for
/// the connector: it compares it with the generation that it was written against on first use, and
/// a generated package of another contract generation fails with a clear error instead of a
/// missing method. The sizes equal the structs of `schemas/native-abi-v1.json`, which `collab-ffi`
/// asserts against its real structs (`arca_abi_layout`).
#[wasm_bindgen(js_name = AbiLayout)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmAbiLayout {
    major: u16,
    minor: u16,
    command_size: u32,
    commit_result_size: u32,
}

impl WasmAbiLayout {
    /// The record of this build.
    pub fn current() -> Self {
        Self {
            major: NATIVE_ABI_VERSION_MAJOR,
            minor: NATIVE_ABI_VERSION_MINOR,
            command_size: NATIVE_ABI_COMMAND_SIZE,
            commit_result_size: NATIVE_ABI_COMMIT_RESULT_SIZE,
        }
    }
}

#[wasm_bindgen(js_class = AbiLayout)]
impl WasmAbiLayout {
    #[wasm_bindgen(getter)]
    pub fn major(&self) -> u16 {
        self.major
    }

    #[wasm_bindgen(getter)]
    pub fn minor(&self) -> u16 {
        self.minor
    }

    #[wasm_bindgen(getter, js_name = commandSize)]
    pub fn command_size(&self) -> u32 {
        self.command_size
    }

    #[wasm_bindgen(getter, js_name = commitResultSize)]
    pub fn commit_result_size(&self) -> u32 {
        self.commit_result_size
    }
}

/// The layout record of the native ABI generation of this binding (see [`WasmAbiLayout`]).
#[wasm_bindgen(js_name = abiLayout)]
pub fn abi_layout() -> WasmAbiLayout {
    WasmAbiLayout::current()
}

#[wasm_bindgen(js_name = AbiVersion)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmAbiVersion {
    major: u16,
    minor: u16,
}

#[wasm_bindgen(js_class = AbiVersion)]
impl WasmAbiVersion {
    #[wasm_bindgen(getter)]
    pub fn major(&self) -> u16 {
        self.major
    }

    #[wasm_bindgen(getter)]
    pub fn minor(&self) -> u16 {
        self.minor
    }
}

#[wasm_bindgen(js_name = abiVersion)]
pub fn abi_version() -> WasmAbiVersion {
    WasmAbiVersion {
        major: NATIVE_ABI_VERSION_MAJOR,
        minor: NATIVE_ABI_VERSION_MINOR,
    }
}

pub fn try_check_abi_version(
    expected_major: u16,
    minimum_minor: u16,
) -> Result<WasmAbiVersion, WasmError> {
    let actual = abi_version();
    if expected_major == actual.major && actual.minor >= minimum_minor {
        Ok(actual)
    } else {
        let requested = (u64::from(expected_major) << 16) | u64::from(minimum_minor);
        let supported = (u64::from(actual.major) << 16) | u64::from(actual.minor);
        Err(WasmError {
            code: "UnsupportedArtifactVersion".into(),
            message: format!(
                "unsupported native-abi version {expected_major}.{minimum_minor}; supported {}.{}",
                actual.major, actual.minor
            ),
            status: 17,
            subcode: 7,
            primary_value: requested,
            secondary_value: supported,
        })
    }
}

#[wasm_bindgen(js_name = checkAbiVersion)]
pub fn check_abi_version(
    expected_major: u16,
    minimum_minor: u16,
) -> Result<WasmAbiVersion, JsValue> {
    try_check_abi_version(expected_major, minimum_minor).map_err(JsValue::from)
}

#[wasm_bindgen(js_name = AbiCapabilities)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmAbiCapabilities {
    major: u16,
    minor: u16,
    default_change_body_version: u16,
    default_canonical_state_epoch: u16,
    default_snapshot_format_version: u16,
    default_protocol_version: u16,
    patch_format_version: u16,
    text_anchor_version: u16,
    supported_change_body_mask: u32,
    supported_state_epoch_mask: u32,
    supported_snapshot_version_mask: u32,
    supported_protocol_version_mask: u32,
    capability_flags: u32,
}

#[wasm_bindgen(js_class = AbiCapabilities)]
impl WasmAbiCapabilities {
    #[wasm_bindgen(getter)]
    pub fn major(&self) -> u16 {
        self.major
    }

    #[wasm_bindgen(getter)]
    pub fn minor(&self) -> u16 {
        self.minor
    }

    #[wasm_bindgen(getter, js_name = defaultChangeBodyVersion)]
    pub fn default_change_body_version(&self) -> u16 {
        self.default_change_body_version
    }

    #[wasm_bindgen(getter, js_name = defaultCanonicalStateEpoch)]
    pub fn default_canonical_state_epoch(&self) -> u16 {
        self.default_canonical_state_epoch
    }

    #[wasm_bindgen(getter, js_name = defaultSnapshotFormatVersion)]
    pub fn default_snapshot_format_version(&self) -> u16 {
        self.default_snapshot_format_version
    }

    #[wasm_bindgen(getter, js_name = defaultProtocolVersion)]
    pub fn default_protocol_version(&self) -> u16 {
        self.default_protocol_version
    }

    #[wasm_bindgen(getter, js_name = patchFormatVersion)]
    pub fn patch_format_version(&self) -> u16 {
        self.patch_format_version
    }

    #[wasm_bindgen(getter, js_name = textAnchorVersion)]
    pub fn text_anchor_version(&self) -> u16 {
        self.text_anchor_version
    }

    #[wasm_bindgen(getter, js_name = supportedChangeBodyMask)]
    pub fn supported_change_body_mask(&self) -> u32 {
        self.supported_change_body_mask
    }

    #[wasm_bindgen(getter, js_name = supportedStateEpochMask)]
    pub fn supported_state_epoch_mask(&self) -> u32 {
        self.supported_state_epoch_mask
    }

    #[wasm_bindgen(getter, js_name = supportedSnapshotVersionMask)]
    pub fn supported_snapshot_version_mask(&self) -> u32 {
        self.supported_snapshot_version_mask
    }

    #[wasm_bindgen(getter, js_name = supportedProtocolVersionMask)]
    pub fn supported_protocol_version_mask(&self) -> u32 {
        self.supported_protocol_version_mask
    }

    #[wasm_bindgen(getter, js_name = capabilityFlags)]
    pub fn capability_flags(&self) -> u32 {
        self.capability_flags
    }
}

#[wasm_bindgen(js_name = abiCapabilities)]
pub fn abi_capabilities() -> WasmAbiCapabilities {
    WasmAbiCapabilities {
        major: NATIVE_ABI_VERSION_MAJOR,
        minor: NATIVE_ABI_VERSION_MINOR,
        default_change_body_version: CHANGE_FORMAT_VERSION,
        default_canonical_state_epoch: collab_snapshot::CANONICAL_STATE_EPOCH,
        default_snapshot_format_version: collab_snapshot::SNAPSHOT_FORMAT_VERSION,
        default_protocol_version: SYNC_PROTOCOL_FRAME_VERSION,
        patch_format_version: PATCH_FORMAT_VERSION_V1,
        text_anchor_version: TEXT_ANCHOR_FORMAT_VERSION,
        supported_change_body_mask: version_mask(CHANGE_FORMAT_VERSION),
        supported_state_epoch_mask: version_mask(collab_snapshot::CANONICAL_STATE_EPOCH),
        supported_snapshot_version_mask: version_mask(collab_snapshot::SNAPSHOT_FORMAT_VERSION),
        supported_protocol_version_mask: version_mask(SYNC_PROTOCOL_FRAME_VERSION),
        capability_flags: WASM_ABI_CAP_ALL,
    }
}

#[wasm_bindgen(js_name = seedAgentEntropy)]
pub fn seed_agent_entropy(high: u64, low: u64) {
    ProjectionInstance::mix_agent_entropy(high);
    ProjectionInstance::mix_agent_entropy(low);
}

#[wasm_bindgen(js_name = ArcaRuntime)]
pub struct WasmRuntime {
    runtime: DocumentRuntime,
}

#[wasm_bindgen(js_name = ArcaError)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmError {
    code: String,
    message: String,
    status: u32,
    subcode: u32,
    primary_value: u64,
    secondary_value: u64,
}

#[wasm_bindgen(js_class = ArcaError)]
impl WasmError {
    #[wasm_bindgen(getter)]
    pub fn code(&self) -> String {
        self.code.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn message(&self) -> String {
        self.message.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn status(&self) -> u32 {
        self.status
    }

    #[wasm_bindgen(getter)]
    pub fn subcode(&self) -> u32 {
        self.subcode
    }

    #[wasm_bindgen(getter, js_name = primaryValue)]
    pub fn primary_value(&self) -> u64 {
        self.primary_value
    }

    #[wasm_bindgen(getter, js_name = secondaryValue)]
    pub fn secondary_value(&self) -> u64 {
        self.secondary_value
    }
}

#[wasm_bindgen(js_name = Utf16Range)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmUtf16Range {
    start: usize,
    len: usize,
}

#[wasm_bindgen(js_class = Utf16Range)]
impl WasmUtf16Range {
    #[wasm_bindgen(getter)]
    pub fn start(&self) -> usize {
        self.start
    }

    #[wasm_bindgen(getter)]
    pub fn len(&self) -> usize {
        self.len
    }

    #[wasm_bindgen(js_name = isEmpty)]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[wasm_bindgen(js_name = ScalarRange)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmScalarRange {
    start_scalar: usize,
    end_scalar: usize,
}

#[wasm_bindgen(js_class = ScalarRange)]
impl WasmScalarRange {
    #[wasm_bindgen(getter, js_name = startScalar)]
    pub fn start_scalar(&self) -> usize {
        self.start_scalar
    }

    #[wasm_bindgen(getter, js_name = endScalar)]
    pub fn end_scalar(&self) -> usize {
        self.end_scalar
    }
}

/// A placement in a patch: where a component is, or was, attached (ADR-0022 decision 9).
#[wasm_bindgen(js_name = PatchPlacement)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmPatchPlacement {
    target_kind: String,
    parent_id_hex: Option<String>,
    slot: Option<String>,
    index: u32,
}

#[wasm_bindgen(js_class = PatchPlacement)]
impl WasmPatchPlacement {
    /// `ScopeRoot` or `Slot`.
    #[wasm_bindgen(getter, js_name = targetKind)]
    pub fn target_kind(&self) -> String {
        self.target_kind.clone()
    }

    #[wasm_bindgen(getter, js_name = parentIdHex)]
    pub fn parent_id_hex(&self) -> Option<String> {
        self.parent_id_hex.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn slot(&self) -> Option<String> {
        self.slot.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn index(&self) -> u32 {
        self.index
    }
}

impl WasmPatchPlacement {
    fn new(target: &PlacementTarget, index: u32) -> Self {
        match target {
            PlacementTarget::ScopeRoot => Self {
                target_kind: "ScopeRoot".into(),
                parent_id_hex: None,
                slot: None,
                index,
            },
            PlacementTarget::ComponentSlot { parent, slot } => Self {
                target_kind: "Slot".into(),
                parent_id_hex: Some(parent.to_hex()),
                slot: Some(slot.clone()),
                index,
            },
        }
    }
}

/// A projection patch (ADR-0022 decision 9, patch-list version 1). Every patch carries its
/// `kind` name and its `kindTag` (the number of the kind table). The fields that apply to a kind
/// are set and the others are `undefined`. A kind that this build does not type has the kind name
/// `Unrecognized`, its raw canonical bytes in `rawHex`, and its resync target in `targetIdHex`
/// (rule P-U); `targetIdHex` is `undefined` when the target is the whole document.
#[wasm_bindgen(js_name = Patch)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WasmPatch {
    kind: String,
    kind_tag: u32,
    text_id_hex: Option<String>,
    range: Option<WasmUtf16Range>,
    text: Option<String>,
    comment_id_hex: Option<String>,
    component_id_hex: Option<String>,
    placement: Option<WasmPatchPlacement>,
    old_placement: Option<WasmPatchPlacement>,
    new_state: Option<String>,
    field_paths: Vec<(String, Option<String>)>,
    definition_hashes_hex: Vec<String>,
    raw_hex: Option<String>,
    target_id_hex: Option<String>,
}

#[wasm_bindgen(js_class = Patch)]
impl WasmPatch {
    #[wasm_bindgen(getter)]
    pub fn kind(&self) -> String {
        self.kind.clone()
    }

    #[wasm_bindgen(getter, js_name = kindTag)]
    pub fn kind_tag(&self) -> u32 {
        self.kind_tag
    }

    #[wasm_bindgen(getter, js_name = textIdHex)]
    pub fn text_id_hex(&self) -> Option<String> {
        self.text_id_hex.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn range(&self) -> Option<WasmUtf16Range> {
        self.range
    }

    #[wasm_bindgen(getter)]
    pub fn text(&self) -> Option<String> {
        self.text.clone()
    }

    #[wasm_bindgen(getter, js_name = commentIdHex)]
    pub fn comment_id_hex(&self) -> Option<String> {
        self.comment_id_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = componentIdHex)]
    pub fn component_id_hex(&self) -> Option<String> {
        self.component_id_hex.clone()
    }

    /// The new placement of `ComponentInserted` and `ComponentMoved`.
    #[wasm_bindgen(getter)]
    pub fn placement(&self) -> Option<WasmPatchPlacement> {
        self.placement.clone()
    }

    /// The old placement of `ComponentRemoved` (when the component was attached) and
    /// `ComponentMoved`.
    #[wasm_bindgen(getter, js_name = oldPlacement)]
    pub fn old_placement(&self) -> Option<WasmPatchPlacement> {
        self.old_placement.clone()
    }

    /// `Detached` or `Tombstoned`, for `ComponentRemoved`.
    #[wasm_bindgen(getter, js_name = newState)]
    pub fn new_state(&self) -> Option<String> {
        self.new_state.clone()
    }

    #[wasm_bindgen(js_name = fieldPathCount)]
    pub fn field_path_count(&self) -> usize {
        self.field_paths.len()
    }

    /// The field name of path `index` of a `ComponentChanged` patch.
    #[wasm_bindgen(js_name = fieldPathField)]
    pub fn field_path_field(&self, index: usize) -> Option<String> {
        self.field_paths.get(index).map(|(field, _)| field.clone())
    }

    /// The map key of path `index` of a `ComponentChanged` patch (`undefined` for a field that is
    /// not a map).
    #[wasm_bindgen(js_name = fieldPathKey)]
    pub fn field_path_key(&self, index: usize) -> Option<String> {
        self.field_paths.get(index).and_then(|(_, key)| key.clone())
    }

    /// The definition hashes of a `RegistryChanged` patch, as lowercase hexadecimal.
    #[wasm_bindgen(getter, js_name = definitionHashesHex)]
    pub fn definition_hashes_hex(&self) -> Vec<String> {
        self.definition_hashes_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = rawHex)]
    pub fn raw_hex(&self) -> Option<String> {
        self.raw_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = targetIdHex)]
    pub fn target_id_hex(&self) -> Option<String> {
        self.target_id_hex.clone()
    }
}

impl WasmPatch {
    fn from_patch(patch: &Patch) -> Self {
        let kind_tag = u32::try_from(patch.kind()).unwrap_or(u32::MAX);
        let base = |kind: &str| Self {
            kind: kind.into(),
            kind_tag,
            ..Self::default()
        };
        match patch {
            Patch::TextInserted {
                text_id,
                range,
                text,
            } => Self {
                text_id_hex: Some(text_id.to_hex()),
                range: Some(WasmUtf16Range {
                    start: range.start,
                    len: range.len,
                }),
                text: Some(text.clone()),
                ..base("TextInserted")
            },
            Patch::TextDeleted { text_id, range } => Self {
                text_id_hex: Some(text_id.to_hex()),
                range: Some(WasmUtf16Range {
                    start: range.start,
                    len: range.len,
                }),
                ..base("TextDeleted")
            },
            Patch::MarksChanged { text_id, range } => Self {
                text_id_hex: Some(text_id.to_hex()),
                range: Some(WasmUtf16Range {
                    start: range.start,
                    len: range.len,
                }),
                ..base("MarksChanged")
            },
            Patch::InlineChanged { text_id, range } => Self {
                text_id_hex: Some(text_id.to_hex()),
                range: Some(WasmUtf16Range {
                    start: range.start,
                    len: range.len,
                }),
                ..base("InlineChanged")
            },
            Patch::CommentChanged { comment_id } => Self {
                comment_id_hex: Some(comment_id.to_hex()),
                ..base("CommentChanged")
            },
            Patch::ComponentInserted {
                component_id,
                parent,
                index,
            } => Self {
                component_id_hex: Some(component_id.to_hex()),
                placement: Some(WasmPatchPlacement::new(parent, *index)),
                ..base("ComponentInserted")
            },
            Patch::ComponentRemoved {
                component_id,
                old_target,
                old_index,
                new_state,
            } => Self {
                component_id_hex: Some(component_id.to_hex()),
                old_placement: old_target
                    .as_ref()
                    .zip(*old_index)
                    .map(|(target, index)| WasmPatchPlacement::new(target, index)),
                new_state: Some(
                    match new_state {
                        RemovedState::Detached => "Detached",
                        RemovedState::Tombstoned => "Tombstoned",
                    }
                    .into(),
                ),
                ..base("ComponentRemoved")
            },
            Patch::ComponentMoved {
                component_id,
                old_target,
                old_index,
                new_target,
                new_index,
            } => Self {
                component_id_hex: Some(component_id.to_hex()),
                old_placement: Some(WasmPatchPlacement::new(old_target, *old_index)),
                placement: Some(WasmPatchPlacement::new(new_target, *new_index)),
                ..base("ComponentMoved")
            },
            Patch::ComponentChanged {
                component_id,
                field_paths,
            } => Self {
                component_id_hex: Some(component_id.to_hex()),
                field_paths: field_paths.clone(),
                ..base("ComponentChanged")
            },
            Patch::DerivedChanged { component_id } => Self {
                component_id_hex: Some(component_id.to_hex()),
                ..base("DerivedChanged")
            },
            Patch::RegistryChanged { definition_hashes } => Self {
                definition_hashes_hex: definition_hashes
                    .iter()
                    .map(|hash| collab_types::encode_hex(hash))
                    .collect(),
                ..base("RegistryChanged")
            },
            Patch::Unrecognized { raw, target, .. } => Self {
                raw_hex: Some(collab_types::encode_hex(raw)),
                target_id_hex: match target {
                    PatchTarget::Identifier(id) => Some(collab_types::encode_hex(id)),
                    PatchTarget::Document => None,
                },
                ..base("Unrecognized")
            },
        }
    }
}

/// Encodes canonical `patches` CBOR bytes and constructs structured [`WasmPatch`] views directly
/// from the in-memory runtime slice without re-decoding CBOR post-commit.
fn encode_and_decode_patches(patches: &[Patch]) -> Result<(Vec<u8>, Vec<WasmPatch>), CollabError> {
    let patches_bytes = Patch::encode_list_v1(patches)?;
    let structured = patches.iter().map(WasmPatch::from_patch).collect();
    Ok((patches_bytes, structured))
}

/// The canonical created-identities bytes and each identity as its kind and hex identifier.
type CreatedList = (Vec<u8>, Vec<(u8, String)>);

/// Encodes canonical `created-identities` CBOR bytes (ADR-0022 decision 2.1) and maps each
/// identity directly from the in-memory slice as its kind (0 component, 1 owned text, 2 comment,
/// 3 root text) and lowercase hex identifier without re-decoding CBOR post-commit.
fn encode_and_decode_created(created: &[CreatedIdentity]) -> Result<CreatedList, CollabError> {
    let bytes = encode_created_identities(created)?;
    let structured = created
        .iter()
        .map(|identity| match identity {
            CreatedIdentity::Component(id) => (0, id.to_hex()),
            CreatedIdentity::Text(id) => (1, id.to_hex()),
            CreatedIdentity::Comment(id) => (2, id.to_hex()),
            CreatedIdentity::RootText(id) => (3, id.to_hex()),
        })
        .collect();
    Ok((bytes, structured))
}

#[wasm_bindgen(js_name = Command)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmCommand {
    command: Command,
}

#[wasm_bindgen(js_class = Command)]
impl WasmCommand {
    #[wasm_bindgen(js_name = insertText)]
    pub fn insert_text(
        text_id_hex: &str,
        scalar_index: usize,
        text: &str,
    ) -> Result<WasmCommand, JsValue> {
        Self::try_insert_text(text_id_hex, scalar_index, text).map_err(js_error)
    }

    #[wasm_bindgen(js_name = deleteText)]
    pub fn delete_text(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
    ) -> Result<WasmCommand, JsValue> {
        Self::try_delete_text(text_id_hex, start_scalar, end_scalar).map_err(js_error)
    }

    #[wasm_bindgen(js_name = setMarkBool)]
    pub fn set_mark_bool(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: bool,
        boundary_mode: &str,
    ) -> Result<WasmCommand, JsValue> {
        Self::try_set_mark_bool(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = setMarkInt)]
    pub fn set_mark_int(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: i64,
        boundary_mode: &str,
    ) -> Result<WasmCommand, JsValue> {
        Self::try_set_mark_int(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = setMarkText)]
    pub fn set_mark_text(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: &str,
        boundary_mode: &str,
    ) -> Result<WasmCommand, JsValue> {
        Self::try_set_mark_text(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = setMark)]
    pub fn set_mark(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value_cbor: &[u8],
        boundary_mode: &str,
    ) -> Result<WasmCommand, JsValue> {
        Self::try_set_mark(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value_cbor,
            boundary_mode,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = clearMark)]
    pub fn clear_mark(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        boundary_mode: &str,
    ) -> Result<WasmCommand, JsValue> {
        Self::try_clear_mark(text_id_hex, start_scalar, end_scalar, key, boundary_mode)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = createTextComment)]
    pub fn create_text_comment(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        body: &str,
        created_by: &str,
        quoted_context: Option<String>,
    ) -> Result<WasmCommand, JsValue> {
        Self::try_create_text_comment(
            text_id_hex,
            start_scalar,
            end_scalar,
            body,
            created_by,
            quoted_context,
        )
        .map_err(js_error)
    }
}

impl WasmCommand {
    pub fn try_insert_text(
        text_id_hex: &str,
        scalar_index: usize,
        text: &str,
    ) -> Result<Self, CollabError> {
        Ok(Self {
            command: Command::InsertText {
                text_id: parse_text_id(text_id_hex)?,
                scalar_index,
                text: text.into(),
            },
        })
    }

    pub fn try_delete_text(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
    ) -> Result<Self, CollabError> {
        Ok(Self {
            command: Command::DeleteText {
                text_id: parse_text_id(text_id_hex)?,
                start_scalar,
                end_scalar,
            },
        })
    }

    pub fn try_set_mark_bool(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: bool,
        boundary_mode: &str,
    ) -> Result<Self, CollabError> {
        Ok(Self {
            command: Command::SetMark {
                text_id: parse_text_id(text_id_hex)?,
                start_scalar,
                end_scalar,
                key: key.into(),
                value: CanonicalValue::Bool(value),
                boundary_mode: parse_boundary_mode(boundary_mode)?,
            },
        })
    }

    pub fn try_set_mark_int(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: i64,
        boundary_mode: &str,
    ) -> Result<Self, CollabError> {
        Ok(Self {
            command: Command::SetMark {
                text_id: parse_text_id(text_id_hex)?,
                start_scalar,
                end_scalar,
                key: key.into(),
                value: CanonicalValue::Int(i128::from(value)),
                boundary_mode: parse_boundary_mode(boundary_mode)?,
            },
        })
    }

    pub fn try_set_mark_text(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: &str,
        boundary_mode: &str,
    ) -> Result<Self, CollabError> {
        Ok(Self {
            command: Command::SetMark {
                text_id: parse_text_id(text_id_hex)?,
                start_scalar,
                end_scalar,
                key: key.into(),
                value: CanonicalValue::Text(value.into()),
                boundary_mode: parse_boundary_mode(boundary_mode)?,
            },
        })
    }

    pub fn try_set_mark(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value_cbor: &[u8],
        boundary_mode: &str,
    ) -> Result<Self, CollabError> {
        Ok(Self {
            command: Command::SetMark {
                text_id: parse_text_id(text_id_hex)?,
                start_scalar,
                end_scalar,
                key: key.into(),
                value: decode_canonical_value_cbor(value_cbor)?,
                boundary_mode: parse_boundary_mode(boundary_mode)?,
            },
        })
    }

    pub fn try_clear_mark(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        boundary_mode: &str,
    ) -> Result<Self, CollabError> {
        Ok(Self {
            command: Command::ClearMark {
                text_id: parse_text_id(text_id_hex)?,
                start_scalar,
                end_scalar,
                key: key.into(),
                boundary_mode: parse_boundary_mode(boundary_mode)?,
            },
        })
    }

    pub fn try_create_text_comment(
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        body: &str,
        created_by: &str,
        quoted_context: Option<String>,
    ) -> Result<Self, CollabError> {
        // The host passes no comment identifier: the runtime derives the thread identity
        // (ADR-0022 decision 2.1), and the host reads it from the created list of the commit
        // result, as for the host command CreateComment (tag 5).
        Ok(Self {
            command: Command::CreateTextComment {
                text_id: parse_text_id(text_id_hex)?,
                start_scalar,
                end_scalar,
                body: body.into(),
                created_by: MetadataValue::Text(created_by.into()),
                quoted_context,
            },
        })
    }
}

#[wasm_bindgen(js_name = CommandBatch)]
#[derive(Debug, Default, Clone)]
pub struct WasmCommandBatch {
    commands: Vec<Command>,
}

#[wasm_bindgen(js_class = CommandBatch)]
impl WasmCommandBatch {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, command: &WasmCommand) {
        self.commands.push(command.command.clone());
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    #[wasm_bindgen(js_name = isEmpty)]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

#[wasm_bindgen(js_name = CommandResult)]
pub struct WasmCommandResult {
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
    created_bytes: Vec<u8>,
    created: Vec<(u8, String)>,
}

#[wasm_bindgen(js_class = CommandResult)]
impl WasmCommandResult {
    #[wasm_bindgen(getter, js_name = patchFormatVersion)]
    pub fn patch_format_version(&self) -> u16 {
        PATCH_FORMAT_VERSION_V1
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }

    /// The canonical `created-identities` list of the step (wire-protocol.cddl).
    #[wasm_bindgen(js_name = createdBytes)]
    pub fn created_bytes(&self) -> Vec<u8> {
        self.created_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = createdCount)]
    pub fn created_count(&self) -> usize {
        self.created.len()
    }

    /// Kind of the created identity at `index`: 0 component, 1 owned text, 2 comment, 3 root text.
    #[wasm_bindgen(js_name = createdKindAt)]
    pub fn created_kind_at(&self, index: usize) -> Option<u8> {
        self.created.get(index).map(|(kind, _)| *kind)
    }

    #[wasm_bindgen(js_name = createdIdHexAt)]
    pub fn created_id_hex_at(&self, index: usize) -> Option<String> {
        self.created.get(index).map(|(_, id)| id.clone())
    }
}

impl WasmCommandResult {
    fn from_runtime(result: CommandResult) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        let (created_bytes, created) = encode_and_decode_created(&result.created)?;
        Ok(Self {
            patches_bytes,
            patches,
            created_bytes,
            created,
        })
    }
}

#[wasm_bindgen(js_name = TableProjection)]
pub struct WasmTableProjection {
    projection: TableProjection,
    projection_bytes: Vec<u8>,
}

#[wasm_bindgen(js_class = TableProjection)]
impl WasmTableProjection {
    #[wasm_bindgen(getter, js_name = componentIdHex)]
    pub fn component_id_hex(&self) -> String {
        self.projection.component_id.to_hex()
    }

    #[wasm_bindgen(getter, js_name = datasetIdHex)]
    pub fn dataset_id_hex(&self) -> String {
        self.projection.dataset_id.to_hex()
    }

    #[wasm_bindgen(getter, js_name = fieldCount)]
    pub fn field_count(&self) -> usize {
        self.projection.fields.len()
    }

    #[wasm_bindgen(js_name = fieldIdAt)]
    pub fn field_id_at(&self, index: usize) -> Option<String> {
        self.projection
            .fields
            .get(index)
            .map(|field| field.field_id.clone())
    }

    #[wasm_bindgen(js_name = fieldTypeAt)]
    pub fn field_type_at(&self, index: usize) -> Option<String> {
        self.projection
            .fields
            .get(index)
            .map(|field| match field.field_type {
                DatasetFieldType::Text => "Text".into(),
                DatasetFieldType::Int => "Int".into(),
            })
    }

    #[wasm_bindgen(getter, js_name = rowCount)]
    pub fn row_count(&self) -> usize {
        self.projection.rows.len()
    }

    #[wasm_bindgen(js_name = rowIdAt)]
    pub fn row_id_at(&self, row_index: usize) -> Option<String> {
        self.projection
            .rows
            .get(row_index)
            .map(|row| row.row_id.clone())
    }

    #[wasm_bindgen(js_name = cellCountAt)]
    pub fn cell_count_at(&self, row_index: usize) -> usize {
        self.projection
            .rows
            .get(row_index)
            .map_or(0, |row| row.cells.len())
    }

    #[wasm_bindgen(js_name = cellFieldIdAt)]
    pub fn cell_field_id_at(&self, row_index: usize, cell_index: usize) -> Option<String> {
        self.projection
            .rows
            .get(row_index)
            .and_then(|row| row.cells.get(cell_index))
            .map(|(field_id, _)| field_id.clone())
    }

    #[wasm_bindgen(js_name = cellKindAt)]
    pub fn cell_kind_at(&self, row_index: usize, cell_index: usize) -> Option<String> {
        self.projection
            .rows
            .get(row_index)
            .and_then(|row| row.cells.get(cell_index))
            .map(|(_, value)| match value {
                None => "Null".into(),
                Some(DatasetCellValue::Text(_)) => "Text".into(),
                Some(DatasetCellValue::Int(_)) => "Int".into(),
            })
    }

    #[wasm_bindgen(js_name = cellTextAt)]
    pub fn cell_text_at(&self, row_index: usize, cell_index: usize) -> Option<String> {
        self.projection
            .rows
            .get(row_index)
            .and_then(|row| row.cells.get(cell_index))
            .and_then(|(_, value)| match value {
                Some(DatasetCellValue::Text(text)) => Some(text.clone()),
                _ => None,
            })
    }

    #[wasm_bindgen(js_name = cellIntAt)]
    pub fn cell_int_at(&self, row_index: usize, cell_index: usize) -> Option<i64> {
        self.projection
            .rows
            .get(row_index)
            .and_then(|row| row.cells.get(cell_index))
            .and_then(|(_, value)| match value {
                Some(DatasetCellValue::Int(int_val)) => Some(*int_val),
                _ => None,
            })
    }

    #[wasm_bindgen(js_name = projectionBytes)]
    pub fn projection_bytes(&self) -> Vec<u8> {
        self.projection_bytes.clone()
    }
}

#[wasm_bindgen(js_name = ChartProjection)]
pub struct WasmChartProjection {
    projection: ChartProjection,
    projection_bytes: Vec<u8>,
}

#[wasm_bindgen(js_class = ChartProjection)]
impl WasmChartProjection {
    #[wasm_bindgen(getter, js_name = componentIdHex)]
    pub fn component_id_hex(&self) -> String {
        self.projection.component_id.to_hex()
    }

    #[wasm_bindgen(getter, js_name = datasetIdHex)]
    pub fn dataset_id_hex(&self) -> String {
        self.projection.dataset_id.to_hex()
    }

    #[wasm_bindgen(getter, js_name = labelFieldId)]
    pub fn label_field_id(&self) -> String {
        self.projection.label_field_id.clone()
    }

    #[wasm_bindgen(getter, js_name = valueFieldId)]
    pub fn value_field_id(&self) -> String {
        self.projection.value_field_id.clone()
    }

    #[wasm_bindgen(getter, js_name = pointCount)]
    pub fn point_count(&self) -> usize {
        self.projection.points.len()
    }

    #[wasm_bindgen(js_name = pointRowIdAt)]
    pub fn point_row_id_at(&self, index: usize) -> Option<String> {
        self.projection
            .points
            .get(index)
            .map(|pt| pt.row_id.clone())
    }

    #[wasm_bindgen(js_name = pointLabelAt)]
    pub fn point_label_at(&self, index: usize) -> Option<String> {
        self.projection.points.get(index).map(|pt| pt.label.clone())
    }

    #[wasm_bindgen(js_name = pointValueAt)]
    pub fn point_value_at(&self, index: usize) -> Option<i64> {
        self.projection.points.get(index).map(|pt| pt.value)
    }

    #[wasm_bindgen(js_name = projectionBytes)]
    pub fn projection_bytes(&self) -> Vec<u8> {
        self.projection_bytes.clone()
    }
}

#[wasm_bindgen(js_class = ArcaRuntime)]
impl WasmRuntime {
    #[wasm_bindgen(constructor)]
    pub fn new(
        document_id_hex: &str,
        scope_id_hex: &str,
        actor_id_hex: &str,
    ) -> Result<WasmRuntime, JsValue> {
        Self::try_new(document_id_hex, scope_id_hex, actor_id_hex).map_err(js_error)
    }

    #[wasm_bindgen(js_name = fromSnapshot)]
    pub fn from_snapshot(
        snapshot_bytes: &[u8],
        actor_id_hex: &str,
    ) -> Result<WasmRuntime, JsValue> {
        Self::try_from_snapshot(snapshot_bytes, actor_id_hex).map_err(js_error)
    }

    #[wasm_bindgen(js_name = seedAgentEntropy)]
    pub fn runtime_seed_agent_entropy(high: u64, low: u64) {
        seed_agent_entropy(high, low);
    }

    #[wasm_bindgen(js_name = documentIdHex)]
    pub fn document_id_hex(&self) -> String {
        self.runtime.document_id().to_hex()
    }

    #[wasm_bindgen(js_name = scopeIdHex)]
    pub fn scope_id_hex(&self) -> String {
        self.runtime.scope_id().to_hex()
    }

    #[wasm_bindgen(js_name = actorIdHex)]
    pub fn actor_id_hex(&self) -> String {
        self.runtime.actor_id().to_hex()
    }

    #[wasm_bindgen(js_name = insertText)]
    pub fn insert_text(
        &mut self,
        text_id_hex: &str,
        scalar_index: usize,
        text: &str,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_insert_text(text_id_hex, scalar_index, text)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = deleteText)]
    pub fn delete_text(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_delete_text(text_id_hex, start_scalar, end_scalar)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = setMarkBool)]
    pub fn set_mark_bool(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: bool,
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_set_mark_bool(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = setMarkInt)]
    pub fn set_mark_int(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: i64,
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_set_mark_int(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = setMarkText)]
    pub fn set_mark_text(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: &str,
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_set_mark_text(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = setMark)]
    pub fn set_mark(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value_cbor: &[u8],
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_set_mark(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value_cbor,
            boundary_mode,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = clearMark)]
    pub fn clear_mark(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_clear_mark(text_id_hex, start_scalar, end_scalar, key, boundary_mode)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = createTextComment)]
    pub fn create_text_comment(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        body: &str,
        created_by: &str,
        quoted_context: Option<String>,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_create_text_comment(
            text_id_hex,
            start_scalar,
            end_scalar,
            body,
            created_by,
            quoted_context,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = beginTransaction)]
    pub fn begin_transaction(&mut self, undoable: bool) -> Result<u64, JsValue> {
        self.try_begin_transaction(undoable).map_err(js_error)
    }

    #[wasm_bindgen(js_name = executeCommand)]
    pub fn execute_command(
        &mut self,
        tx_handle: u64,
        command: &WasmCommand,
    ) -> Result<WasmCommandResult, JsValue> {
        self.try_execute_command(tx_handle, command)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = commitTransaction)]
    pub fn commit_transaction(&mut self, tx_handle: u64) -> Result<WasmCommitResult, JsValue> {
        self.try_commit_transaction(tx_handle)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = commitTransactionDeferredHash)]
    pub fn commit_transaction_deferred_hash(
        &mut self,
        tx_handle: u64,
    ) -> Result<WasmDeferredCommitResult, JsValue> {
        self.try_commit_transaction_deferred_hash(tx_handle)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = abortTransaction)]
    pub fn abort_transaction(&mut self, tx_handle: u64) -> Result<(), JsValue> {
        self.try_abort_transaction(tx_handle)
            .map_err(|err| self.runtime_js_error(err))
    }

    pub fn transact(
        &mut self,
        undoable: bool,
        batch: &WasmCommandBatch,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_transact(undoable, batch)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = transactDeferredHash)]
    pub fn transact_deferred_hash(
        &mut self,
        undoable: bool,
        batch: &WasmCommandBatch,
    ) -> Result<WasmDeferredCommitResult, JsValue> {
        self.try_transact_deferred_hash(undoable, batch)
            .map_err(|err| self.runtime_js_error(err))
    }

    /// Runs one host command as one atomic transaction (RM4.5 R4). `command` is canonical CBOR in
    /// the closed `host-command` grammar of schemas/wire-protocol.cddl: a step command (tags 1 to
    /// 13 and 15 to 19), committed as a one-command change, or a batch (tag 14), committed as one change. The
    /// result lists the created identities (`createdBytes`, `createdCount`, `createdKindAt`,
    /// `createdIdHexAt`).
    #[wasm_bindgen(js_name = transactHostCommand)]
    pub fn transact_host_command(
        &mut self,
        undoable: bool,
        command: &[u8],
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_transact_host_command(undoable, command)
            .map_err(|err| self.runtime_js_error(err))
    }

    /// Deferred-hash variant of `transactHostCommand` (ADR-0020 Amendment 1): commits the host
    /// command without computing canonical `KernelStateHash`. Call `stateHashHex()` on demand.
    #[wasm_bindgen(js_name = transactHostCommandDeferredHash)]
    pub fn transact_host_command_deferred_hash(
        &mut self,
        undoable: bool,
        command: &[u8],
    ) -> Result<WasmDeferredCommitResult, JsValue> {
        self.try_transact_host_command_deferred_hash(undoable, command)
            .map_err(|err| self.runtime_js_error(err))
    }

    /// Runs one host step command (tags 1 to 13 and 15 to 19) inside the open transaction `tx_handle`. The
    /// result carries the provisional patches and the identities that the step created, which a
    /// later step of the same transaction names (ADR-0022 rule I4). A batch is refused.
    #[wasm_bindgen(js_name = executeHostCommand)]
    pub fn execute_host_command(
        &mut self,
        tx_handle: u64,
        command: &[u8],
    ) -> Result<WasmCommandResult, JsValue> {
        self.try_execute_host_command(tx_handle, command)
            .map_err(|err| self.runtime_js_error(err))
    }

    /// Sets whether this local runtime session holds structural authoring privilege (`ADR-0027`),
    /// gating host command `19` (`SetScopePolicy`) and `scope_policy.protected_definitions`.
    #[wasm_bindgen(js_name = setAuthoringPrivileges)]
    pub fn set_authoring_privileges(&mut self, structural: bool) {
        self.runtime
            .set_authoring_privileges(collab_types::AuthoringPrivileges { structural });
    }

    /// Returns whether this local runtime session currently holds structural authoring privilege
    /// (`ADR-0027`).
    #[wasm_bindgen(js_name = hasStructuralPrivilege)]
    pub fn has_structural_privilege(&self) -> bool {
        self.runtime.authoring_privileges().structural
    }

    /// Sets the default `ChangeMetadata.principal_id` stamped onto locally authored changes
    /// (including transactions, chunked commits, undo, redo, and undo-to-mark) whenever the
    /// transaction metadata does not specify one explicitly (`SPEC-013`, `ADR-0029` §5.2).
    /// Passing `null`/`undefined` or an empty string clears the default principal.
    #[wasm_bindgen(js_name = setPrincipalId)]
    pub fn set_principal_id(&mut self, principal_id: Option<String>) {
        self.runtime.set_principal_id(principal_id);
    }

    /// Returns the default `ChangeMetadata.principal_id` configured on this runtime session, if
    /// any (`SPEC-013`, `ADR-0029` §5.2).
    #[wasm_bindgen(js_name = principalId)]
    pub fn principal_id(&self) -> Option<String> {
        self.runtime.principal_id().map(str::to_owned)
    }

    /// Sets the default `ChangeMetadata.origin` stamped onto locally authored changes whenever
    /// the transaction metadata does not specify one explicitly (`ADR-0031` G6 / Item 9).
    /// Passing `null`/`undefined` or an empty string clears the default origin.
    #[wasm_bindgen(js_name = setOrigin)]
    pub fn set_origin(&mut self, origin: Option<String>) {
        self.runtime.set_origin(origin);
    }

    /// Returns the default `ChangeMetadata.origin` configured on this runtime session, if any.
    #[wasm_bindgen(js_name = origin)]
    pub fn origin(&self) -> Option<String> {
        self.runtime.origin().map(str::to_owned)
    }

    /// Sets the default `arcanine.acting_for` attribution stamped onto locally authored changes
    /// (`ADR-0031` G6 / Item 9). Passing `null`/`undefined` or an empty string clears it.
    #[wasm_bindgen(js_name = setActingFor)]
    pub fn set_acting_for(&mut self, acting_for: Option<String>) {
        self.runtime.set_acting_for(acting_for);
    }

    /// Returns the default `arcanine.acting_for` attribution configured on this runtime session, if
    /// any.
    #[wasm_bindgen(js_name = actingFor)]
    pub fn acting_for(&self) -> Option<String> {
        self.runtime.acting_for().map(str::to_owned)
    }

    /// The state profiles that this build executes: the sorted `state-profile-id-set` that the
    /// sync Hello frames advertise (ADR-0022 decision 7, rule H1).
    #[wasm_bindgen(js_name = stateProfiles)]
    pub fn state_profiles(&self) -> Vec<String> {
        collab_snapshot::kernel::STATE_PROFILE_IDS
            .iter()
            .map(|id| (*id).to_owned())
            .collect()
    }

    /// The keys of the effective registry (the official definitions and every appended one) as a
    /// canonical `registry-keys` list (wire-protocol.cddl): `[definition-hash, type_id,
    /// schema_version]` per entry, sorted by definition hash. A host resolves a definition key to
    /// the hash that `transactHostCommand` pins through it (ADR-0022 rule R-c) and reports a key
    /// that two entries share (rule R-e); the full registry read belongs to RM6.
    #[wasm_bindgen(js_name = registryKeys)]
    pub fn registry_keys(&self) -> Result<Vec<u8>, JsValue> {
        self.try_registry_keys().map_err(js_error)
    }

    /// Answers one read query (`read-query`, wire-protocol.cddl) with the canonical CBOR of the
    /// view that it names (roadmap step 2, RM6): a component, the children of a target, a text,
    /// the comment identities, a comment, or the root texts. A read changes nothing.
    #[wasm_bindgen(js_name = read)]
    pub fn read(&self, query: &[u8]) -> Result<Vec<u8>, JsValue> {
        self.try_read(query).map_err(js_error)
    }

    #[wasm_bindgen(js_name = undoChange)]
    pub fn undo_change(&mut self, target_change_id_hex: &str) -> Result<WasmCommitResult, JsValue> {
        self.try_undo_change(target_change_id_hex).map_err(js_error)
    }

    #[wasm_bindgen(js_name = undoChangeDeferredHash)]
    pub fn undo_change_deferred_hash(
        &mut self,
        target_change_id_hex: &str,
    ) -> Result<WasmDeferredCommitResult, JsValue> {
        self.try_undo_change_deferred_hash(target_change_id_hex)
            .map_err(js_error)
    }

    /// Whether the session undo stack holds an entry (`arca_runtime_can_undo`, native-abi 1.2).
    #[wasm_bindgen(js_name = canUndo)]
    pub fn can_undo(&self) -> bool {
        self.runtime.can_undo()
    }

    /// Whether the session redo stack holds an entry (`arca_runtime_can_redo`, native-abi 1.2).
    #[wasm_bindgen(js_name = canRedo)]
    pub fn can_redo(&self) -> bool {
        self.runtime.can_redo()
    }

    /// Ends the current session undo entry (`arca_runtime_close_undo_group`, native-abi 1.2): the
    /// next local undoable transaction starts a new entry.
    #[wasm_bindgen(js_name = closeUndoGroup)]
    pub fn close_undo_group(&mut self) {
        self.runtime.close_undo_group();
    }

    /// Undoes the newest session undo entry as one local change (`arca_runtime_undo`,
    /// native-abi 1.2), or returns `undefined` when there is nothing to undo.
    #[wasm_bindgen(js_name = undo)]
    pub fn undo(&mut self) -> Result<Option<WasmCommitResult>, JsValue> {
        self.try_undo().map_err(|err| self.runtime_js_error(err))
    }

    /// Deferred-hash variant of `undo` (ADR-0020 Amendment 1).
    #[wasm_bindgen(js_name = undoDeferredHash)]
    pub fn undo_deferred_hash(&mut self) -> Result<Option<WasmDeferredCommitResult>, JsValue> {
        self.try_undo_deferred_hash()
            .map_err(|err| self.runtime_js_error(err))
    }

    /// Redoes the newest session redo entry as one local change (`arca_runtime_redo`,
    /// native-abi 1.2), or returns `undefined` when there is nothing to redo.
    #[wasm_bindgen(js_name = redo)]
    pub fn redo(&mut self) -> Result<Option<WasmCommitResult>, JsValue> {
        self.try_redo().map_err(|err| self.runtime_js_error(err))
    }

    /// Deferred-hash variant of `redo` (ADR-0020 Amendment 1).
    #[wasm_bindgen(js_name = redoDeferredHash)]
    pub fn redo_deferred_hash(&mut self) -> Result<Option<WasmDeferredCommitResult>, JsValue> {
        self.try_redo_deferred_hash()
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = applyChange)]
    pub fn apply_change(&mut self, change_bytes: &[u8]) -> Result<WasmApplyResult, JsValue> {
        self.try_apply_change(change_bytes).map_err(js_error)
    }

    #[wasm_bindgen(js_name = applyChangeDeferredHash)]
    pub fn apply_change_deferred_hash(
        &mut self,
        change_bytes: &[u8],
    ) -> Result<WasmDeferredApplyResult, JsValue> {
        self.try_apply_change_deferred_hash(change_bytes)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = applyChanges)]
    pub fn apply_changes(&mut self, changes_cbor: &[u8]) -> Result<WasmApplyResult, JsValue> {
        self.try_apply_changes(changes_cbor).map_err(js_error)
    }

    #[wasm_bindgen(js_name = applyChangesDeferredHash)]
    pub fn apply_changes_deferred_hash(
        &mut self,
        changes_cbor: &[u8],
    ) -> Result<WasmDeferredApplyResult, JsValue> {
        self.try_apply_changes_deferred_hash(changes_cbor)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = projectionCursor)]
    pub fn projection_cursor(&self) -> WasmProjectionCursor {
        WasmProjectionCursor::from_core(&self.runtime.projection_cursor())
    }

    #[wasm_bindgen(js_name = projectionSnapshot)]
    pub fn projection_snapshot(&self) -> Result<WasmProjectionSnapshot, JsValue> {
        self.try_projection_snapshot().map_err(js_error)
    }

    #[wasm_bindgen(js_name = transactProjectedHostCommand)]
    pub fn transact_projected_host_command(
        &mut self,
        expected_instance_id_hex: &str,
        expected_revision: u64,
        undoable: bool,
        command_cbor: &[u8],
    ) -> Result<WasmProjectedCommitResult, JsValue> {
        self.try_transact_projected_host_command(
            expected_instance_id_hex,
            expected_revision,
            undoable,
            command_cbor,
        )
        .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = transactProjectedHostCommandDeferredHash)]
    pub fn transact_projected_host_command_deferred_hash(
        &mut self,
        expected_instance_id_hex: &str,
        expected_revision: u64,
        undoable: bool,
        command_cbor: &[u8],
    ) -> Result<WasmProjectedDeferredCommitResult, JsValue> {
        self.try_transact_projected_host_command_deferred_hash(
            expected_instance_id_hex,
            expected_revision,
            undoable,
            command_cbor,
        )
        .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = applyChangesProjected)]
    pub fn apply_changes_projected(
        &mut self,
        changes_cbor: &[u8],
    ) -> Result<WasmProjectedApplyResult, JsValue> {
        self.try_apply_changes_projected(changes_cbor)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = applyChangesProjectedDeferredHash)]
    pub fn apply_changes_projected_deferred_hash(
        &mut self,
        changes_cbor: &[u8],
    ) -> Result<WasmProjectedDeferredApplyResult, JsValue> {
        self.try_apply_changes_projected_deferred_hash(changes_cbor)
            .map_err(js_error)
    }

    pub fn snapshot(&self) -> Result<WasmSnapshotArtifact, JsValue> {
        self.try_snapshot().map_err(js_error)
    }

    #[wasm_bindgen(js_name = stateHashHex)]
    pub fn state_hash_hex(&self) -> Result<String, JsValue> {
        self.try_state_hash_hex().map_err(js_error)
    }

    /// SHA-256 of the official registry file (ADR-0022 rule R-a), hex encoded. Sync
    /// peers attest it in ClientHello.
    #[wasm_bindgen(js_name = officialRegistrySha256Hex)]
    pub fn official_registry_sha256_hex(&self) -> String {
        collab_types::ComponentRegistryHash::from_bytes(
            collab_snapshot::kernel::official_registry_sha256(),
        )
        .to_hex()
    }

    #[wasm_bindgen(js_name = visibleText)]
    pub fn visible_text(&self, text_id_hex: &str) -> Result<String, JsValue> {
        self.try_visible_text(text_id_hex).map_err(js_error)
    }

    #[wasm_bindgen(js_name = anchorAt)]
    pub fn anchor_at(
        &self,
        text_id_hex: &str,
        scalar_index: usize,
        association: &str,
    ) -> Result<Vec<u8>, JsValue> {
        self.try_anchor_at(text_id_hex, scalar_index, association)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = resolveAnchor)]
    pub fn resolve_anchor(&self, anchor_bytes: &[u8]) -> Result<usize, JsValue> {
        self.try_resolve_anchor(anchor_bytes).map_err(js_error)
    }

    #[wasm_bindgen(js_name = resolveCommentRange)]
    pub fn resolve_comment_range(&self, comment_id_hex: &str) -> Result<WasmScalarRange, JsValue> {
        self.try_resolve_comment_range(comment_id_hex)
            .map_err(js_error)
    }

    #[wasm_bindgen(getter, js_name = textBlockCount)]
    pub fn text_block_count(&self) -> Result<usize, JsValue> {
        self.runtime
            .text_block_order()
            .map(|order| order.len())
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = textBlockIdAt)]
    pub fn text_block_id_at(&self, index: usize) -> Result<Option<String>, JsValue> {
        self.runtime
            .text_block_order()
            .map(|order| order.get(index).map(|id| id.to_hex()))
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = textBlockOrder)]
    pub fn text_block_order(&self) -> Result<Vec<String>, JsValue> {
        self.runtime
            .text_block_order()
            .map(|order| order.iter().map(|id| id.to_hex()).collect())
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = tableProjection)]
    pub fn table_projection(&self, view_id_hex: &str) -> Result<WasmTableProjection, JsValue> {
        self.try_table_projection(view_id_hex).map_err(js_error)
    }

    #[wasm_bindgen(js_name = chartProjection)]
    pub fn chart_projection(&self, view_id_hex: &str) -> Result<WasmChartProjection, JsValue> {
        self.try_chart_projection(view_id_hex).map_err(js_error)
    }

    #[wasm_bindgen(js_name = seal)]
    pub fn seal(
        &mut self,
        successor_document_id_hex: &str,
        successor_scope_id_hex: &str,
    ) -> Result<Vec<u8>, JsValue> {
        self.try_seal(successor_document_id_hex, successor_scope_id_hex)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = isSealed)]
    pub fn is_sealed(&self) -> bool {
        self.runtime.is_sealed()
    }

    #[wasm_bindgen(js_name = sealInfo)]
    pub fn seal_info(&self) -> Result<Option<Vec<u8>>, JsValue> {
        self.try_seal_info().map_err(js_error)
    }

    #[wasm_bindgen(js_name = genesisPredecessorLink)]
    pub fn genesis_predecessor_link(&self) -> Result<Option<Vec<u8>>, JsValue> {
        self.try_genesis_predecessor_link().map_err(js_error)
    }

    #[wasm_bindgen(js_name = seedSuccessor)]
    pub fn seed_successor(
        &self,
        successor_document_id_hex: &str,
        successor_scope_id_hex: &str,
        local_actor_id_hex: &str,
    ) -> Result<WasmSeededSuccessor, JsValue> {
        self.try_seed_successor(
            successor_document_id_hex,
            successor_scope_id_hex,
            local_actor_id_hex,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = planRefusedChangesReapply)]
    pub fn plan_refused_changes_reapply(
        &self,
        successor_document_id_hex: &str,
        successor_scope_id_hex: &str,
        changes_cbor: &[u8],
    ) -> Result<Vec<u8>, JsValue> {
        self.try_plan_refused_changes_reapply(
            successor_document_id_hex,
            successor_scope_id_hex,
            changes_cbor,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = planRefusedCommandsReapply)]
    pub fn plan_refused_commands_reapply(
        &self,
        successor_document_id_hex: &str,
        successor_scope_id_hex: &str,
        commands_cbor: &[u8],
    ) -> Result<Vec<u8>, JsValue> {
        self.try_plan_refused_commands_reapply(
            successor_document_id_hex,
            successor_scope_id_hex,
            commands_cbor,
        )
        .map_err(js_error)
    }

    #[wasm_bindgen(js_name = applyReapplyPlan)]
    pub fn apply_reapply_plan(
        &mut self,
        plan_bytes: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> Result<WasmReapplyPlanResult, JsValue> {
        self.try_apply_reapply_plan(plan_bytes, undoable, undo_group)
            .map_err(|err| self.runtime_js_error(err))
    }

    // ---- Wave 3 (ADR-0029) additive bindings ----

    #[wasm_bindgen(js_name = budgetUsage)]
    pub fn budget_usage(&self) -> WasmBudgetUsage {
        WasmBudgetUsage::from_core(self.runtime.budget_usage())
    }

    #[wasm_bindgen(js_name = budgetReport)]
    pub fn budget_report(&self) -> WasmBudgetReport {
        WasmBudgetReport::from_core(self.runtime.budget_report())
    }

    #[wasm_bindgen(js_name = checkedBudgetReport)]
    pub fn checked_budget_report(&mut self) -> Result<WasmBudgetReport, JsValue> {
        self.try_checked_budget_report()
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = exactBudgetReport)]
    pub fn exact_budget_report(&mut self) -> Result<WasmBudgetReport, JsValue> {
        self.try_exact_budget_report()
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = budgetReportCbor)]
    pub fn budget_report_cbor(&self) -> Vec<u8> {
        self.runtime.budget_report_cbor()
    }

    #[wasm_bindgen(js_name = undoDepth)]
    pub fn undo_depth(&self) -> usize {
        self.runtime.undo_depth()
    }

    #[wasm_bindgen(js_name = redoDepth)]
    pub fn redo_depth(&self) -> usize {
        self.runtime.redo_depth()
    }

    #[wasm_bindgen(js_name = undoMark)]
    pub fn undo_mark(&mut self) -> u64 {
        self.runtime.undo_mark()
    }

    /// Moves the undo and redo stacks of `previous` into this runtime, which replaces it in the
    /// same session. Returns `false` when this runtime lacks a change that the session authored.
    #[wasm_bindgen(js_name = adoptUndoHistory)]
    pub fn adopt_undo_history(&mut self, previous: &mut WasmRuntime) -> bool {
        self.runtime.adopt_undo_history(&mut previous.runtime)
    }

    #[wasm_bindgen(js_name = undoToMark)]
    pub fn undo_to_mark(&mut self, mark_id: u64) -> Result<WasmUndoToMarkResult, JsValue> {
        self.try_undo_to_mark(mark_id)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = undoToMarkDeferredHash)]
    pub fn undo_to_mark_deferred_hash(
        &mut self,
        mark_id: u64,
    ) -> Result<WasmDeferredUndoToMarkResult, JsValue> {
        self.try_undo_to_mark_deferred_hash(mark_id)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = commitTransactionChunked)]
    pub fn commit_transaction_chunked(
        &mut self,
        tx_handle: u64,
    ) -> Result<WasmChunkedCommitResult, JsValue> {
        self.try_commit_transaction_chunked(tx_handle)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = commitTransactionChunkedDeferredHash)]
    pub fn commit_transaction_chunked_deferred_hash(
        &mut self,
        tx_handle: u64,
    ) -> Result<WasmDeferredChunkedCommitResult, JsValue> {
        self.try_commit_transaction_chunked_deferred_hash(tx_handle)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = transactHostCommandChunked)]
    pub fn transact_host_command_chunked(
        &mut self,
        undoable: bool,
        command: &[u8],
    ) -> Result<WasmChunkedCommitResult, JsValue> {
        self.try_transact_host_command_chunked(undoable, command)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = transactHostCommandChunkedDeferredHash)]
    pub fn transact_host_command_chunked_deferred_hash(
        &mut self,
        undoable: bool,
        command: &[u8],
    ) -> Result<WasmDeferredChunkedCommitResult, JsValue> {
        self.try_transact_host_command_chunked_deferred_hash(undoable, command)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = tombstoneSubtree)]
    pub fn tombstone_subtree(
        &mut self,
        component_id_hex: &str,
        undoable: bool,
    ) -> Result<WasmCommitResult, JsValue> {
        self.try_tombstone_subtree(component_id_hex, undoable)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = tombstoneSubtreeDeferredHash)]
    pub fn tombstone_subtree_deferred_hash(
        &mut self,
        component_id_hex: &str,
        undoable: bool,
    ) -> Result<WasmDeferredCommitResult, JsValue> {
        self.try_tombstone_subtree_deferred_hash(component_id_hex, undoable)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = tombstoneSubtreeChunked)]
    pub fn tombstone_subtree_chunked(
        &mut self,
        component_id_hex: &str,
        undoable: bool,
    ) -> Result<WasmChunkedCommitResult, JsValue> {
        self.try_tombstone_subtree_chunked(component_id_hex, undoable)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = tombstoneSubtreeChunkedDeferredHash)]
    pub fn tombstone_subtree_chunked_deferred_hash(
        &mut self,
        component_id_hex: &str,
        undoable: bool,
    ) -> Result<WasmDeferredChunkedCommitResult, JsValue> {
        self.try_tombstone_subtree_chunked_deferred_hash(component_id_hex, undoable)
            .map_err(|err| self.runtime_js_error(err))
    }

    #[wasm_bindgen(js_name = placementDiagnostics)]
    pub fn placement_diagnostics(&self) -> Result<WasmPlacementDiagnostics, JsValue> {
        self.try_placement_diagnostics().map_err(js_error)
    }

    #[wasm_bindgen(js_name = lastErrorMessage)]
    pub fn last_error_message(&self) -> Option<String> {
        self.runtime.last_error_message().map(str::to_owned)
    }
}

impl WasmRuntime {
    pub fn try_new(
        document_id_hex: &str,
        scope_id_hex: &str,
        actor_id_hex: &str,
    ) -> Result<Self, CollabError> {
        let document_id = parse_document_id(document_id_hex)?;
        let scope_id = parse_scope_id(scope_id_hex)?;
        let actor_id = parse_actor_id(actor_id_hex)?;
        mix_id_entropy(document_id.as_bytes());
        mix_id_entropy(scope_id.as_bytes());
        mix_id_entropy(actor_id.as_bytes());
        Ok(Self {
            runtime: DocumentRuntime::new(document_id, scope_id, actor_id),
        })
    }

    pub fn try_from_snapshot(
        snapshot_bytes: &[u8],
        actor_id_hex: &str,
    ) -> Result<Self, CollabError> {
        let runtime = runtime_from_snapshot(snapshot_bytes, actor_id_hex)?;
        Ok(Self { runtime })
    }

    pub fn try_execute_single(
        &mut self,
        command: Command,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self
            .runtime
            .transact(TransactionMetadata::default(), &[command])?;
        WasmCommitResult::from_runtime(result)
    }

    pub fn try_insert_text(
        &mut self,
        text_id_hex: &str,
        scalar_index: usize,
        text: &str,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let cmd = WasmCommand::try_insert_text(text_id_hex, scalar_index, text)?;
        self.try_execute_single(cmd.command)
    }

    pub fn try_delete_text(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let cmd = WasmCommand::try_delete_text(text_id_hex, start_scalar, end_scalar)?;
        self.try_execute_single(cmd.command)
    }

    pub fn try_set_mark_bool(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: bool,
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let cmd = WasmCommand::try_set_mark_bool(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )?;
        self.try_execute_single(cmd.command)
    }

    pub fn try_set_mark_int(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: i64,
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let cmd = WasmCommand::try_set_mark_int(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )?;
        self.try_execute_single(cmd.command)
    }

    pub fn try_set_mark_text(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value: &str,
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let cmd = WasmCommand::try_set_mark_text(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        )?;
        self.try_execute_single(cmd.command)
    }

    pub fn try_set_mark(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        value_cbor: &[u8],
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let cmd = WasmCommand::try_set_mark(
            text_id_hex,
            start_scalar,
            end_scalar,
            key,
            value_cbor,
            boundary_mode,
        )?;
        self.try_execute_single(cmd.command)
    }

    pub fn try_clear_mark(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        key: &str,
        boundary_mode: &str,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let cmd =
            WasmCommand::try_clear_mark(text_id_hex, start_scalar, end_scalar, key, boundary_mode)?;
        self.try_execute_single(cmd.command)
    }

    pub fn try_create_text_comment(
        &mut self,
        text_id_hex: &str,
        start_scalar: usize,
        end_scalar: usize,
        body: &str,
        created_by: &str,
        quoted_context: Option<String>,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let cmd = WasmCommand::try_create_text_comment(
            text_id_hex,
            start_scalar,
            end_scalar,
            body,
            created_by,
            quoted_context,
        )?;
        self.try_execute_single(cmd.command)
    }

    pub fn try_begin_transaction(&mut self, undoable: bool) -> Result<u64, CollabError> {
        self.runtime.clear_last_error();
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        Ok(self.runtime.begin_transaction(metadata)?.0)
    }

    pub fn try_execute_command(
        &mut self,
        tx_handle: u64,
        command: &WasmCommand,
    ) -> Result<WasmCommandResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self
            .runtime
            .execute(TransactionHandle(tx_handle), command.command.clone())?;
        WasmCommandResult::from_runtime(result)
    }

    pub fn try_commit_transaction(
        &mut self,
        tx_handle: u64,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self.runtime.commit(TransactionHandle(tx_handle))?;
        WasmCommitResult::from_runtime(result)
    }

    pub fn try_commit_transaction_deferred_hash(
        &mut self,
        tx_handle: u64,
    ) -> Result<WasmDeferredCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self
            .runtime
            .commit_deferred_hash(TransactionHandle(tx_handle))?;
        WasmDeferredCommitResult::from_runtime(result)
    }

    pub fn try_abort_transaction(&mut self, tx_handle: u64) -> Result<(), CollabError> {
        self.runtime.clear_last_error();
        self.runtime.abort(TransactionHandle(tx_handle))
    }

    pub fn try_transact(
        &mut self,
        undoable: bool,
        batch: &WasmCommandBatch,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        let result = self.runtime.transact(metadata, &batch.commands)?;
        WasmCommitResult::from_runtime(result)
    }

    pub fn try_transact_deferred_hash(
        &mut self,
        undoable: bool,
        batch: &WasmCommandBatch,
    ) -> Result<WasmDeferredCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        let result = self
            .runtime
            .transact_deferred_hash(metadata, &batch.commands)?;
        WasmDeferredCommitResult::from_runtime(result)
    }

    pub fn try_registry_keys(&self) -> Result<Vec<u8>, CollabError> {
        self.runtime.component_registry().keys_cbor()
    }

    pub fn try_read(&self, query: &[u8]) -> Result<Vec<u8>, CollabError> {
        self.runtime.read(query)
    }

    pub fn wasm_error_from_runtime(&self, error: CollabError) -> WasmError {
        let should_enrich = matches!(
            error,
            CollabError::ComponentKernel(_)
                | CollabError::InvalidRange
                | CollabError::InvalidAnchor
                | CollabError::UnknownAtom
                | CollabError::UnknownChange
        );
        let mut wasm_err = wasm_error_from_collab(error);
        if should_enrich {
            if let Some(detail) = self.runtime.last_error_message().filter(|s| !s.is_empty()) {
                wasm_err.message = detail.to_owned();
            }
            let primary = self.runtime.last_error_primary_value();
            if wasm_err.primary_value == 0 && primary != 0 {
                wasm_err.primary_value = u64::from(primary);
            }
        }
        wasm_err
    }

    fn runtime_js_error(&self, error: CollabError) -> JsValue {
        self.wasm_error_from_runtime(error).into()
    }

    pub fn try_transact_host_command(
        &mut self,
        undoable: bool,
        command: &[u8],
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let (preconditions, commands) = decode_host_command(command)?.into_parts();
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        let result =
            self.runtime
                .transact_with_preconditions(metadata, &preconditions, &commands)?;
        WasmCommitResult::from_runtime(result)
    }

    pub fn try_transact_host_command_deferred_hash(
        &mut self,
        undoable: bool,
        command: &[u8],
    ) -> Result<WasmDeferredCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let (preconditions, commands) = decode_host_command(command)?.into_parts();
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        let result = self.runtime.transact_with_preconditions_deferred_hash(
            metadata,
            &preconditions,
            &commands,
        )?;
        WasmDeferredCommitResult::from_runtime(result)
    }

    pub fn try_execute_host_command(
        &mut self,
        tx_handle: u64,
        command: &[u8],
    ) -> Result<WasmCommandResult, CollabError> {
        self.runtime.clear_last_error();
        let command = decode_bulk_host_step(command)?;
        let result = self
            .runtime
            .execute(TransactionHandle(tx_handle), command)?;
        WasmCommandResult::from_runtime(result)
    }

    pub fn try_undo_change(
        &mut self,
        target_change_id_hex: &str,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let target_change_id = parse_change_id(target_change_id_hex)?;
        let result = self
            .runtime
            .undo_change(target_change_id, TransactionMetadata::default())?;
        WasmCommitResult::from_runtime(result)
    }

    pub fn try_undo_change_deferred_hash(
        &mut self,
        target_change_id_hex: &str,
    ) -> Result<WasmDeferredCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let target_change_id = parse_change_id(target_change_id_hex)?;
        let result = self
            .runtime
            .undo_change_deferred_hash(target_change_id, TransactionMetadata::default())?;
        WasmDeferredCommitResult::from_runtime(result)
    }

    pub fn try_undo(&mut self) -> Result<Option<WasmCommitResult>, CollabError> {
        self.runtime.clear_last_error();
        self.runtime
            .undo()?
            .map(WasmCommitResult::from_runtime)
            .transpose()
    }

    pub fn try_undo_deferred_hash(
        &mut self,
    ) -> Result<Option<WasmDeferredCommitResult>, CollabError> {
        self.runtime.clear_last_error();
        self.runtime
            .undo_deferred_hash()?
            .map(WasmDeferredCommitResult::from_runtime)
            .transpose()
    }

    pub fn try_redo(&mut self) -> Result<Option<WasmCommitResult>, CollabError> {
        self.runtime.clear_last_error();
        self.runtime
            .redo()?
            .map(WasmCommitResult::from_runtime)
            .transpose()
    }

    pub fn try_redo_deferred_hash(
        &mut self,
    ) -> Result<Option<WasmDeferredCommitResult>, CollabError> {
        self.runtime.clear_last_error();
        self.runtime
            .redo_deferred_hash()?
            .map(WasmDeferredCommitResult::from_runtime)
            .transpose()
    }

    pub fn try_apply_change(
        &mut self,
        change_bytes: &[u8],
    ) -> Result<WasmApplyResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self.runtime.apply_change(change_bytes)?;
        WasmApplyResult::from_runtime(result)
    }

    pub fn try_apply_change_deferred_hash(
        &mut self,
        change_bytes: &[u8],
    ) -> Result<WasmDeferredApplyResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self.runtime.apply_change_deferred_hash(change_bytes)?;
        WasmDeferredApplyResult::from_runtime(result)
    }

    pub fn try_apply_changes(
        &mut self,
        changes_cbor: &[u8],
    ) -> Result<WasmApplyResult, CollabError> {
        self.runtime.clear_last_error();
        let slices = decode_canonical_bstr_slices(changes_cbor)?;
        let result = self.runtime.apply_changes(slices)?;
        WasmApplyResult::from_runtime(result)
    }

    pub fn try_apply_changes_deferred_hash(
        &mut self,
        changes_cbor: &[u8],
    ) -> Result<WasmDeferredApplyResult, CollabError> {
        self.runtime.clear_last_error();
        let slices = decode_canonical_bstr_slices(changes_cbor)?;
        let result = self.runtime.apply_changes_deferred_hash(slices)?;
        WasmDeferredApplyResult::from_runtime(result)
    }

    pub fn try_projection_snapshot(&self) -> Result<WasmProjectionSnapshot, CollabError> {
        let proj = self.runtime.projection_snapshot();
        let artifact = WasmSnapshotArtifact::from_snapshot(&proj.snapshot)?;
        Ok(WasmProjectionSnapshot {
            cursor: WasmProjectionCursor::from_core(&proj.cursor),
            artifact,
        })
    }

    pub fn try_transact_projected_host_command(
        &mut self,
        expected_instance_id_hex: &str,
        expected_revision: u64,
        undoable: bool,
        command_cbor: &[u8],
    ) -> Result<WasmProjectedCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let raw_id = parse_component_id(expected_instance_id_hex)?;
        let expected_instance = ProjectionInstance::from_bytes(*raw_id.as_bytes())
            .map_err(|_| CollabError::ProjectionInstanceMismatch)?;
        let current_cursor = self.runtime.projection_cursor();
        if &expected_instance != current_cursor.instance() {
            return Err(CollabError::ProjectionInstanceMismatch);
        }
        if expected_revision != current_cursor.revision().0 {
            return Err(CollabError::StaleProjectionRevision {
                expected: expected_revision,
                actual: current_cursor.revision().0,
            });
        }
        let (preconditions, commands) = decode_host_command(command_cbor)?.into_parts();
        let base_revision = current_cursor.revision();
        let previous_quarantined = self.runtime.graph().quarantined().clone();
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        let commit =
            self.runtime
                .transact_with_preconditions(metadata, &preconditions, &commands)?;
        let mut diagnostics = Vec::new();
        let pending_count =
            self.runtime.graph().pending().len() + self.runtime.queued_remote_change_count();
        if pending_count != 0 {
            diagnostics.push(ProjectionDiagnostic::PendingDependencies {
                count: pending_count,
            });
        }
        let newly_quarantined: Vec<_> = self
            .runtime
            .graph()
            .quarantined()
            .difference(&previous_quarantined)
            .copied()
            .collect();
        if !newly_quarantined.is_empty() {
            diagnostics.push(ProjectionDiagnostic::Quarantined {
                changes: newly_quarantined,
            });
        }
        let after_cursor = self.runtime.projection_cursor();
        let batch = PatchBatchV1 {
            batch_version: PROJECTION_PATCH_BATCH_VERSION,
            patch_format_version: PATCH_FORMAT_VERSION_V1,
            instance: after_cursor.instance().clone(),
            base_revision,
            revision: after_cursor.revision(),
            patches: commit.patches.clone(),
            diagnostics,
        };
        let patch_batch_bytes = batch.encode_cbor_v1()?;
        let wasm_commit = WasmCommitResult::from_runtime(commit)?;
        Ok(WasmProjectedCommitResult {
            commit: wasm_commit,
            patch_batch_bytes,
        })
    }

    pub fn try_apply_changes_projected(
        &mut self,
        changes_cbor: &[u8],
    ) -> Result<WasmProjectedApplyResult, CollabError> {
        self.runtime.clear_last_error();
        let slices = decode_canonical_bstr_slices(changes_cbor)?;
        let projected = self.runtime.apply_changes_projected(slices)?;
        let state_hash = self.runtime.state_hash()?;
        let patch_batch_bytes = projected.batch.encode_cbor_v1()?;
        let (patches_bytes, patches) = encode_and_decode_patches(&projected.batch.patches)?;
        let apply = WasmApplyResult {
            accepted_changes: projected.accepted_changes,
            pending_changes: projected.pending_changes,
            state_hash_hex: state_hash.to_hex(),
            patches_bytes,
            patches,
        };
        Ok(WasmProjectedApplyResult {
            apply,
            patch_batch_bytes,
        })
    }

    pub fn try_transact_projected_host_command_deferred_hash(
        &mut self,
        expected_instance_id_hex: &str,
        expected_revision: u64,
        undoable: bool,
        command_cbor: &[u8],
    ) -> Result<WasmProjectedDeferredCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let raw_id = parse_component_id(expected_instance_id_hex)?;
        let expected_instance = ProjectionInstance::from_bytes(*raw_id.as_bytes())
            .map_err(|_| CollabError::ProjectionInstanceMismatch)?;
        let current_cursor = self.runtime.projection_cursor();
        if &expected_instance != current_cursor.instance() {
            return Err(CollabError::ProjectionInstanceMismatch);
        }
        if expected_revision != current_cursor.revision().0 {
            return Err(CollabError::StaleProjectionRevision {
                expected: expected_revision,
                actual: current_cursor.revision().0,
            });
        }
        let (preconditions, commands) = decode_host_command(command_cbor)?.into_parts();
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        if preconditions.is_empty() {
            let expected_cursor =
                ProjectionCursor::new(expected_instance, ProjectionRevision(expected_revision));
            let projected_commands: Vec<collab_runtime::ProjectionCommand> = commands
                .into_iter()
                .map(|command| collab_runtime::ProjectionCommand::AtRevision {
                    cursor: expected_cursor.clone(),
                    command,
                })
                .collect();
            let projected = self
                .runtime
                .transact_projected(metadata, &projected_commands)?;
            let created =
                created_identities_from_outbound(&self.runtime, &projected.outbound_change)?;
            let patch_batch_bytes = projected.batch.encode_cbor_v1()?;
            let (patches_bytes, patches) = encode_and_decode_patches(&projected.batch.patches)?;
            let (created_bytes, created_entries) = encode_and_decode_created(&created)?;
            let commit = WasmDeferredCommitResult {
                change_id_hex: projected.change_id.to_hex(),
                outbound_change: projected.outbound_change,
                patches_bytes,
                patches,
                created_bytes,
                created: created_entries,
            };
            return Ok(WasmProjectedDeferredCommitResult {
                commit,
                patch_batch_bytes,
            });
        }
        let base_revision = current_cursor.revision();
        let previous_quarantined = self.runtime.graph().quarantined().clone();
        let deferred = self.runtime.transact_with_preconditions_deferred_hash(
            metadata,
            &preconditions,
            &commands,
        )?;
        let mut diagnostics = Vec::new();
        let pending_count =
            self.runtime.graph().pending().len() + self.runtime.queued_remote_change_count();
        if pending_count != 0 {
            diagnostics.push(ProjectionDiagnostic::PendingDependencies {
                count: pending_count,
            });
        }
        let newly_quarantined: Vec<_> = self
            .runtime
            .graph()
            .quarantined()
            .difference(&previous_quarantined)
            .copied()
            .collect();
        if !newly_quarantined.is_empty() {
            diagnostics.push(ProjectionDiagnostic::Quarantined {
                changes: newly_quarantined,
            });
        }
        let after_cursor = self.runtime.projection_cursor();
        let batch = PatchBatchV1 {
            batch_version: PROJECTION_PATCH_BATCH_VERSION,
            patch_format_version: PATCH_FORMAT_VERSION_V1,
            instance: after_cursor.instance().clone(),
            base_revision,
            revision: after_cursor.revision(),
            patches: deferred.patches.clone(),
            diagnostics,
        };
        let patch_batch_bytes = batch.encode_cbor_v1()?;
        let commit = WasmDeferredCommitResult::from_runtime(deferred)?;
        Ok(WasmProjectedDeferredCommitResult {
            commit,
            patch_batch_bytes,
        })
    }

    pub fn try_apply_changes_projected_deferred_hash(
        &mut self,
        changes_cbor: &[u8],
    ) -> Result<WasmProjectedDeferredApplyResult, CollabError> {
        self.runtime.clear_last_error();
        let slices = decode_canonical_bstr_slices(changes_cbor)?;
        let projected = self.runtime.apply_changes_projected(slices)?;
        let patch_batch_bytes = projected.batch.encode_cbor_v1()?;
        let (patches_bytes, patches) = encode_and_decode_patches(&projected.batch.patches)?;
        let apply = WasmDeferredApplyResult {
            accepted_changes: projected.accepted_changes,
            pending_changes: projected.pending_changes,
            patches_bytes,
            patches,
        };
        Ok(WasmProjectedDeferredApplyResult {
            apply,
            patch_batch_bytes,
        })
    }

    pub fn try_snapshot(&self) -> Result<WasmSnapshotArtifact, CollabError> {
        let snapshot = self.runtime.current_snapshot();
        WasmSnapshotArtifact::from_snapshot(&snapshot)
    }

    pub fn try_state_hash_hex(&self) -> Result<String, CollabError> {
        self.runtime.state_hash().map(|hash| hash.to_hex())
    }

    pub fn try_visible_text(&self, text_id_hex: &str) -> Result<String, CollabError> {
        let text_id = parse_text_id(text_id_hex)?;
        Ok(self.runtime.visible_text(text_id))
    }

    pub fn try_anchor_at(
        &self,
        text_id_hex: &str,
        scalar_index: usize,
        association: &str,
    ) -> Result<Vec<u8>, CollabError> {
        let text_id = parse_text_id(text_id_hex)?;
        let assoc = parse_anchor_association(association)?;
        let anchor = self.runtime.anchor_at(text_id, scalar_index, assoc)?;
        encode_text_anchor_v1(&anchor)
    }

    pub fn try_resolve_anchor(&self, anchor_bytes: &[u8]) -> Result<usize, CollabError> {
        let anchor = decode_text_anchor(u64::from(TEXT_ANCHOR_FORMAT_VERSION), anchor_bytes)
            .map_err(|err| match err {
                CollabError::LimitExceeded { .. }
                | CollabError::AllocationFailed { .. }
                | CollabError::UnsupportedArtifactVersion { .. } => err,
                _ => CollabError::InvalidAnchor,
            })?;
        self.runtime.resolve_anchor(&anchor)
    }

    pub fn try_resolve_comment_range(
        &self,
        comment_id_hex: &str,
    ) -> Result<WasmScalarRange, CollabError> {
        let comment_id = parse_comment_id(comment_id_hex)?;
        let (start_scalar, end_scalar) = self.runtime.resolve_comment_range(comment_id)?;
        Ok(WasmScalarRange {
            start_scalar,
            end_scalar,
        })
    }

    pub fn try_table_projection(
        &self,
        view_id_hex: &str,
    ) -> Result<WasmTableProjection, CollabError> {
        let view_id = parse_component_id(view_id_hex)?;
        let projection = self.runtime.table_projection(view_id)?;
        let projection_bytes = projection.encode_v1()?;
        Ok(WasmTableProjection {
            projection,
            projection_bytes,
        })
    }

    pub fn try_chart_projection(
        &self,
        view_id_hex: &str,
    ) -> Result<WasmChartProjection, CollabError> {
        let view_id = parse_component_id(view_id_hex)?;
        let projection = self.runtime.chart_projection(view_id)?;
        let projection_bytes = projection.encode_v1()?;
        Ok(WasmChartProjection {
            projection,
            projection_bytes,
        })
    }

    pub fn try_seal(
        &mut self,
        successor_document_id_hex: &str,
        successor_scope_id_hex: &str,
    ) -> Result<Vec<u8>, CollabError> {
        self.runtime.clear_last_error();
        let succ_doc = parse_document_id(successor_document_id_hex)?;
        let succ_scope = parse_scope_id(successor_scope_id_hex)?;
        let seal = self.runtime.seal(succ_doc, succ_scope)?;
        encode_seal_link(&seal)
    }

    pub fn try_seal_info(&self) -> Result<Option<Vec<u8>>, CollabError> {
        match self.runtime.seal_info() {
            Some(seal) => encode_seal_link(seal).map(Some),
            None => Ok(None),
        }
    }

    pub fn try_genesis_predecessor_link(&self) -> Result<Option<Vec<u8>>, CollabError> {
        match self.runtime.genesis_predecessor_link() {
            Some(link) => encode_predecessor_link(&link).map(Some),
            None => Ok(None),
        }
    }

    pub fn try_seed_successor(
        &self,
        successor_document_id_hex: &str,
        successor_scope_id_hex: &str,
        local_actor_id_hex: &str,
    ) -> Result<WasmSeededSuccessor, CollabError> {
        let succ_doc = parse_document_id(successor_document_id_hex)?;
        let succ_scope = parse_scope_id(successor_scope_id_hex)?;
        let local_actor = parse_actor_id(local_actor_id_hex)?;
        mix_id_entropy(succ_doc.as_bytes());
        mix_id_entropy(succ_scope.as_bytes());
        mix_id_entropy(local_actor.as_bytes());
        let seeded = self
            .runtime
            .seed_successor(succ_doc, succ_scope, local_actor)?;
        let predecessor_bytes = encode_predecessor_link(&seeded.predecessor)?;
        let successor_id_map_cbor = encode_successor_id_map(&seeded.id_map)?;
        let seed_changes = seeded
            .seed_changes
            .into_iter()
            .map(|rec| rec.canonical_bytes().to_vec())
            .collect();
        Ok(WasmSeededSuccessor {
            runtime: Some(WasmRuntime {
                runtime: seeded.runtime,
            }),
            seed_actor_id_hex: seeded.seed_actor_id.to_hex(),
            seed_changes,
            predecessor_bytes,
            successor_id_map: WasmSuccessorIdMap::from_core(seeded.id_map, successor_id_map_cbor),
        })
    }

    pub fn try_plan_refused_changes_reapply(
        &self,
        successor_document_id_hex: &str,
        successor_scope_id_hex: &str,
        changes_cbor: &[u8],
    ) -> Result<Vec<u8>, CollabError> {
        let succ_doc = parse_document_id(successor_document_id_hex)?;
        let succ_scope = parse_scope_id(successor_scope_id_hex)?;
        let refused_changes = decode_canonical_bstr_list(changes_cbor)?;
        let plan = collab_runtime::plan_refused_changes_reapplication(
            &self.runtime.current_snapshot(),
            succ_doc,
            succ_scope,
            &refused_changes,
        )?;
        encode_successor_reapply_plan(&plan)
    }

    pub fn try_plan_refused_commands_reapply(
        &self,
        successor_document_id_hex: &str,
        successor_scope_id_hex: &str,
        commands_cbor: &[u8],
    ) -> Result<Vec<u8>, CollabError> {
        let succ_doc = parse_document_id(successor_document_id_hex)?;
        let succ_scope = parse_scope_id(successor_scope_id_hex)?;
        let refused_commands = decode_canonical_bstr_list(commands_cbor)?;
        let plan = collab_runtime::plan_refused_commands_reapplication(
            &self.runtime,
            succ_doc,
            succ_scope,
            &refused_commands,
        )?;
        encode_successor_reapply_plan(&plan)
    }

    pub fn try_apply_reapply_plan(
        &mut self,
        plan_bytes: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> Result<WasmReapplyPlanResult, CollabError> {
        self.runtime.clear_last_error();
        let plan = decode_successor_reapply_plan(plan_bytes)?;
        let metadata = TransactionMetadata {
            undoable,
            undo_group,
            ..TransactionMetadata::default()
        };
        let raw_commits = self.runtime.apply_reapply_plan(&plan, metadata)?;
        let mut commits = Vec::with_capacity(raw_commits.len());
        for c in raw_commits {
            commits.push(WasmCommitResult::from_runtime(c)?);
        }
        let state_hash_hex = self.runtime.state_hash()?.to_hex();
        Ok(WasmReapplyPlanResult {
            commits,
            state_hash_hex,
        })
    }

    pub fn try_checked_budget_report(&mut self) -> Result<WasmBudgetReport, CollabError> {
        self.runtime.clear_last_error();
        let report = self.runtime.checked_budget_report()?;
        Ok(WasmBudgetReport::from_core(report))
    }

    pub fn try_exact_budget_report(&mut self) -> Result<WasmBudgetReport, CollabError> {
        self.runtime.clear_last_error();
        let report = self.runtime.exact_budget_report()?;
        Ok(WasmBudgetReport::from_core(report))
    }

    pub fn try_undo_to_mark(&mut self, mark_id: u64) -> Result<WasmUndoToMarkResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self.runtime.undo_to_mark(mark_id)?;
        WasmUndoToMarkResult::from_runtime(result)
    }

    pub fn try_undo_to_mark_deferred_hash(
        &mut self,
        mark_id: u64,
    ) -> Result<WasmDeferredUndoToMarkResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self.runtime.undo_to_mark_deferred_hash(mark_id)?;
        WasmDeferredUndoToMarkResult::from_runtime(result)
    }

    pub fn try_commit_transaction_chunked(
        &mut self,
        tx_handle: u64,
    ) -> Result<WasmChunkedCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self
            .runtime
            .commit_transaction_chunked(TransactionHandle(tx_handle))?;
        WasmChunkedCommitResult::from_runtime(result)
    }

    pub fn try_commit_transaction_chunked_deferred_hash(
        &mut self,
        tx_handle: u64,
    ) -> Result<WasmDeferredChunkedCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let result = self
            .runtime
            .commit_transaction_chunked_deferred_hash(TransactionHandle(tx_handle))?;
        WasmDeferredChunkedCommitResult::from_runtime(result)
    }

    pub fn try_transact_host_command_chunked(
        &mut self,
        undoable: bool,
        command: &[u8],
    ) -> Result<WasmChunkedCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let deferred = self.try_transact_host_command_chunked_deferred_hash(undoable, command)?;
        let state_hash_hex = self.runtime.state_hash()?.to_hex();
        Ok(WasmChunkedCommitResult {
            group_id_hex: deferred.group_id_hex,
            change_ids: deferred.change_ids,
            outbound_changes: deferred.outbound_changes,
            state_hash_hex,
            patches_bytes: deferred.patches_bytes,
            patches: deferred.patches,
            created_bytes: deferred.created_bytes,
            created: deferred.created,
        })
    }

    pub fn try_transact_host_command_chunked_deferred_hash(
        &mut self,
        undoable: bool,
        command: &[u8],
    ) -> Result<WasmDeferredChunkedCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let (preconditions, commands) = decode_bulk_host_command(command)?.into_parts();
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        let result = self
            .runtime
            .transact_chunked_with_preconditions_gated_deferred_hash(
                metadata,
                &preconditions,
                &commands,
                collab_runtime::BudgetLimit::LocalReserve,
                false,
                |_| Ok::<(), std::convert::Infallible>(()),
            )
            .map_err(|err| match err {
                collab_runtime::StagedCommitError::Runtime(error) => error,
                collab_runtime::StagedCommitError::ConflictingDefinitions => {
                    unreachable!("refuse_conflicting_definitions is false")
                }
                collab_runtime::StagedCommitError::Persist(never) => match never {},
            })?;
        WasmDeferredChunkedCommitResult::from_runtime(result)
    }

    pub fn try_tombstone_subtree(
        &mut self,
        component_id_hex: &str,
        undoable: bool,
    ) -> Result<WasmCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let component_id = parse_component_id(component_id_hex)?;
        let result = self.runtime.tombstone_subtree(component_id, undoable)?;
        WasmCommitResult::from_runtime(result)
    }

    pub fn try_tombstone_subtree_deferred_hash(
        &mut self,
        component_id_hex: &str,
        undoable: bool,
    ) -> Result<WasmDeferredCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let component_id = parse_component_id(component_id_hex)?;
        let result = self
            .runtime
            .tombstone_subtree_deferred_hash(component_id, undoable)?;
        WasmDeferredCommitResult::from_runtime(result)
    }

    pub fn try_tombstone_subtree_chunked(
        &mut self,
        component_id_hex: &str,
        undoable: bool,
    ) -> Result<WasmChunkedCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let component_id = parse_component_id(component_id_hex)?;
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        let result = self
            .runtime
            .tombstone_subtree_chunked(metadata, component_id)?;
        WasmChunkedCommitResult::from_runtime(result)
    }

    pub fn try_tombstone_subtree_chunked_deferred_hash(
        &mut self,
        component_id_hex: &str,
        undoable: bool,
    ) -> Result<WasmDeferredChunkedCommitResult, CollabError> {
        self.runtime.clear_last_error();
        let component_id = parse_component_id(component_id_hex)?;
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        let result = self
            .runtime
            .tombstone_subtree_chunked_deferred_hash(metadata, component_id)?;
        WasmDeferredChunkedCommitResult::from_runtime(result)
    }

    pub fn try_placement_diagnostics(&self) -> Result<WasmPlacementDiagnostics, CollabError> {
        let raw = self.runtime.placement_diagnostics();
        let cbor_bytes = encode_placement_diagnostics_view(&PlacementDiagnosticsView(raw.clone()))?;
        let items = raw
            .into_iter()
            .map(WasmPlacementDiagnostic::from_core)
            .collect();
        Ok(WasmPlacementDiagnostics { items, cbor_bytes })
    }
}

#[wasm_bindgen(js_name = SeededSuccessor)]
pub struct WasmSeededSuccessor {
    runtime: Option<WasmRuntime>,
    seed_actor_id_hex: String,
    seed_changes: Vec<Vec<u8>>,
    predecessor_bytes: Vec<u8>,
    successor_id_map: WasmSuccessorIdMap,
}

#[wasm_bindgen(js_class = SeededSuccessor)]
impl WasmSeededSuccessor {
    pub fn runtime(&mut self) -> Result<WasmRuntime, JsValue> {
        self.try_take_runtime().map_err(js_error)
    }

    #[wasm_bindgen(getter, js_name = seedActorIdHex)]
    pub fn seed_actor_id_hex(&self) -> String {
        self.seed_actor_id_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = seedChangeCount)]
    pub fn seed_change_count(&self) -> usize {
        self.seed_changes.len()
    }

    #[wasm_bindgen(js_name = seedChangeAt)]
    pub fn seed_change_at(&self, index: usize) -> Option<Vec<u8>> {
        self.seed_changes.get(index).cloned()
    }

    #[wasm_bindgen(js_name = predecessorBytes)]
    pub fn predecessor_bytes(&self) -> Vec<u8> {
        self.predecessor_bytes.clone()
    }

    #[wasm_bindgen(js_name = successorIdMapCbor)]
    pub fn successor_id_map_cbor(&self) -> Vec<u8> {
        self.successor_id_map.cbor_bytes()
    }

    #[wasm_bindgen(js_name = successorIdMap)]
    pub fn successor_id_map(&self) -> WasmSuccessorIdMap {
        self.successor_id_map.clone()
    }
}

#[wasm_bindgen(js_name = BudgetUsage)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmBudgetUsage {
    live_components: usize,
    tombstoned_components: usize,
    definitions: usize,
    values_upper: u64,
    bytes_upper: u64,
}

impl WasmBudgetUsage {
    fn from_core(usage: BudgetUsage) -> Self {
        Self {
            live_components: usage.live_components,
            tombstoned_components: usage.tombstoned_components,
            definitions: usage.definitions,
            values_upper: usage.values_upper,
            bytes_upper: usage.bytes_upper,
        }
    }
}

#[wasm_bindgen(js_class = BudgetUsage)]
impl WasmBudgetUsage {
    #[wasm_bindgen(getter, js_name = liveComponents)]
    pub fn live_components(&self) -> usize {
        self.live_components
    }

    #[wasm_bindgen(getter, js_name = tombstonedComponents)]
    pub fn tombstoned_components(&self) -> usize {
        self.tombstoned_components
    }

    #[wasm_bindgen(getter)]
    pub fn definitions(&self) -> usize {
        self.definitions
    }

    #[wasm_bindgen(getter, js_name = valuesUpper)]
    pub fn values_upper(&self) -> u64 {
        self.values_upper
    }

    #[wasm_bindgen(getter, js_name = bytesUpper)]
    pub fn bytes_upper(&self) -> u64 {
        self.bytes_upper
    }
}

#[wasm_bindgen(js_name = BudgetMetric)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmBudgetMetric {
    kind: String,
    used: u64,
    limit: u64,
    exact: bool,
    basis_points: u16,
    warning: Option<String>,
    tier: u8,
}

impl WasmBudgetMetric {
    fn from_core(metric: BudgetMetric) -> Self {
        let tier = if metric.used >= metric.limit {
            3
        } else {
            match metric.warning {
                Some(BudgetWarningLevel::Critical90) => 2,
                Some(BudgetWarningLevel::Approaching80) => 1,
                None => 0,
            }
        };
        let warning = metric.warning.map(|level| match level {
            BudgetWarningLevel::Approaching80 => "Approaching80".to_owned(),
            BudgetWarningLevel::Critical90 => "Critical90".to_owned(),
        });
        Self {
            kind: metric.kind.registry_name().to_owned(),
            used: metric.used,
            limit: metric.limit,
            exact: metric.exact,
            basis_points: metric.basis_points,
            warning,
            tier,
        }
    }
}

#[wasm_bindgen(js_class = BudgetMetric)]
impl WasmBudgetMetric {
    #[wasm_bindgen(getter)]
    pub fn kind(&self) -> String {
        self.kind.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn used(&self) -> u64 {
        self.used
    }

    #[wasm_bindgen(getter)]
    pub fn limit(&self) -> u64 {
        self.limit
    }

    #[wasm_bindgen(getter)]
    pub fn exact(&self) -> bool {
        self.exact
    }

    #[wasm_bindgen(getter, js_name = basisPoints)]
    pub fn basis_points(&self) -> u16 {
        self.basis_points
    }

    #[wasm_bindgen(getter)]
    pub fn warning(&self) -> Option<String> {
        self.warning.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn tier(&self) -> u8 {
        self.tier
    }
}

#[wasm_bindgen(js_name = BudgetReport)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmBudgetReport {
    metrics: Vec<WasmBudgetMetric>,
    warnings: Vec<WasmBudgetMetric>,
}

impl WasmBudgetReport {
    fn from_core(report: BudgetReport) -> Self {
        Self {
            metrics: report
                .metrics
                .into_iter()
                .map(WasmBudgetMetric::from_core)
                .collect(),
            warnings: report
                .warnings
                .into_iter()
                .map(WasmBudgetMetric::from_core)
                .collect(),
        }
    }
}

#[wasm_bindgen(js_class = BudgetReport)]
impl WasmBudgetReport {
    #[wasm_bindgen(getter, js_name = metricCount)]
    pub fn metric_count(&self) -> usize {
        self.metrics.len()
    }

    #[wasm_bindgen(js_name = metricAt)]
    pub fn metric_at(&self, index: usize) -> Option<WasmBudgetMetric> {
        self.metrics.get(index).cloned()
    }

    #[wasm_bindgen(getter, js_name = warningCount)]
    pub fn warning_count(&self) -> usize {
        self.warnings.len()
    }

    #[wasm_bindgen(js_name = warningAt)]
    pub fn warning_at(&self, index: usize) -> Option<WasmBudgetMetric> {
        self.warnings.get(index).cloned()
    }

    #[wasm_bindgen(getter, js_name = hasWarnings)]
    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }

    #[wasm_bindgen(getter, js_name = hasCritical)]
    pub fn has_critical(&self) -> bool {
        self.warnings.iter().any(|m| m.tier >= 2)
    }
}

#[wasm_bindgen(js_name = UndoToMarkResult)]
#[derive(Debug, Clone)]
pub struct WasmUndoToMarkResult {
    mark_id: u64,
    change_ids: Vec<String>,
    outbound_changes: Vec<Vec<u8>>,
    state_hash_hex: String,
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
    can_undo: bool,
    can_redo: bool,
    undo_depth: usize,
    redo_depth: usize,
}

impl WasmUndoToMarkResult {
    fn from_runtime(result: collab_runtime::UndoToMarkResult) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        Ok(Self {
            mark_id: result.mark_id,
            change_ids: result
                .change_ids
                .into_iter()
                .map(|id| id.to_hex())
                .collect(),
            outbound_changes: result.changes,
            state_hash_hex: result.state_hash.to_hex(),
            patches_bytes,
            patches,
            can_undo: result.can_undo,
            can_redo: result.can_redo,
            undo_depth: result.undo_depth,
            redo_depth: result.redo_depth,
        })
    }
}

#[wasm_bindgen(js_class = UndoToMarkResult)]
impl WasmUndoToMarkResult {
    #[wasm_bindgen(getter, js_name = markId)]
    pub fn mark_id(&self) -> u64 {
        self.mark_id
    }

    #[wasm_bindgen(getter, js_name = changeCount)]
    pub fn change_count(&self) -> usize {
        self.change_ids.len()
    }

    #[wasm_bindgen(js_name = changeIdHexAt)]
    pub fn change_id_hex_at(&self, index: usize) -> Option<String> {
        self.change_ids.get(index).cloned()
    }

    #[wasm_bindgen(js_name = outboundChangeAt)]
    pub fn outbound_change_at(&self, index: usize) -> Option<Vec<u8>> {
        self.outbound_changes.get(index).cloned()
    }

    #[wasm_bindgen(getter, js_name = stateHashHex)]
    pub fn state_hash_hex(&self) -> String {
        self.state_hash_hex.clone()
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }

    #[wasm_bindgen(getter, js_name = canUndo)]
    pub fn can_undo(&self) -> bool {
        self.can_undo
    }

    #[wasm_bindgen(getter, js_name = canRedo)]
    pub fn can_redo(&self) -> bool {
        self.can_redo
    }

    #[wasm_bindgen(getter, js_name = undoDepth)]
    pub fn undo_depth(&self) -> usize {
        self.undo_depth
    }

    #[wasm_bindgen(getter, js_name = redoDepth)]
    pub fn redo_depth(&self) -> usize {
        self.redo_depth
    }
}

#[wasm_bindgen(js_name = DeferredUndoToMarkResult)]
#[derive(Debug, Clone)]
pub struct WasmDeferredUndoToMarkResult {
    mark_id: u64,
    change_ids: Vec<String>,
    outbound_changes: Vec<Vec<u8>>,
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
    can_undo: bool,
    can_redo: bool,
    undo_depth: usize,
    redo_depth: usize,
}

impl WasmDeferredUndoToMarkResult {
    fn from_runtime(result: collab_runtime::DeferredUndoToMarkResult) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        Ok(Self {
            mark_id: result.mark_id,
            change_ids: result
                .change_ids
                .into_iter()
                .map(|id| id.to_hex())
                .collect(),
            outbound_changes: result.changes,
            patches_bytes,
            patches,
            can_undo: result.can_undo,
            can_redo: result.can_redo,
            undo_depth: result.undo_depth,
            redo_depth: result.redo_depth,
        })
    }
}

#[wasm_bindgen(js_class = DeferredUndoToMarkResult)]
impl WasmDeferredUndoToMarkResult {
    #[wasm_bindgen(getter, js_name = markId)]
    pub fn mark_id(&self) -> u64 {
        self.mark_id
    }

    #[wasm_bindgen(getter, js_name = changeCount)]
    pub fn change_count(&self) -> usize {
        self.change_ids.len()
    }

    #[wasm_bindgen(js_name = changeIdHexAt)]
    pub fn change_id_hex_at(&self, index: usize) -> Option<String> {
        self.change_ids.get(index).cloned()
    }

    #[wasm_bindgen(js_name = outboundChangeAt)]
    pub fn outbound_change_at(&self, index: usize) -> Option<Vec<u8>> {
        self.outbound_changes.get(index).cloned()
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }

    #[wasm_bindgen(getter, js_name = canUndo)]
    pub fn can_undo(&self) -> bool {
        self.can_undo
    }

    #[wasm_bindgen(getter, js_name = canRedo)]
    pub fn can_redo(&self) -> bool {
        self.can_redo
    }

    #[wasm_bindgen(getter, js_name = undoDepth)]
    pub fn undo_depth(&self) -> usize {
        self.undo_depth
    }

    #[wasm_bindgen(getter, js_name = redoDepth)]
    pub fn redo_depth(&self) -> usize {
        self.redo_depth
    }
}

#[wasm_bindgen(js_name = ChunkedCommitResult)]
#[derive(Debug, Clone)]
pub struct WasmChunkedCommitResult {
    group_id_hex: String,
    change_ids: Vec<String>,
    outbound_changes: Vec<Vec<u8>>,
    state_hash_hex: String,
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
    created_bytes: Vec<u8>,
    created: Vec<(u8, String)>,
}

impl WasmChunkedCommitResult {
    fn from_runtime(result: collab_runtime::ChunkedCommitResult) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        let (created_bytes, created) = encode_and_decode_created(&result.created)?;
        let change_ids = result.changes.iter().map(|c| c.id().to_hex()).collect();
        let outbound_changes = result
            .changes
            .iter()
            .map(|c| c.canonical_bytes().to_vec())
            .collect();
        Ok(Self {
            group_id_hex: collab_types::encode_hex(&result.group_id),
            change_ids,
            outbound_changes,
            state_hash_hex: result.state_hash.to_hex(),
            patches_bytes,
            patches,
            created_bytes,
            created,
        })
    }
}

#[wasm_bindgen(js_class = ChunkedCommitResult)]
impl WasmChunkedCommitResult {
    #[wasm_bindgen(getter, js_name = groupIdHex)]
    pub fn group_id_hex(&self) -> String {
        self.group_id_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = changeCount)]
    pub fn change_count(&self) -> usize {
        self.change_ids.len()
    }

    #[wasm_bindgen(js_name = changeIdHexAt)]
    pub fn change_id_hex_at(&self, index: usize) -> Option<String> {
        self.change_ids.get(index).cloned()
    }

    #[wasm_bindgen(js_name = outboundChangeAt)]
    pub fn outbound_change_at(&self, index: usize) -> Option<Vec<u8>> {
        self.outbound_changes.get(index).cloned()
    }

    #[wasm_bindgen(getter, js_name = stateHashHex)]
    pub fn state_hash_hex(&self) -> String {
        self.state_hash_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = patchFormatVersion)]
    pub fn patch_format_version(&self) -> u16 {
        PATCH_FORMAT_VERSION_V1
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }

    #[wasm_bindgen(js_name = createdBytes)]
    pub fn created_bytes(&self) -> Vec<u8> {
        self.created_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = createdCount)]
    pub fn created_count(&self) -> usize {
        self.created.len()
    }

    #[wasm_bindgen(js_name = createdKindAt)]
    pub fn created_kind_at(&self, index: usize) -> Option<u8> {
        self.created.get(index).map(|(kind, _)| *kind)
    }

    #[wasm_bindgen(js_name = createdIdHexAt)]
    pub fn created_id_hex_at(&self, index: usize) -> Option<String> {
        self.created.get(index).map(|(_, id)| id.clone())
    }
}

#[wasm_bindgen(js_name = DeferredChunkedCommitResult)]
#[derive(Debug, Clone)]
pub struct WasmDeferredChunkedCommitResult {
    group_id_hex: String,
    change_ids: Vec<String>,
    outbound_changes: Vec<Vec<u8>>,
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
    created_bytes: Vec<u8>,
    created: Vec<(u8, String)>,
}

impl WasmDeferredChunkedCommitResult {
    fn from_runtime(
        result: collab_runtime::DeferredChunkedCommitResult,
    ) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        let (created_bytes, created) = encode_and_decode_created(&result.created)?;
        let change_ids = result.changes.iter().map(|c| c.id().to_hex()).collect();
        let outbound_changes = result
            .changes
            .iter()
            .map(|c| c.canonical_bytes().to_vec())
            .collect();
        Ok(Self {
            group_id_hex: collab_types::encode_hex(&result.group_id),
            change_ids,
            outbound_changes,
            patches_bytes,
            patches,
            created_bytes,
            created,
        })
    }
}

#[wasm_bindgen(js_class = DeferredChunkedCommitResult)]
impl WasmDeferredChunkedCommitResult {
    #[wasm_bindgen(getter, js_name = groupIdHex)]
    pub fn group_id_hex(&self) -> String {
        self.group_id_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = changeCount)]
    pub fn change_count(&self) -> usize {
        self.change_ids.len()
    }

    #[wasm_bindgen(js_name = changeIdHexAt)]
    pub fn change_id_hex_at(&self, index: usize) -> Option<String> {
        self.change_ids.get(index).cloned()
    }

    #[wasm_bindgen(js_name = outboundChangeAt)]
    pub fn outbound_change_at(&self, index: usize) -> Option<Vec<u8>> {
        self.outbound_changes.get(index).cloned()
    }

    #[wasm_bindgen(getter, js_name = patchFormatVersion)]
    pub fn patch_format_version(&self) -> u16 {
        PATCH_FORMAT_VERSION_V1
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }

    #[wasm_bindgen(js_name = createdBytes)]
    pub fn created_bytes(&self) -> Vec<u8> {
        self.created_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = createdCount)]
    pub fn created_count(&self) -> usize {
        self.created.len()
    }

    #[wasm_bindgen(js_name = createdKindAt)]
    pub fn created_kind_at(&self, index: usize) -> Option<u8> {
        self.created.get(index).map(|(kind, _)| *kind)
    }

    #[wasm_bindgen(js_name = createdIdHexAt)]
    pub fn created_id_hex_at(&self, index: usize) -> Option<String> {
        self.created.get(index).map(|(_, id)| id.clone())
    }
}

#[wasm_bindgen(js_name = PlacementDiagnostic)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmPlacementDiagnostic {
    actor_id_hex: String,
    actor_sequence: u64,
    op_index: u32,
    component_id_hex: String,
    reason: String,
    reason_code: u8,
    target_kind: Option<String>,
    target_parent_hex: Option<String>,
    target_slot: Option<String>,
}

impl WasmPlacementDiagnostic {
    fn from_core(diag: PlacementDiagnosticView) -> Self {
        let (target_kind, target_parent_hex, target_slot) = match diag.target {
            None => (None, None, None),
            Some(PlacementTarget::ScopeRoot) => (Some("ScopeRoot".to_owned()), None, None),
            Some(PlacementTarget::ComponentSlot { parent, slot }) => (
                Some("ComponentSlot".to_owned()),
                Some(parent.to_hex()),
                Some(slot),
            ),
        };
        Self {
            actor_id_hex: diag.operation_id.actor_id.to_hex(),
            actor_sequence: diag.operation_id.actor_sequence,
            op_index: diag.operation_id.operation_index,
            component_id_hex: diag.component_id.to_hex(),
            reason: format!("{:?}", diag.reason),
            reason_code: diag.reason.as_code(),
            target_kind,
            target_parent_hex,
            target_slot,
        }
    }
}

#[wasm_bindgen(js_class = PlacementDiagnostic)]
impl WasmPlacementDiagnostic {
    #[wasm_bindgen(getter, js_name = actorIdHex)]
    pub fn actor_id_hex(&self) -> String {
        self.actor_id_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = actorSequence)]
    pub fn actor_sequence(&self) -> u64 {
        self.actor_sequence
    }

    #[wasm_bindgen(getter, js_name = opIndex)]
    pub fn op_index(&self) -> u32 {
        self.op_index
    }

    #[wasm_bindgen(getter, js_name = componentIdHex)]
    pub fn component_id_hex(&self) -> String {
        self.component_id_hex.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn reason(&self) -> String {
        self.reason.clone()
    }

    #[wasm_bindgen(getter, js_name = reasonCode)]
    pub fn reason_code(&self) -> u8 {
        self.reason_code
    }

    #[wasm_bindgen(getter, js_name = targetKind)]
    pub fn target_kind(&self) -> Option<String> {
        self.target_kind.clone()
    }

    #[wasm_bindgen(getter, js_name = targetParentHex)]
    pub fn target_parent_hex(&self) -> Option<String> {
        self.target_parent_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = targetSlot)]
    pub fn target_slot(&self) -> Option<String> {
        self.target_slot.clone()
    }
}

#[wasm_bindgen(js_name = PlacementDiagnostics)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmPlacementDiagnostics {
    items: Vec<WasmPlacementDiagnostic>,
    cbor_bytes: Vec<u8>,
}

#[wasm_bindgen(js_class = PlacementDiagnostics)]
impl WasmPlacementDiagnostics {
    #[wasm_bindgen(getter)]
    pub fn count(&self) -> usize {
        self.items.len()
    }

    pub fn at(&self, index: usize) -> Option<WasmPlacementDiagnostic> {
        self.items.get(index).cloned()
    }

    #[wasm_bindgen(js_name = cborBytes)]
    pub fn cbor_bytes(&self) -> Vec<u8> {
        self.cbor_bytes.clone()
    }
}

#[wasm_bindgen(js_name = SuccessorIdMap)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmSuccessorIdMap {
    map: collab_types::SuccessorIdMap,
    components: Vec<(String, String)>,
    texts: Vec<(String, String)>,
    comments: Vec<(String, String)>,
    seed_text_run_keys: Vec<String>,
    cbor_bytes: Vec<u8>,
}

impl WasmSuccessorIdMap {
    fn from_core(map: collab_types::SuccessorIdMap, cbor_bytes: Vec<u8>) -> Self {
        let components = map
            .components
            .iter()
            .map(|(old, new)| (old.to_hex(), new.to_hex()))
            .collect();
        let texts = map
            .texts
            .iter()
            .map(|(old, new)| (old.to_hex(), new.to_hex()))
            .collect();
        let comments = map
            .comments
            .iter()
            .map(|(old, new)| (old.to_hex(), new.to_hex()))
            .collect();
        let seed_text_run_keys = map.seed_text_runs.keys().map(|id| id.to_hex()).collect();
        Self {
            map,
            components,
            texts,
            comments,
            seed_text_run_keys,
            cbor_bytes,
        }
    }
}

#[wasm_bindgen(js_class = SuccessorIdMap)]
impl WasmSuccessorIdMap {
    #[wasm_bindgen(js_name = cborBytes)]
    pub fn cbor_bytes(&self) -> Vec<u8> {
        self.cbor_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = componentCount)]
    pub fn component_count(&self) -> usize {
        self.components.len()
    }

    #[wasm_bindgen(js_name = componentOldIdHexAt)]
    pub fn component_old_id_hex_at(&self, index: usize) -> Option<String> {
        self.components.get(index).map(|(old, _)| old.clone())
    }

    #[wasm_bindgen(js_name = componentNewIdHexAt)]
    pub fn component_new_id_hex_at(&self, index: usize) -> Option<String> {
        self.components.get(index).map(|(_, new)| new.clone())
    }

    #[wasm_bindgen(js_name = mapComponentId)]
    pub fn map_component_id(&self, old_id_hex: &str) -> Result<Option<String>, JsValue> {
        let old_id = parse_component_id(old_id_hex).map_err(js_error)?;
        Ok(self.map.components.get(&old_id).map(|id| id.to_hex()))
    }

    #[wasm_bindgen(getter, js_name = textCount)]
    pub fn text_count(&self) -> usize {
        self.texts.len()
    }

    #[wasm_bindgen(js_name = textOldIdHexAt)]
    pub fn text_old_id_hex_at(&self, index: usize) -> Option<String> {
        self.texts.get(index).map(|(old, _)| old.clone())
    }

    #[wasm_bindgen(js_name = textNewIdHexAt)]
    pub fn text_new_id_hex_at(&self, index: usize) -> Option<String> {
        self.texts.get(index).map(|(_, new)| new.clone())
    }

    #[wasm_bindgen(js_name = mapTextId)]
    pub fn map_text_id(&self, old_id_hex: &str) -> Result<Option<String>, JsValue> {
        let old_id = parse_text_id(old_id_hex).map_err(js_error)?;
        Ok(self.map.texts.get(&old_id).map(|id| id.to_hex()))
    }

    #[wasm_bindgen(getter, js_name = commentCount)]
    pub fn comment_count(&self) -> usize {
        self.comments.len()
    }

    #[wasm_bindgen(js_name = commentOldIdHexAt)]
    pub fn comment_old_id_hex_at(&self, index: usize) -> Option<String> {
        self.comments.get(index).map(|(old, _)| old.clone())
    }

    #[wasm_bindgen(js_name = commentNewIdHexAt)]
    pub fn comment_new_id_hex_at(&self, index: usize) -> Option<String> {
        self.comments.get(index).map(|(_, new)| new.clone())
    }

    #[wasm_bindgen(js_name = mapCommentId)]
    pub fn map_comment_id(&self, old_id_hex: &str) -> Result<Option<String>, JsValue> {
        let old_id = parse_comment_id(old_id_hex).map_err(js_error)?;
        Ok(self.map.comments.get(&old_id).map(|id| id.to_hex()))
    }

    #[wasm_bindgen(getter, js_name = seedTextRunTextCount)]
    pub fn seed_text_run_text_count(&self) -> usize {
        self.seed_text_run_keys.len()
    }

    #[wasm_bindgen(js_name = seedTextRunTextIdHexAt)]
    pub fn seed_text_run_text_id_hex_at(&self, index: usize) -> Option<String> {
        self.seed_text_run_keys.get(index).cloned()
    }

    #[wasm_bindgen(js_name = seedTextRunSpanCountForText)]
    pub fn seed_text_run_span_count_for_text(
        &self,
        old_text_id_hex: &str,
    ) -> Result<usize, JsValue> {
        let old_id = parse_text_id(old_text_id_hex).map_err(js_error)?;
        Ok(self.map.seed_text_runs.get(&old_id).map_or(0, Vec::len))
    }
}

pub fn try_decode_successor_id_map(cbor_bytes: &[u8]) -> Result<WasmSuccessorIdMap, CollabError> {
    let decoded = decode_successor_id_map_core(cbor_bytes)?;
    let canonical = encode_successor_id_map(&decoded)?;
    Ok(WasmSuccessorIdMap::from_core(decoded, canonical))
}

#[wasm_bindgen(js_name = decodeSuccessorIdMap)]
pub fn decode_successor_id_map(cbor_bytes: &[u8]) -> Result<WasmSuccessorIdMap, JsValue> {
    try_decode_successor_id_map(cbor_bytes).map_err(js_error)
}

impl WasmSeededSuccessor {
    pub fn try_take_runtime(&mut self) -> Result<WasmRuntime, CollabError> {
        self.runtime
            .take()
            .ok_or_else(|| CollabError::Structural("seeded successor runtime already taken".into()))
    }
}

#[wasm_bindgen(js_name = ReapplyPlanResult)]
pub struct WasmReapplyPlanResult {
    commits: Vec<WasmCommitResult>,
    state_hash_hex: String,
}

#[wasm_bindgen(js_class = ReapplyPlanResult)]
impl WasmReapplyPlanResult {
    #[wasm_bindgen(getter, js_name = commitCount)]
    pub fn commit_count(&self) -> usize {
        self.commits.len()
    }

    #[wasm_bindgen(js_name = commitAt)]
    pub fn commit_at(&self, index: usize) -> Option<WasmCommitResult> {
        self.commits.get(index).cloned()
    }

    #[wasm_bindgen(getter, js_name = stateHashHex)]
    pub fn state_hash_hex(&self) -> String {
        self.state_hash_hex.clone()
    }
}

fn read_canonical_cbor_len(
    bytes: &[u8],
    offset: &mut usize,
    expected_major: u8,
) -> Result<usize, CollabError> {
    let initial = *bytes
        .get(*offset)
        .ok_or_else(|| CollabError::Codec("unexpected EOF in CBOR list".into()))?;
    *offset += 1;
    let major = initial >> 5;
    let ai = initial & 0x1f;
    if major != expected_major {
        return Err(CollabError::Structural(
            "expected canonical CBOR array of byte strings".into(),
        ));
    }
    let raw: u64 = match ai {
        0..=23 => u64::from(ai),
        24 => {
            let b = *bytes
                .get(*offset)
                .ok_or_else(|| CollabError::Codec("truncated 1-byte CBOR length".into()))?;
            *offset += 1;
            if b < 24 {
                return Err(CollabError::Codec("non-canonical CBOR integer".into()));
            }
            u64::from(b)
        }
        25 => {
            let s = bytes
                .get(*offset..*offset + 2)
                .ok_or_else(|| CollabError::Codec("truncated 2-byte CBOR length".into()))?;
            *offset += 2;
            let v = u16::from_be_bytes([s[0], s[1]]);
            if v <= 0xff {
                return Err(CollabError::Codec("non-canonical CBOR integer".into()));
            }
            u64::from(v)
        }
        26 => {
            let s = bytes
                .get(*offset..*offset + 4)
                .ok_or_else(|| CollabError::Codec("truncated 4-byte CBOR length".into()))?;
            *offset += 4;
            let v = u32::from_be_bytes([s[0], s[1], s[2], s[3]]);
            if v <= 0xffff {
                return Err(CollabError::Codec("non-canonical CBOR integer".into()));
            }
            u64::from(v)
        }
        27 => {
            let s = bytes
                .get(*offset..*offset + 8)
                .ok_or_else(|| CollabError::Codec("truncated 8-byte CBOR length".into()))?;
            *offset += 8;
            let v = u64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]);
            if v <= 0xffff_ffff {
                return Err(CollabError::Codec("non-canonical CBOR integer".into()));
            }
            v
        }
        _ => {
            return Err(CollabError::Codec(
                "unsupported or indefinite CBOR length".into(),
            ));
        }
    };
    usize::try_from(raw).map_err(|_| CollabError::InvalidRange)
}

fn decode_canonical_bstr_slices(bytes: &[u8]) -> Result<Vec<&[u8]>, CollabError> {
    if bytes.len() > MAX_SNAPSHOT_BYTES_V1 {
        return Err(CollabError::limit_exceeded(
            LimitKind::CborInputBytes,
            bytes.len(),
            MAX_SNAPSHOT_BYTES_V1,
        ));
    }
    let mut offset = 0usize;
    let count = read_canonical_cbor_len(bytes, &mut offset, 4)?;
    if count > bytes.len().saturating_sub(offset) {
        return Err(CollabError::Codec("truncated CBOR array".into()));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let len = read_canonical_cbor_len(bytes, &mut offset, 2)?;
        let slice = bytes
            .get(offset..offset.saturating_add(len))
            .ok_or_else(|| CollabError::Codec("truncated CBOR byte string".into()))?;
        offset += len;
        out.push(slice);
    }
    if offset != bytes.len() {
        return Err(CollabError::Codec(
            "trailing bytes after CBOR byte-string list".into(),
        ));
    }
    Ok(out)
}

fn decode_canonical_bstr_list(bytes: &[u8]) -> Result<Vec<Vec<u8>>, CollabError> {
    Ok(decode_canonical_bstr_slices(bytes)?
        .into_iter()
        .map(<[u8]>::to_vec)
        .collect())
}

const WASM_MARK_MAX_INPUT_BYTES: usize = 1024 * 1024;
const WASM_MARK_MAX_DEPTH: usize = 64;
const WASM_MARK_MAX_TOTAL_VALUES: usize = 131_072;
const WASM_MARK_MAX_CONTAINER_ENTRIES: usize = 16_384;

struct CanonicalValueDecoder<'a> {
    bytes: &'a [u8],
    offset: usize,
    values: usize,
    payload_bytes: usize,
}

impl<'a> CanonicalValueDecoder<'a> {
    fn take_u8(&mut self) -> Result<u8, CollabError> {
        let byte = *self
            .bytes
            .get(self.offset)
            .ok_or_else(|| CollabError::Codec("unexpected end of CBOR input".into()))?;
        self.offset += 1;
        Ok(byte)
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], CollabError> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| CollabError::Codec("unexpected end of CBOR input".into()))?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| CollabError::Codec("unexpected end of CBOR input".into()))?;
        self.offset = end;
        Ok(slice)
    }

    fn read_argument(&mut self, ai: u8) -> Result<u64, CollabError> {
        match ai {
            0..=23 => Ok(u64::from(ai)),
            24 => {
                let v = u64::from(self.take_u8()?);
                if v < 24 {
                    return Err(CollabError::Codec("non-shortest CBOR integer".into()));
                }
                Ok(v)
            }
            25 => {
                let s = self.take(2)?;
                let v = u16::from_be_bytes([s[0], s[1]]);
                if v <= 0xff {
                    return Err(CollabError::Codec("non-shortest CBOR integer".into()));
                }
                Ok(u64::from(v))
            }
            26 => {
                let s = self.take(4)?;
                let v = u32::from_be_bytes([s[0], s[1], s[2], s[3]]);
                if v <= 0xffff {
                    return Err(CollabError::Codec("non-shortest CBOR integer".into()));
                }
                Ok(u64::from(v))
            }
            27 => {
                let s = self.take(8)?;
                let v = u64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]);
                if v <= 0xffff_ffff {
                    return Err(CollabError::Codec("non-shortest CBOR integer".into()));
                }
                Ok(v)
            }
            31 => Err(CollabError::Codec(
                "indefinite lengths are not canonical".into(),
            )),
            other => Err(CollabError::Codec(format!(
                "unsupported CBOR simple value {other}"
            ))),
        }
    }

    fn read_limited_len(
        &mut self,
        ai: u8,
        kind: LimitKind,
        maximum: usize,
    ) -> Result<usize, CollabError> {
        let raw = self.read_argument(ai)?;
        if raw > maximum as u64 {
            return Err(CollabError::limit_exceeded(
                kind,
                usize::try_from(raw).unwrap_or(usize::MAX),
                maximum,
            ));
        }
        usize::try_from(raw).map_err(|_| CollabError::Codec("integer out of range".into()))
    }

    fn reserve_values(&mut self, additional: usize) -> Result<(), CollabError> {
        let next = self.values.saturating_add(additional);
        if next > WASM_MARK_MAX_TOTAL_VALUES {
            return Err(CollabError::limit_exceeded(
                LimitKind::CborTotalValues,
                next,
                WASM_MARK_MAX_TOTAL_VALUES,
            ));
        }
        self.values = next;
        Ok(())
    }

    fn account_payload(&mut self, len: usize) -> Result<(), CollabError> {
        let next = self.payload_bytes.saturating_add(len);
        if next > WASM_MARK_MAX_INPUT_BYTES {
            return Err(CollabError::limit_exceeded(
                LimitKind::CborTotalPayloadBytes,
                next,
                WASM_MARK_MAX_INPUT_BYTES,
            ));
        }
        self.payload_bytes = next;
        Ok(())
    }

    fn decode_value(&mut self, depth: usize) -> Result<CanonicalValue, CollabError> {
        let initial = self.take_u8()?;
        let major = initial >> 5;
        let ai = initial & 0x1f;
        match major {
            0 => Ok(CanonicalValue::Int(i128::from(self.read_argument(ai)?))),
            1 => Ok(CanonicalValue::Int(
                -1 - i128::from(self.read_argument(ai)?),
            )),
            2 => {
                let len = self.read_limited_len(
                    ai,
                    LimitKind::CborByteStringBytes,
                    WASM_MARK_MAX_INPUT_BYTES,
                )?;
                self.account_payload(len)?;
                Ok(CanonicalValue::Bytes(self.take(len)?.to_vec()))
            }
            3 => {
                let len = self.read_limited_len(
                    ai,
                    LimitKind::CborTextStringBytes,
                    WASM_MARK_MAX_INPUT_BYTES,
                )?;
                self.account_payload(len)?;
                let raw = self.take(len)?;
                let text = std::str::from_utf8(raw)
                    .map_err(|_| CollabError::Codec("text string is not valid UTF-8".into()))?;
                Ok(CanonicalValue::Text(text.to_owned()))
            }
            4 => {
                let count = self.read_limited_len(
                    ai,
                    LimitKind::CborArrayEntries,
                    WASM_MARK_MAX_CONTAINER_ENTRIES,
                )?;
                self.reserve_values(count)?;
                if count > self.bytes.len().saturating_sub(self.offset) {
                    return Err(CollabError::Codec("unexpected end of CBOR input".into()));
                }
                if count != 0 && depth.saturating_add(1) > WASM_MARK_MAX_DEPTH {
                    return Err(CollabError::limit_exceeded(
                        LimitKind::CborNestingDepth,
                        depth.saturating_add(1),
                        WASM_MARK_MAX_DEPTH,
                    ));
                }
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(self.decode_value(depth.saturating_add(1))?);
                }
                Ok(CanonicalValue::Array(items))
            }
            5 => {
                let count = self.read_limited_len(
                    ai,
                    LimitKind::CborMapEntries,
                    WASM_MARK_MAX_CONTAINER_ENTRIES,
                )?;
                let min_values = count.saturating_mul(2);
                self.reserve_values(min_values)?;
                if min_values > self.bytes.len().saturating_sub(self.offset) {
                    return Err(CollabError::Codec("unexpected end of CBOR input".into()));
                }
                if count != 0 && depth.saturating_add(1) > WASM_MARK_MAX_DEPTH {
                    return Err(CollabError::limit_exceeded(
                        LimitKind::CborNestingDepth,
                        depth.saturating_add(1),
                        WASM_MARK_MAX_DEPTH,
                    ));
                }
                let mut entries = Vec::with_capacity(count);
                let mut prev_key_range: Option<(usize, usize)> = None;
                for _ in 0..count {
                    let key_start = self.offset;
                    let key = self.decode_value(depth.saturating_add(1))?;
                    let key_end = self.offset;
                    if let Some((ps, pe)) = prev_key_range {
                        if self.bytes[ps..pe] >= self.bytes[key_start..key_end] {
                            return Err(CollabError::Codec(
                                "map keys are duplicated or not canonically ordered".into(),
                            ));
                        }
                    }
                    prev_key_range = Some((key_start, key_end));
                    let val = self.decode_value(depth.saturating_add(1))?;
                    entries.push((key, val));
                }
                Ok(CanonicalValue::Map(entries))
            }
            6 => Err(CollabError::Codec("unsupported CBOR major type 6".into())),
            7 => match ai {
                20 => Ok(CanonicalValue::Bool(false)),
                21 => Ok(CanonicalValue::Bool(true)),
                22 => Ok(CanonicalValue::Null),
                other => Err(CollabError::Codec(format!(
                    "unsupported CBOR simple value {other}"
                ))),
            },
            other => Err(CollabError::Codec(format!(
                "unsupported CBOR major type {other}"
            ))),
        }
    }
}

fn decode_canonical_value_cbor(bytes: &[u8]) -> Result<CanonicalValue, CollabError> {
    if bytes.len() > WASM_MARK_MAX_INPUT_BYTES {
        return Err(CollabError::limit_exceeded(
            LimitKind::CborInputBytes,
            bytes.len(),
            WASM_MARK_MAX_INPUT_BYTES,
        ));
    }
    let mut decoder = CanonicalValueDecoder {
        bytes,
        offset: 0,
        values: 1,
        payload_bytes: 0,
    };
    let value = decoder.decode_value(1)?;
    if decoder.offset != bytes.len() {
        return Err(CollabError::Codec("trailing bytes after CBOR value".into()));
    }
    Ok(value)
}

#[wasm_bindgen(js_name = ProjectionCursor)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmProjectionCursor {
    instance_id_hex: String,
    revision: u64,
}

impl WasmProjectionCursor {
    fn from_core(cursor: &ProjectionCursor) -> Self {
        Self {
            instance_id_hex: collab_types::encode_hex(cursor.instance().as_bytes()),
            revision: cursor.revision().0,
        }
    }
}

#[wasm_bindgen(js_class = ProjectionCursor)]
impl WasmProjectionCursor {
    #[wasm_bindgen(getter, js_name = instanceIdHex)]
    pub fn instance_id_hex(&self) -> String {
        self.instance_id_hex.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[wasm_bindgen(js_name = ProjectionSnapshot)]
#[derive(Debug, Clone)]
pub struct WasmProjectionSnapshot {
    cursor: WasmProjectionCursor,
    artifact: WasmSnapshotArtifact,
}

#[wasm_bindgen(js_class = ProjectionSnapshot)]
impl WasmProjectionSnapshot {
    pub fn cursor(&self) -> WasmProjectionCursor {
        self.cursor.clone()
    }

    pub fn artifact(&self) -> WasmSnapshotArtifact {
        self.artifact.clone()
    }
}

#[wasm_bindgen(js_name = ProjectedCommitResult)]
#[derive(Debug, Clone)]
pub struct WasmProjectedCommitResult {
    commit: WasmCommitResult,
    patch_batch_bytes: Vec<u8>,
}

#[wasm_bindgen(js_class = ProjectedCommitResult)]
impl WasmProjectedCommitResult {
    pub fn commit(&self) -> WasmCommitResult {
        self.commit.clone()
    }

    #[wasm_bindgen(js_name = patchBatchBytes)]
    pub fn patch_batch_bytes(&self) -> Vec<u8> {
        self.patch_batch_bytes.clone()
    }
}

#[wasm_bindgen(js_name = ProjectedApplyResult)]
#[derive(Debug, Clone)]
pub struct WasmProjectedApplyResult {
    apply: WasmApplyResult,
    patch_batch_bytes: Vec<u8>,
}

#[wasm_bindgen(js_class = ProjectedApplyResult)]
impl WasmProjectedApplyResult {
    pub fn apply(&self) -> WasmApplyResult {
        self.apply.clone()
    }

    #[wasm_bindgen(js_name = patchBatchBytes)]
    pub fn patch_batch_bytes(&self) -> Vec<u8> {
        self.patch_batch_bytes.clone()
    }
}

#[wasm_bindgen(js_name = ProjectedDeferredCommitResult)]
#[derive(Debug, Clone)]
pub struct WasmProjectedDeferredCommitResult {
    commit: WasmDeferredCommitResult,
    patch_batch_bytes: Vec<u8>,
}

#[wasm_bindgen(js_class = ProjectedDeferredCommitResult)]
impl WasmProjectedDeferredCommitResult {
    pub fn commit(&self) -> WasmDeferredCommitResult {
        self.commit.clone()
    }

    #[wasm_bindgen(js_name = patchBatchBytes)]
    pub fn patch_batch_bytes(&self) -> Vec<u8> {
        self.patch_batch_bytes.clone()
    }
}

#[wasm_bindgen(js_name = ProjectedDeferredApplyResult)]
#[derive(Debug, Clone)]
pub struct WasmProjectedDeferredApplyResult {
    apply: WasmDeferredApplyResult,
    patch_batch_bytes: Vec<u8>,
}

#[wasm_bindgen(js_class = ProjectedDeferredApplyResult)]
impl WasmProjectedDeferredApplyResult {
    pub fn apply(&self) -> WasmDeferredApplyResult {
        self.apply.clone()
    }

    #[wasm_bindgen(js_name = patchBatchBytes)]
    pub fn patch_batch_bytes(&self) -> Vec<u8> {
        self.patch_batch_bytes.clone()
    }
}

#[wasm_bindgen(js_name = PatchBatchValidation)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmPatchBatchValidation {
    next_cursor: WasmProjectionCursor,
    disposition: String,
}

#[wasm_bindgen(js_class = PatchBatchValidation)]
impl WasmPatchBatchValidation {
    #[wasm_bindgen(getter)]
    pub fn disposition(&self) -> String {
        self.disposition.clone()
    }

    #[wasm_bindgen(js_name = nextCursor)]
    pub fn next_cursor(&self) -> WasmProjectionCursor {
        self.next_cursor.clone()
    }

    #[wasm_bindgen(getter, js_name = nextInstanceIdHex)]
    pub fn next_instance_id_hex(&self) -> String {
        self.next_cursor.instance_id_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = nextRevision)]
    pub fn next_revision(&self) -> u64 {
        self.next_cursor.revision
    }
}

pub fn try_validate_patch_batch(
    current_instance_id_hex: &str,
    current_revision: u64,
    patch_batch_cbor: &[u8],
) -> Result<WasmPatchBatchValidation, CollabError> {
    let raw_id = parse_component_id(current_instance_id_hex)?;
    let instance = ProjectionInstance::from_bytes(*raw_id.as_bytes())?;
    let cursor = ProjectionCursor::new(instance, ProjectionRevision(current_revision));
    let (next_cursor, disposition) = cursor.classify_cbor(patch_batch_cbor)?;
    let disposition_str = match disposition {
        BatchDisposition::IgnoredOld => "ignored_old",
        BatchDisposition::Apply => "apply",
    };
    Ok(WasmPatchBatchValidation {
        next_cursor: WasmProjectionCursor::from_core(&next_cursor),
        disposition: disposition_str.into(),
    })
}

#[wasm_bindgen(js_name = validatePatchBatch)]
pub fn validate_patch_batch(
    current_instance_id_hex: &str,
    current_revision: u64,
    patch_batch_cbor: &[u8],
) -> Result<WasmPatchBatchValidation, JsValue> {
    try_validate_patch_batch(current_instance_id_hex, current_revision, patch_batch_cbor)
        .map_err(js_error)
}

#[wasm_bindgen(js_name = SnapshotArtifact)]
#[derive(Debug, Clone)]
pub struct WasmSnapshotArtifact {
    snapshot_format_version: u16,
    canonical_state_epoch: u16,
    snapshot_blob_bytes: Vec<u8>,
    snapshot_blob_hash_hex: String,
    canonical_state_bytes: Vec<u8>,
    kernel_state_hash_hex: String,
}

impl WasmSnapshotArtifact {
    fn from_snapshot(snapshot: &Snapshot) -> Result<Self, CollabError> {
        Ok(Self {
            snapshot_format_version: snapshot.format_version(),
            canonical_state_epoch: snapshot.canonical_state_epoch(),
            snapshot_blob_bytes: snapshot.snapshot_blob_bytes()?,
            snapshot_blob_hash_hex: snapshot.snapshot_blob_hash()?.to_hex(),
            canonical_state_bytes: snapshot.canonical_state_bytes()?,
            kernel_state_hash_hex: snapshot.state_hash()?.to_hex(),
        })
    }
}

#[wasm_bindgen(js_class = SnapshotArtifact)]
impl WasmSnapshotArtifact {
    #[wasm_bindgen(getter, js_name = snapshotFormatVersion)]
    pub fn snapshot_format_version(&self) -> u16 {
        self.snapshot_format_version
    }

    #[wasm_bindgen(getter, js_name = canonicalStateEpoch)]
    pub fn canonical_state_epoch(&self) -> u16 {
        self.canonical_state_epoch
    }

    #[wasm_bindgen(js_name = snapshotBlobBytes)]
    pub fn snapshot_blob_bytes(&self) -> Vec<u8> {
        self.snapshot_blob_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = snapshotBlobHashHex)]
    pub fn snapshot_blob_hash_hex(&self) -> String {
        self.snapshot_blob_hash_hex.clone()
    }

    #[wasm_bindgen(js_name = canonicalStateBytes)]
    pub fn canonical_state_bytes(&self) -> Vec<u8> {
        self.canonical_state_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = kernelStateHashHex)]
    pub fn kernel_state_hash_hex(&self) -> String {
        self.kernel_state_hash_hex.clone()
    }
}

#[wasm_bindgen(js_name = CommitResult)]
#[derive(Debug, Clone)]
pub struct WasmCommitResult {
    change_id_hex: String,
    state_hash_hex: String,
    outbound_change: Vec<u8>,
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
    created_bytes: Vec<u8>,
    created: Vec<(u8, String)>,
}

#[wasm_bindgen(js_class = CommitResult)]
impl WasmCommitResult {
    #[wasm_bindgen(getter, js_name = changeIdHex)]
    pub fn change_id_hex(&self) -> String {
        self.change_id_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = stateHashHex)]
    pub fn state_hash_hex(&self) -> String {
        self.state_hash_hex.clone()
    }

    #[wasm_bindgen(js_name = outboundChange)]
    pub fn outbound_change(&self) -> Vec<u8> {
        self.outbound_change.clone()
    }

    #[wasm_bindgen(getter, js_name = patchFormatVersion)]
    pub fn patch_format_version(&self) -> u16 {
        PATCH_FORMAT_VERSION_V1
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }

    /// The canonical `created-identities` list of the change, in creation order (wire-protocol.cddl):
    /// `[* [kind, id16]]` with kind 0 for a component, 1 for an owned text, 2 for a comment.
    #[wasm_bindgen(js_name = createdBytes)]
    pub fn created_bytes(&self) -> Vec<u8> {
        self.created_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = createdCount)]
    pub fn created_count(&self) -> usize {
        self.created.len()
    }

    /// Kind of the created identity at `index`: 0 component, 1 owned text, 2 comment, 3 root text.
    #[wasm_bindgen(js_name = createdKindAt)]
    pub fn created_kind_at(&self, index: usize) -> Option<u8> {
        self.created.get(index).map(|(kind, _)| *kind)
    }

    #[wasm_bindgen(js_name = createdIdHexAt)]
    pub fn created_id_hex_at(&self, index: usize) -> Option<String> {
        self.created.get(index).map(|(_, id)| id.clone())
    }
}

impl WasmCommitResult {
    fn from_runtime(result: collab_runtime::CommitResult) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        let (created_bytes, created) = encode_and_decode_created(&result.created)?;
        Ok(Self {
            change_id_hex: result.change_id.to_hex(),
            state_hash_hex: result.state_hash.to_hex(),
            outbound_change: result.outbound_change,
            patches_bytes,
            patches,
            created_bytes,
            created,
        })
    }
}

#[wasm_bindgen(js_name = ApplyResult)]
#[derive(Debug, Clone)]
pub struct WasmApplyResult {
    accepted_changes: usize,
    pending_changes: usize,
    state_hash_hex: String,
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
}

#[wasm_bindgen(js_class = ApplyResult)]
impl WasmApplyResult {
    #[wasm_bindgen(getter, js_name = acceptedChanges)]
    pub fn accepted_changes(&self) -> usize {
        self.accepted_changes
    }

    #[wasm_bindgen(getter, js_name = pendingChanges)]
    pub fn pending_changes(&self) -> usize {
        self.pending_changes
    }

    #[wasm_bindgen(getter, js_name = stateHashHex)]
    pub fn state_hash_hex(&self) -> String {
        self.state_hash_hex.clone()
    }

    #[wasm_bindgen(getter, js_name = patchFormatVersion)]
    pub fn patch_format_version(&self) -> u16 {
        PATCH_FORMAT_VERSION_V1
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }
}

impl WasmApplyResult {
    fn from_runtime(result: collab_runtime::ApplyResult) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        Ok(Self {
            accepted_changes: result.accepted_changes,
            pending_changes: result.pending_changes,
            state_hash_hex: result.state_hash.to_hex(),
            patches_bytes,
            patches,
        })
    }
}

#[wasm_bindgen(js_name = DeferredCommitResult)]
#[derive(Debug, Clone)]
pub struct WasmDeferredCommitResult {
    change_id_hex: String,
    outbound_change: Vec<u8>,
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
    created_bytes: Vec<u8>,
    created: Vec<(u8, String)>,
}

#[wasm_bindgen(js_class = DeferredCommitResult)]
impl WasmDeferredCommitResult {
    #[wasm_bindgen(getter, js_name = changeIdHex)]
    pub fn change_id_hex(&self) -> String {
        self.change_id_hex.clone()
    }

    #[wasm_bindgen(js_name = outboundChange)]
    pub fn outbound_change(&self) -> Vec<u8> {
        self.outbound_change.clone()
    }

    #[wasm_bindgen(getter, js_name = patchFormatVersion)]
    pub fn patch_format_version(&self) -> u16 {
        PATCH_FORMAT_VERSION_V1
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }

    #[wasm_bindgen(js_name = createdBytes)]
    pub fn created_bytes(&self) -> Vec<u8> {
        self.created_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = createdCount)]
    pub fn created_count(&self) -> usize {
        self.created.len()
    }

    #[wasm_bindgen(js_name = createdKindAt)]
    pub fn created_kind_at(&self, index: usize) -> Option<u8> {
        self.created.get(index).map(|(kind, _)| *kind)
    }

    #[wasm_bindgen(js_name = createdIdHexAt)]
    pub fn created_id_hex_at(&self, index: usize) -> Option<String> {
        self.created.get(index).map(|(_, id)| id.clone())
    }
}

impl WasmDeferredCommitResult {
    fn from_runtime(result: collab_runtime::DeferredCommitResult) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        let (created_bytes, created) = encode_and_decode_created(&result.created)?;
        Ok(Self {
            change_id_hex: result.change_id.to_hex(),
            outbound_change: result.outbound_change,
            patches_bytes,
            patches,
            created_bytes,
            created,
        })
    }
}

#[wasm_bindgen(js_name = DeferredApplyResult)]
#[derive(Debug, Clone)]
pub struct WasmDeferredApplyResult {
    accepted_changes: usize,
    pending_changes: usize,
    patches_bytes: Vec<u8>,
    patches: Vec<WasmPatch>,
}

#[wasm_bindgen(js_class = DeferredApplyResult)]
impl WasmDeferredApplyResult {
    #[wasm_bindgen(getter, js_name = acceptedChanges)]
    pub fn accepted_changes(&self) -> usize {
        self.accepted_changes
    }

    #[wasm_bindgen(getter, js_name = pendingChanges)]
    pub fn pending_changes(&self) -> usize {
        self.pending_changes
    }

    #[wasm_bindgen(getter, js_name = patchFormatVersion)]
    pub fn patch_format_version(&self) -> u16 {
        PATCH_FORMAT_VERSION_V1
    }

    #[wasm_bindgen(js_name = patchesBytes)]
    pub fn patches_bytes(&self) -> Vec<u8> {
        self.patches_bytes.clone()
    }

    #[wasm_bindgen(getter, js_name = patchCount)]
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    #[wasm_bindgen(js_name = patchAt)]
    pub fn patch_at(&self, index: usize) -> Option<WasmPatch> {
        self.patches.get(index).cloned()
    }
}

impl WasmDeferredApplyResult {
    fn from_runtime(result: collab_runtime::DeferredApplyResult) -> Result<Self, CollabError> {
        let (patches_bytes, patches) = encode_and_decode_patches(&result.patches)?;
        Ok(Self {
            accepted_changes: result.accepted_changes,
            pending_changes: result.pending_changes,
            patches_bytes,
            patches,
        })
    }
}

fn created_identities_from_outbound(
    runtime: &DocumentRuntime,
    outbound_change: &[u8],
) -> Result<Vec<CreatedIdentity>, CollabError> {
    let body = collab_history::ChangeBody::decode_canonical(outbound_change)?;
    let mut created = Vec::new();
    for (index, operation) in body.operations().iter().enumerate() {
        let op_id = body.operation_id(index)?;
        match operation {
            collab_types::Operation::ComponentCreate(_) => {
                let component_id = collab_history::component_id_for_create(op_id)?;
                created.push(CreatedIdentity::Component(component_id));
                if let Some(component) = runtime.generic_component(component_id) {
                    created.extend(
                        component
                            .owned_resources()
                            .values()
                            .map(|text_id| CreatedIdentity::Text(*text_id)),
                    );
                }
            }
            collab_types::Operation::CommentCreate(_) => {
                let comment_id = collab_history::comment_id_for_create(op_id)?;
                created.push(CreatedIdentity::Comment(comment_id));
            }
            collab_types::Operation::RootTextCreate => {
                let text_id = collab_history::root_text_id_for_create(op_id)?;
                created.push(CreatedIdentity::RootText(text_id));
            }
            _ => {}
        }
    }
    Ok(created)
}

fn parse_document_id(hex: &str) -> Result<DocumentId, CollabError> {
    DocumentId::from_hex(hex)
}

fn parse_scope_id(hex: &str) -> Result<ScopeId, CollabError> {
    ScopeId::from_hex(hex)
}

fn parse_actor_id(hex: &str) -> Result<ActorId, CollabError> {
    ActorId::from_hex(hex)
}

fn parse_text_id(hex: &str) -> Result<TextId, CollabError> {
    TextId::from_hex(hex)
}

fn parse_comment_id(hex: &str) -> Result<CommentId, CollabError> {
    CommentId::from_hex(hex)
}

fn parse_component_id(hex: &str) -> Result<ComponentId, CollabError> {
    ComponentId::from_hex(hex)
}

fn parse_change_id(hex: &str) -> Result<collab_types::ChangeId, CollabError> {
    collab_types::ChangeId::from_hex(hex)
}

fn parse_boundary_mode(mode: &str) -> Result<MarkBoundaryMode, CollabError> {
    match mode {
        "Fixed" | "fixed" => Ok(MarkBoundaryMode::Fixed),
        "Expanding" | "expanding" | "ExpandBoth" | "expand_both" | "expandBoth" => {
            Ok(MarkBoundaryMode::Expanding)
        }
        "Explicit" | "explicit" => Ok(MarkBoundaryMode::Explicit),
        _ => Err(CollabError::Structural(format!(
            "invalid mark boundary mode: {mode}"
        ))),
    }
}

fn parse_anchor_association(association: &str) -> Result<AnchorAssociation, CollabError> {
    match association {
        "BeforeConcurrent" | "before_concurrent" | "beforeConcurrent" => {
            Ok(AnchorAssociation::BeforeConcurrent)
        }
        "AfterConcurrent" | "after_concurrent" | "afterConcurrent" => {
            Ok(AnchorAssociation::AfterConcurrent)
        }
        _ => Err(CollabError::Structural(format!(
            "invalid anchor association: {association}"
        ))),
    }
}

fn mix_id_entropy(bytes: &[u8; 16]) {
    let mut hi = [0_u8; 8];
    let mut lo = [0_u8; 8];
    hi.copy_from_slice(&bytes[..8]);
    lo.copy_from_slice(&bytes[8..]);
    ProjectionInstance::mix_agent_entropy(
        u64::from_be_bytes(hi) ^ u64::from_be_bytes(lo).rotate_left(17),
    );
}

fn runtime_from_snapshot(
    snapshot_bytes: &[u8],
    actor_id_hex: &str,
) -> Result<DocumentRuntime, CollabError> {
    let actor_id = parse_actor_id(actor_id_hex)?;
    let snapshot = Snapshot::decode_canonical(snapshot_bytes)?;
    let blob_hash = snapshot.snapshot_blob_hash()?;
    mix_id_entropy(actor_id.as_bytes());
    ProjectionInstance::mix_agent_entropy(snapshot_bytes.len() as u64);
    for &word in blob_hash.as_bytes().as_chunks::<8>().0 {
        ProjectionInstance::mix_agent_entropy(u64::from_be_bytes(word));
    }
    DocumentRuntime::from_snapshot(snapshot, actor_id)
}

fn limit_kind_subcode(kind: LimitKind) -> u32 {
    match kind {
        LimitKind::CborInputBytes => 1,
        LimitKind::CborNestingDepth => 2,
        LimitKind::CborTotalValues => 3,
        LimitKind::CborArrayEntries => 4,
        LimitKind::CborMapEntries => 5,
        LimitKind::CborByteStringBytes => 6,
        LimitKind::CborTextStringBytes => 7,
        LimitKind::CborTotalPayloadBytes => 8,
        LimitKind::ChangeBytes => 9,
        LimitKind::OperationsPerChange => 10,
        LimitKind::DirectDependencies => 11,
        LimitKind::MetadataBytes => 12,
        LimitKind::InsertRunBytes => 13,
        LimitKind::DeleteIntervals => 14,
        LimitKind::PendingChanges => 15,
        LimitKind::PendingBytes => 16,
        LimitKind::DependencyFanout => 17,
        LimitKind::FrontierHeads => 18,
        LimitKind::SnapshotBytes => 19,
        LimitKind::LiveComponents => 20,
        LimitKind::TombstonedComponents => 21,
        LimitKind::ComponentDefinitions => 22,
        LimitKind::SnapshotValues => 23,
    }
}

fn artifact_kind_subcode(kind: ArtifactKind) -> u32 {
    match kind {
        ArtifactKind::ChangeBody => 1,
        ArtifactKind::CanonicalState => 2,
        ArtifactKind::SnapshotBlob => 3,
        ArtifactKind::SyncProtocolFrame => 4,
        ArtifactKind::PatchList => 5,
        ArtifactKind::TextAnchor => 6,
        ArtifactKind::NativeAbi => 7,
    }
}

fn snapshot_invariant_subcode(invariant: SnapshotInvariant) -> u32 {
    match invariant {
        SnapshotInvariant::ActorClock => 1,
        SnapshotInvariant::Frontier => 2,
        SnapshotInvariant::ChangeIdentityReuse => 3,
        SnapshotInvariant::QuarantineOverlap => 4,
        SnapshotInvariant::ComponentIdentity => 5,
        SnapshotInvariant::ComponentKey => 6,
        SnapshotInvariant::TextOwnership => 7,
        SnapshotInvariant::ComponentReference => 8,
        SnapshotInvariant::DatasetReference => 9,
        SnapshotInvariant::ViewField => 10,
        SnapshotInvariant::Anchor => 11,
        SnapshotInvariant::OperationIdentity => 12,
        SnapshotInvariant::CanonicalCache => 13,
    }
}

fn undo_reason_subcode(reason: UndoReason) -> u32 {
    match reason {
        UndoReason::Available => 1,
        UndoReason::Disabled => 2,
        UndoReason::InvalidMetadata => 3,
        UndoReason::UnsupportedOperations => 4,
        UndoReason::HistoryCompacted => 5,
        UndoReason::UnknownChange => 6,
        UndoReason::NoVisibleEffect => 7,
    }
}

fn resync_reason_subcode(reason: ResyncReason) -> u32 {
    match reason {
        ResyncReason::DifferentInstance => 3,
        ResyncReason::UnsupportedVersion => 4,
        ResyncReason::InvalidBatch => 5,
        ResyncReason::SequenceMismatch => 6,
    }
}

fn supported_versions_bitmask(supported: &[u64]) -> u64 {
    let mut mask = 0u64;
    for &version in supported {
        if (1..=64).contains(&version) {
            mask |= 1u64 << (version - 1);
        }
    }
    mask
}

fn component_kernel_error_detail(error: &ComponentKernelError) -> (u32, u32, u64, u64) {
    match error {
        ComponentKernelError::ComponentDefinitionConflict => (23, 1, 0, 0),
        ComponentKernelError::UnsupportedComponentVersion => (23, 2, 0, 0),
        ComponentKernelError::UnsupportedStateProfile => (23, 3, 0, 0),
        ComponentKernelError::InvalidDefinition => (23, 4, 0, 0),
        ComponentKernelError::InvalidEnvelope => (23, 5, 0, 0),
        ComponentKernelError::OwnershipConflict => (23, 6, 0, 0),
        ComponentKernelError::InvalidComponentReference => (23, 7, 0, 0),
        ComponentKernelError::InvalidPlacement => (24, 8, 0, 0),
        ComponentKernelError::ComponentTombstoned => (25, 9, 0, 0),
        ComponentKernelError::MigrationUnavailable => (23, 10, 0, 0),
        ComponentKernelError::RegistryMismatch => (23, 11, 0, 0),
        ComponentKernelError::LimitExceeded {
            actual, maximum, ..
        } => (23, 12, *actual as u64, *maximum as u64),
    }
}

fn error_detail_from_collab(error: &CollabError) -> (u32, u32, u64, u64) {
    match error {
        CollabError::InvalidIdLength {
            expected, actual, ..
        } => (2, 0, *actual as u64, *expected as u64),
        CollabError::InvalidHexLength { expected, actual } => {
            (2, 0, *actual as u64, *expected as u64)
        }
        CollabError::InvalidHexCharacter { index } => (2, 0, *index as u64, 0),
        CollabError::InvalidUtf8 => (3, 0, 0, 0),
        CollabError::InvalidRange => (8, 0, 0, 0),
        CollabError::UnknownChange => (8, 1, 0, 0),
        CollabError::UnknownAtom => (8, 2, 0, 0),
        CollabError::InvalidAnchor => (9, 0, 0, 0),
        CollabError::PendingDependencies => (10, 0, 0, 0),
        CollabError::UnsupportedUndo(_) => (11, 0, 0, 0),
        CollabError::UndoUnavailable { reason } => (11, undo_reason_subcode(*reason), 0, 0),
        CollabError::StaleTransaction => (12, 0, 0, 0),
        CollabError::PreconditionFailed { .. } => (12, 1, 0, 0),
        CollabError::DocumentSealed { .. } => (12, 2, 0, 0),
        CollabError::UndoMarkEvicted => (12, 3, 0, 0),
        CollabError::UndoMarkStale => (12, 4, 0, 0),
        CollabError::UnknownTransaction => (13, 0, 0, 0),
        CollabError::EmptyOperations => (14, 0, 0, 0),
        CollabError::EmptyInsertRun => (14, 1, 0, 0),
        CollabError::LimitExceeded {
            limit,
            actual,
            maximum,
        } => (15, limit_kind_subcode(*limit), *actual, *maximum),
        CollabError::AllocationFailed { requested, .. } => (16, 0, *requested, 0),
        CollabError::UnsupportedArtifactVersion {
            artifact,
            requested,
            supported,
        } => (
            17,
            artifact_kind_subcode(*artifact),
            *requested,
            supported_versions_bitmask(supported),
        ),
        CollabError::InvalidSnapshot { invariant } => {
            (18, snapshot_invariant_subcode(*invariant), 0, 0)
        }
        CollabError::Codec(_) => (19, 0, 0, 0),
        CollabError::Structural(_) => (20, 0, 0, 0),
        CollabError::InvalidActorSequence => (20, 1, 0, 0),
        CollabError::InvalidOperationIndex => (20, 2, 0, 0),
        CollabError::ActorFork { .. } => (20, 3, 0, 0),
        CollabError::StaleProjectionRevision { expected, actual } => (21, 1, *expected, *actual),
        CollabError::ProjectionInstanceMismatch => (21, 2, 0, 0),
        CollabError::ResyncRequired { reason } => (21, resync_reason_subcode(*reason), 0, 0),
        CollabError::ActorSequenceExhausted => (22, 1, 0, 0),
        CollabError::RevisionExhausted => (22, 2, 0, 0),
        CollabError::ComponentKernel(kernel_err) => component_kernel_error_detail(kernel_err),
        // Matches `collab-ffi` (`ARCA_STATUS_RUNTIME_ERROR = 4`, `ARCA_SUBCODE_NONE = 0`)
        // while `WasmError.code` reports `"PermissionDenied"` via `CollabError::code()`.
        CollabError::PermissionDenied { .. } => (4, 0, 0, 0),
    }
}

pub fn wasm_error_from_collab(error: CollabError) -> WasmError {
    let (status, subcode, primary_value, secondary_value) = error_detail_from_collab(&error);
    WasmError {
        code: error.code().into(),
        message: error.to_string(),
        status,
        subcode,
        primary_value,
        secondary_value,
    }
}

fn js_error(error: CollabError) -> JsValue {
    wasm_error_from_collab(error).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_visible_text_and_snapshot_round_trip() {
        let document_id = id_hex(1);
        let scope_id = id_hex(2);
        let actor_id = id_hex(3);
        let mut runtime = WasmRuntime::new(&document_id, &scope_id, &actor_id).unwrap();
        // A text exists only after a host command created it (ADR-0022 decision 2.3).
        let (text_id, _) = create_root_text(&mut runtime);

        let commit = runtime.insert_text(&text_id, 0, "hello wasm").unwrap();

        assert_eq!(commit.change_id_hex().len(), 64);
        assert_eq!(commit.state_hash_hex().len(), 64);
        assert!(!commit.outbound_change().is_empty());
        assert_eq!(commit.patch_format_version(), PATCH_FORMAT_VERSION_V1);
        assert_eq!(commit.patch_count(), 1);
        let patch = commit.patch_at(0).unwrap();
        assert_eq!(patch.kind(), "TextInserted");
        assert_eq!(patch.kind_tag(), 0);
        assert_eq!(patch.text_id_hex().as_deref(), Some(text_id.as_str()));
        assert_eq!(patch.range(), Some(WasmUtf16Range { start: 0, len: 10 }));
        assert_eq!(patch.text().as_deref(), Some("hello wasm"));
        assert_eq!(runtime.visible_text(&text_id).unwrap(), "hello wasm");

        let snapshot = runtime.snapshot().unwrap();
        assert_eq!(
            snapshot.snapshot_format_version(),
            collab_snapshot::SNAPSHOT_FORMAT_VERSION
        );
        assert_eq!(
            snapshot.canonical_state_epoch(),
            collab_snapshot::CANONICAL_STATE_EPOCH
        );
        let restored =
            WasmRuntime::from_snapshot(&snapshot.snapshot_blob_bytes(), &id_hex(5)).unwrap();
        assert_eq!(restored.visible_text(&text_id).unwrap(), "hello wasm");
        assert_eq!(
            restored.state_hash_hex().unwrap(),
            runtime.state_hash_hex().unwrap()
        );
    }

    #[test]
    fn outbound_change_applies_to_second_runtime() {
        let document_id = id_hex(10);
        let scope_id = id_hex(11);
        let mut source = WasmRuntime::new(&document_id, &scope_id, &id_hex(13)).unwrap();
        let mut target = WasmRuntime::new(&document_id, &scope_id, &id_hex(14)).unwrap();
        // The target learns the root text by applying the change that created it.
        let (text_id, creation) = create_root_text(&mut source);
        target.apply_change(&creation.outbound_change()).unwrap();

        let commit = source.insert_text(&text_id, 0, "replicated").unwrap();
        let apply = target.apply_change(&commit.outbound_change()).unwrap();

        assert_eq!(apply.accepted_changes(), 1);
        assert_eq!(apply.pending_changes(), 0);
        assert_eq!(apply.patch_count(), 1);
        assert_eq!(apply.patches_bytes(), commit.patches_bytes());
        assert_eq!(target.visible_text(&text_id).unwrap(), "replicated");
        assert_eq!(
            target.state_hash_hex().unwrap(),
            source.state_hash_hex().unwrap()
        );
    }

    #[test]
    fn binary_snapshot_goldens_hold_at_the_binding_boundary() {
        let zero = "0".repeat(32);
        let actor = format!("{}01", "0".repeat(30));
        let runtime = WasmRuntime::new(&zero, &zero, &actor).unwrap();
        let artifact = runtime.snapshot().unwrap();
        assert_eq!(
            artifact.snapshot_format_version(),
            collab_snapshot::SNAPSHOT_FORMAT_VERSION
        );
        assert_eq!(
            artifact.canonical_state_epoch(),
            collab_snapshot::CANONICAL_STATE_EPOCH
        );
        assert_eq!(
            artifact.kernel_state_hash_hex(),
            runtime.state_hash_hex().unwrap()
        );
        let empty = collab_conformance::snapshot_golden("empty");
        assert_eq!(artifact.snapshot_blob_bytes(), empty.snapshot_blob_bytes);
        assert_eq!(artifact.kernel_state_hash_hex(), empty.kernel_state_hash);

        let golden = collab_conformance::snapshot_golden("populated");
        let runtime = WasmRuntime {
            runtime: collab_conformance::build_populated_golden_document(),
        };
        let artifact = runtime.snapshot().unwrap();
        assert_eq!(artifact.snapshot_blob_bytes(), golden.snapshot_blob_bytes);
        assert_eq!(artifact.snapshot_blob_hash_hex(), golden.snapshot_blob_hash);
        assert_eq!(artifact.kernel_state_hash_hex(), golden.kernel_state_hash);

        let decode_actor = format!("{}02", "0".repeat(30));
        let restored =
            WasmRuntime::try_from_snapshot(&golden.snapshot_blob_bytes, &decode_actor).unwrap();
        assert_eq!(restored.state_hash_hex().unwrap(), golden.kernel_state_hash);
        assert_eq!(
            restored.snapshot().unwrap().snapshot_blob_bytes(),
            golden.snapshot_blob_bytes
        );
    }

    /// The WASM commit of one vector command, through the host-command entry points (RM4.5 R5). A
    /// host command is the one-shot entry; a block is two steps of one transaction (its creation,
    /// then its placement from the identity that the creation reported, ADR-0022 rule I4); every
    /// other component command is one host command built from the registry of the runtime.
    fn commit_vector(
        runtime: &mut WasmRuntime,
        command: &collab_conformance::VectorCommand,
    ) -> WasmCommitResult {
        use collab_conformance::VectorCommand;
        use collab_runtime::sugar;
        let bytes = |command: &Command| host_step_bytes(command);
        match command {
            VectorCommand::Host(command) => runtime
                .try_transact_host_command(true, &bytes(command))
                .unwrap(),
            VectorCommand::TextBlock { kind, block_index } => {
                let create = sugar::create_text_block_command(&runtime.runtime, *kind).unwrap();
                let order = runtime.runtime.text_block_order().unwrap();
                let tx = runtime.try_begin_transaction(true).unwrap();
                let created = runtime
                    .try_execute_host_command(tx, &bytes(&create))
                    .unwrap();
                let component =
                    ComponentId::from_hex(&created.created_id_hex_at(0).unwrap()).unwrap();
                let before = match block_index.checked_sub(1) {
                    None => collab_types::BlockRef::Start,
                    Some(previous) => collab_types::BlockRef::Component(order[previous]),
                };
                let after = order.get(*block_index).copied().map_or(
                    collab_types::BlockRef::End,
                    collab_types::BlockRef::Component,
                );
                runtime
                    .try_execute_host_command(
                        tx,
                        &bytes(&Command::AttachComponent {
                            component_id: component,
                            target: PlacementTarget::ScopeRoot,
                            before,
                            after,
                        }),
                    )
                    .unwrap();
                runtime.try_commit_transaction(tx).unwrap()
            }
            VectorCommand::Dataset { fields } => {
                let create = sugar::create_dataset_command(&runtime.runtime, fields).unwrap();
                runtime
                    .try_transact_host_command(true, &bytes(&create))
                    .unwrap()
            }
            VectorCommand::DatasetCell {
                dataset_id,
                row_id,
                field_id,
                value,
            } => {
                let write =
                    sugar::set_dataset_cell_command(*dataset_id, row_id, field_id, value).unwrap();
                runtime
                    .try_transact_host_command(true, &bytes(&write))
                    .unwrap()
            }
            VectorCommand::TableView { dataset_id } => {
                let create =
                    sugar::create_table_view_command(&runtime.runtime, *dataset_id).unwrap();
                runtime
                    .try_transact_host_command(true, &bytes(&create))
                    .unwrap()
            }
            VectorCommand::ChartView {
                dataset_id,
                label_field_id,
                value_field_id,
            } => {
                let create = sugar::create_chart_view_command(
                    &runtime.runtime,
                    *dataset_id,
                    label_field_id,
                    value_field_id,
                )
                .unwrap();
                runtime
                    .try_transact_host_command(true, &bytes(&create))
                    .unwrap()
            }
        }
    }

    /// The merged result of the two steps of a block inside the open transaction `tx`: the patches
    /// of the creation and of the placement, in order (the step result of the removed typed block
    /// command).
    fn step_block(
        runtime: &mut WasmRuntime,
        tx: u64,
        kind: collab_runtime::sugar::TextBlockKind,
        block_index: usize,
    ) -> Vec<u8> {
        let create =
            collab_runtime::sugar::create_text_block_command(&runtime.runtime, kind).unwrap();
        let order = runtime.runtime.text_block_order().unwrap();
        let created = runtime
            .try_execute_host_command(tx, &host_step_bytes(&create))
            .unwrap();
        let component = ComponentId::from_hex(&created.created_id_hex_at(0).unwrap()).unwrap();
        let before = match block_index.checked_sub(1) {
            None => collab_types::BlockRef::Start,
            Some(previous) => collab_types::BlockRef::Component(order[previous]),
        };
        let after = order.get(block_index).copied().map_or(
            collab_types::BlockRef::End,
            collab_types::BlockRef::Component,
        );
        let placed = runtime
            .try_execute_host_command(
                tx,
                &host_step_bytes(&Command::AttachComponent {
                    component_id: component,
                    target: PlacementTarget::ScopeRoot,
                    before,
                    after,
                }),
            )
            .unwrap();
        let mut patches = Patch::decode_list_v1(&created.patches_bytes()).unwrap();
        patches.extend(Patch::decode_list_v1(&placed.patches_bytes()).unwrap());
        Patch::encode_list_v1(&patches).unwrap()
    }

    fn run_wasm_command_vectors_and_projections_digests(
    ) -> Vec<collab_conformance::ConnectorVectorDigest> {
        use collab_conformance::{
            command_vectors_golden, snapshot_golden, transaction_lifecycle_golden,
            ConnectorVectorDigest,
        };

        let mut digests = Vec::new();
        let suite = command_vectors_golden();
        let document_id = id_hex(0);
        let scope_id = id_hex(0);
        let base_actor = "00000000000000000000000000000001";
        let actor_hex = &suite.actor_id;
        let peer_actor_hex = id_hex(0x99);
        // The command vectors name the root text that their base document creates.
        let text_id = suite.text_id.clone();

        let tx_golden = transaction_lifecycle_golden("multi-command-with-failed-step-and-abort-v1");
        let empty_rt = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
        let empty_vis = empty_rt.visible_text(&text_id).unwrap();
        let empty_hash = empty_rt.state_hash_hex().unwrap();
        assert_eq!(empty_hash, tx_golden.initial_kernel_state_hash);
        digests.push(ConnectorVectorDigest {
            id: "empty-runtime".to_string(),
            kind: "binary-v1-snapshot".to_string(),
            visible_text: empty_vis,
            state_hash_hex: empty_hash,
        });

        for snap_id in ["empty", "populated"] {
            let snap_golden = snapshot_golden(snap_id);
            let restored =
                WasmRuntime::from_snapshot(&snap_golden.snapshot_blob_bytes, base_actor).unwrap();
            assert_eq!(
                restored.state_hash_hex().unwrap(),
                snap_golden.kernel_state_hash
            );
        }

        let mut pop_rt = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
        // RM4.5 R2c and R5: the identity of a created dataset or view is derived from the creating
        // operation (ADR-0022 decision 2.1), so the transaction is stepped through the host-command
        // entry and each created identity is read from the created list of its step.
        let pop_tx = pop_rt.begin_transaction(true).unwrap();
        let created_of_step = |result: &WasmCommandResult| -> ComponentId {
            assert_eq!(
                result.created_kind_at(0),
                Some(0),
                "a component is reported first"
            );
            ComponentId::from_hex(&result.created_id_hex_at(0).unwrap()).unwrap()
        };
        step_block(
            &mut pop_rt,
            pop_tx,
            collab_runtime::sugar::TextBlockKind::Paragraph,
            0,
        );
        // The text is one root text that the transaction creates (ADR-0022 decision 2.3): the
        // created list reports its identity. The populated document is another document than the
        // base of the command vectors, so it has its own root text.
        let pop_root = pop_rt
            .try_execute_host_command(pop_tx, &host_step_bytes(&Command::CreateRootText))
            .unwrap();
        assert_eq!(pop_root.created_kind_at(0), Some(3));
        let pop_text = pop_root.created_id_hex_at(0).unwrap();
        pop_rt
            .execute_command(
                pop_tx,
                &WasmCommand::insert_text(&pop_text, 0, "abcd").unwrap(),
            )
            .unwrap();
        pop_rt
            .execute_command(
                pop_tx,
                &WasmCommand::create_text_comment(
                    &pop_text,
                    0,
                    2,
                    "note",
                    "tester",
                    Some("ab".into()),
                )
                .unwrap(),
            )
            .unwrap();
        let pop_fields = vec![
            collab_types::DatasetField {
                field_id: "name".into(),
                field_type: DatasetFieldType::Text,
            },
            collab_types::DatasetField {
                field_id: "score".into(),
                field_type: DatasetFieldType::Int,
            },
        ];
        let step = |runtime: &mut WasmRuntime, command: &Command| {
            runtime
                .try_execute_host_command(pop_tx, &host_step_bytes(command))
                .unwrap()
        };
        let create =
            collab_runtime::sugar::create_dataset_command(&pop_rt.runtime, &pop_fields).unwrap();
        let pop_dataset = created_of_step(&step(&mut pop_rt, &create));
        let create =
            collab_runtime::sugar::create_table_view_command(&pop_rt.runtime, pop_dataset).unwrap();
        step(&mut pop_rt, &create);
        let create = collab_runtime::sugar::create_chart_view_command(
            &pop_rt.runtime,
            pop_dataset,
            "name",
            "score",
        )
        .unwrap();
        step(&mut pop_rt, &create);
        for (field, value) in [
            ("name", DatasetCellValue::Text("Ada".into())),
            ("score", DatasetCellValue::Int(9)),
        ] {
            let write = collab_runtime::sugar::set_dataset_cell_command(
                pop_dataset,
                "row-1",
                field,
                &value,
            )
            .unwrap();
            step(&mut pop_rt, &write);
        }
        pop_rt.commit_transaction(pop_tx).unwrap();
        pop_rt.insert_text(&pop_text, 0, "XY").unwrap();
        pop_rt.delete_text(&pop_text, 2, 4).unwrap();
        let pop_vis = pop_rt.visible_text(&pop_text).unwrap();
        let pop_hash = pop_rt.state_hash_hex().unwrap();
        assert_eq!(pop_vis, "XYcd");
        digests.push(ConnectorVectorDigest {
            id: "populated-authoring".to_string(),
            kind: "binary-v1-snapshot".to_string(),
            visible_text: pop_vis,
            state_hash_hex: pop_hash,
        });

        // The dataset and the views of the base document: their identities are derived, so they
        // are read from the document that the base snapshot restores.
        let base_reference = {
            let base = Snapshot::decode_canonical(&suite.base_snapshot_blob_bytes).unwrap();
            DocumentRuntime::from_snapshot(base, collab_conformance::actor(actor_hex)).unwrap()
        };
        let (base_dataset_id, base_table_id, base_chart_id) = (
            collab_conformance::populated_dataset_id(&base_reference).to_hex(),
            collab_conformance::populated_table_view_id(&base_reference).to_hex(),
            collab_conformance::populated_chart_view_id(&base_reference).to_hex(),
        );

        for case in &suite.cases {
            let mut runtime =
                WasmRuntime::from_snapshot(&suite.base_snapshot_blob_bytes, actor_hex).unwrap();
            assert_eq!(
                runtime.state_hash_hex().unwrap(),
                suite.base_kernel_state_hash,
                "base hash mismatch for {}",
                case.id
            );

            let commit = match case.id.as_str() {
                "insert-text" => runtime.insert_text(&text_id, 6, "✨").unwrap(),
                "delete-text" => runtime.delete_text(&text_id, 5, 7).unwrap(),
                "set-mark" => runtime
                    .set_mark_bool(&text_id, 6, 10, "core.italic", true, "Expanding")
                    .unwrap(),
                "clear-mark" => runtime
                    .clear_mark(&text_id, 0, 5, "core.bold", "Fixed")
                    .unwrap(),
                "create-text-comment" => runtime
                    .create_text_comment(
                        &text_id,
                        6,
                        10,
                        "check suffix",
                        "reviewer",
                        Some("beta".into()),
                    )
                    .unwrap(),
                "create-text-block" | "create-dataset" | "set-dataset-cell"
                | "create-table-view" | "create-chart-view" => commit_vector(
                    &mut runtime,
                    &collab_conformance::command_for_golden_id(&case.id, &base_reference),
                ),
                other => panic!("unexpected command golden id: {other}"),
            };

            assert_eq!(
                commit.change_id_hex(),
                case.change_id,
                "change_id mismatch for {}",
                case.id
            );
            assert_eq!(
                commit.outbound_change(),
                case.outbound_change_bytes,
                "outbound_change mismatch for {}",
                case.id
            );
            assert_eq!(
                commit.patches_bytes(),
                case.patches_bytes,
                "patches_bytes mismatch for {}",
                case.id
            );
            assert_eq!(
                commit.state_hash_hex(),
                case.post_kernel_state_hash,
                "post_kernel_state_hash mismatch for {}",
                case.id
            );

            // Verify structured patches match decoded canonical patch list.
            let expected_patches = Patch::decode_list_v1(&case.patches_bytes).unwrap();
            assert_eq!(commit.patch_count(), expected_patches.len());
            for (idx, expected) in expected_patches.into_iter().enumerate() {
                assert_eq!(
                    commit.patch_at(idx).unwrap(),
                    WasmPatch::from_patch(&expected),
                    "structured patch mismatch at index {idx} for {}",
                    case.id
                );
            }

            if case.id == "create-text-comment" {
                // The thread identity is derived (ADR-0022 decision 2.1) and read from the
                // CommentChanged patch; no host identifier exists.
                assert_eq!(commit.patch_count(), 1);
                let patch = commit.patch_at(0).unwrap();
                assert_eq!(patch.kind(), "CommentChanged");
                let derived = patch.comment_id_hex().unwrap();
                let range = runtime.resolve_comment_range(&derived).unwrap();
                assert_eq!(range.start_scalar(), 6);
                assert_eq!(range.end_scalar(), 10);
            }
            if case.id == "create-text-block" {
                // The commit lists the component and the owned text that the runtime derived for the
                // created block (RM4.5 R2b, R5), and the order holds that component second.
                let order = runtime.text_block_order().unwrap();
                assert_eq!(order.len(), 2);
                assert_eq!(
                    created_of_commit(&commit)
                        .first()
                        .map(|(kind, id)| (*kind, id.clone())),
                    Some((0, order[1].clone()))
                );
                assert_eq!(runtime.text_block_count().unwrap(), 2);
                assert_eq!(
                    runtime.text_block_id_at(0).unwrap().as_deref(),
                    Some(order[0].as_str())
                );
                assert_eq!(
                    runtime.text_block_id_at(1).unwrap().as_deref(),
                    Some(order[1].as_str())
                );
            }

            let vis = runtime.visible_text(&text_id).unwrap();
            let state_hash = runtime.state_hash_hex().unwrap();
            assert_eq!(state_hash, case.post_kernel_state_hash);
            digests.push(ConnectorVectorDigest {
                id: case.id.clone(),
                kind: "binary-v1-command".to_string(),
                visible_text: vis,
                state_hash_hex: state_hash,
            });

            // Verify peer replica converges on `outbound_change`.
            let mut peer =
                WasmRuntime::from_snapshot(&suite.base_snapshot_blob_bytes, &peer_actor_hex)
                    .unwrap();
            let apply = peer.apply_change(&commit.outbound_change()).unwrap();
            assert_eq!(apply.accepted_changes(), 1);
            assert_eq!(apply.state_hash_hex(), case.post_kernel_state_hash);
            assert!(apply.patch_count() >= 1);
        }

        // Projections on the base populated snapshot
        let rt_proj =
            WasmRuntime::from_snapshot(&suite.base_snapshot_blob_bytes, actor_hex).unwrap();
        let table = rt_proj.table_projection(&base_table_id).unwrap();
        assert_eq!(table.component_id_hex(), base_table_id);
        assert_eq!(table.dataset_id_hex(), base_dataset_id);
        assert_eq!(table.field_count(), 2);
        assert_eq!(table.field_id_at(0).as_deref(), Some("name"));
        assert_eq!(table.field_type_at(0).as_deref(), Some("Text"));
        assert_eq!(table.field_id_at(1).as_deref(), Some("score"));
        assert_eq!(table.field_type_at(1).as_deref(), Some("Int"));
        assert_eq!(table.row_count(), 1);
        assert_eq!(table.row_id_at(0).as_deref(), Some("row-1"));
        assert_eq!(table.cell_count_at(0), 2);
        assert_eq!(table.cell_field_id_at(0, 0).as_deref(), Some("name"));
        assert_eq!(table.cell_kind_at(0, 0).as_deref(), Some("Text"));
        assert_eq!(table.cell_text_at(0, 0).as_deref(), Some("Ada"));
        assert_eq!(table.cell_field_id_at(0, 1).as_deref(), Some("score"));
        assert_eq!(table.cell_kind_at(0, 1).as_deref(), Some("Int"));
        assert_eq!(table.cell_int_at(0, 1), Some(9));
        let decoded_table = TableProjection::decode_v1(&table.projection_bytes()).unwrap();
        assert_eq!(decoded_table.component_id.to_hex(), base_table_id);

        let chart = rt_proj.chart_projection(&base_chart_id).unwrap();
        assert_eq!(chart.component_id_hex(), base_chart_id);
        assert_eq!(chart.dataset_id_hex(), base_dataset_id);
        assert_eq!(chart.label_field_id(), "name");
        assert_eq!(chart.value_field_id(), "score");
        assert_eq!(chart.point_count(), 1);
        assert_eq!(chart.point_row_id_at(0).as_deref(), Some("row-1"));
        assert_eq!(chart.point_label_at(0).as_deref(), Some("Ada"));
        assert_eq!(chart.point_value_at(0), Some(9));
        let decoded_chart = ChartProjection::decode_v1(&chart.projection_bytes()).unwrap();
        assert_eq!(decoded_chart.component_id.to_hex(), base_chart_id);

        digests
    }

    #[test]
    fn w1_8_wasm_command_vectors_and_projections_match_binary_v1_goldens() {
        let digests = run_wasm_command_vectors_and_projections_digests();
        assert_eq!(digests.len(), 12);
    }

    fn run_wasm_transaction_lifecycle_anchor_and_undo_digests(
    ) -> Vec<collab_conformance::ConnectorVectorDigest> {
        use collab_conformance::ConnectorVectorDigest;

        let mut digests = Vec::new();
        let document_id = DocumentId::default().to_hex();
        let scope_id = ScopeId::default().to_hex();

        // 1. Transaction lifecycle golden.
        let tx_golden = collab_conformance::transaction_lifecycle_golden(
            "multi-command-with-failed-step-and-abort-v1",
        );
        let mut runtime = WasmRuntime::new(&document_id, &scope_id, &tx_golden.actor_id).unwrap();
        assert_eq!(
            runtime.state_hash_hex().unwrap(),
            tx_golden.initial_kernel_state_hash
        );

        let tx_handle = runtime.begin_transaction(true).unwrap();
        // Step 0 creates the root text and reports its identity (ADR-0022 decision 2.3); the
        // later steps write it.
        let step0 = runtime
            .try_execute_host_command(tx_handle, &host_step_bytes(&Command::CreateRootText))
            .unwrap();
        assert_eq!(step0.patch_count(), 0);
        assert_eq!(step0.created_kind_at(0), Some(3));
        let text_id = step0.created_id_hex_at(0).unwrap();
        assert_eq!(text_id, tx_golden.text_id);

        let step1_patches = step_block(
            &mut runtime,
            tx_handle,
            collab_runtime::sugar::TextBlockKind::Heading { level: 1 },
            0,
        );
        assert_eq!(step1_patches, tx_golden.step_1_patches_bytes);

        let step2 = runtime
            .execute_command(
                tx_handle,
                &WasmCommand::insert_text(&text_id, 0, "Hi🌍!").unwrap(),
            )
            .unwrap();
        assert_eq!(step2.patches_bytes(), tx_golden.step_2_patches_bytes);
        assert_eq!(step2.patch_count(), 1);
        assert_eq!(
            step2.patch_at(0).unwrap().range(),
            Some(WasmUtf16Range { start: 0, len: 5 })
        );

        let failed_step = runtime.try_execute_command(
            tx_handle,
            &WasmCommand::delete_text(&text_id, 2, 99).unwrap(),
        );
        assert!(matches!(failed_step, Err(CollabError::InvalidRange)));
        assert_eq!(
            wasm_error_from_collab(failed_step.err().unwrap()).code(),
            "InvalidRange"
        );

        let step4 = runtime
            .execute_command(
                tx_handle,
                &WasmCommand::set_mark_bool(&text_id, 0, 3, "core.bold", true, "Fixed").unwrap(),
            )
            .unwrap();
        assert_eq!(step4.patches_bytes(), tx_golden.step_4_patches_bytes);
        assert_eq!(step4.patch_count(), 1);
        assert_eq!(
            step4.patch_at(0).unwrap().range(),
            Some(WasmUtf16Range { start: 0, len: 4 })
        );

        let stale_tx = runtime.begin_transaction(true).unwrap();

        let committed = runtime.commit_transaction(tx_handle).unwrap();
        assert_eq!(committed.change_id_hex(), tx_golden.committed_change_id);
        assert_eq!(
            committed.outbound_change(),
            tx_golden.committed_outbound_change_bytes
        );
        assert_eq!(committed.patches_bytes(), tx_golden.committed_patches_bytes);
        assert_eq!(
            committed.state_hash_hex(),
            tx_golden.post_commit_kernel_state_hash
        );
        assert_eq!(
            runtime.visible_text(&text_id).unwrap(),
            tx_golden.post_commit_visible_text
        );

        // Reusing a committed transaction handle must fail with UnknownTransaction.
        assert_eq!(
            runtime.try_commit_transaction(tx_handle).err(),
            Some(CollabError::UnknownTransaction)
        );
        // Executing on `stale_tx` after `tx_handle` committed fails with StaleTransaction,
        // and committing an empty transaction fails with EmptyOperations.
        assert_eq!(
            runtime
                .try_execute_command(
                    stale_tx,
                    &WasmCommand::insert_text(&text_id, 0, "x").unwrap(),
                )
                .err(),
            Some(CollabError::StaleTransaction)
        );
        assert_eq!(
            runtime.try_commit_transaction(stale_tx).err(),
            Some(CollabError::EmptyOperations)
        );

        // Aborted transaction and failed atomic `transact` do not advance actor sequence.
        let aborted_tx = runtime.begin_transaction(true).unwrap();
        runtime
            .execute_command(
                aborted_tx,
                &WasmCommand::insert_text(&text_id, 4, " NO").unwrap(),
            )
            .unwrap();
        runtime.abort_transaction(aborted_tx).unwrap();

        let mut bad_batch = WasmCommandBatch::new();
        bad_batch.push(&WasmCommand::insert_text(&text_id, 4, " NEVER").unwrap());
        bad_batch.push(&WasmCommand::delete_text(&text_id, 0, 999).unwrap());
        assert_eq!(
            runtime.try_transact(true, &bad_batch).err(),
            Some(CollabError::InvalidRange)
        );
        assert_eq!(
            runtime.state_hash_hex().unwrap(),
            tx_golden.post_commit_kernel_state_hash
        );

        let followup = runtime.insert_text(&text_id, 4, "?").unwrap();
        assert_eq!(followup.change_id_hex(), tx_golden.followup_change_id);
        assert_eq!(
            followup.state_hash_hex(),
            tx_golden.post_followup_kernel_state_hash
        );
        assert_eq!(
            followup.outbound_change(),
            tx_golden.followup_outbound_change_bytes
        );
        assert_eq!(followup.patches_bytes(), tx_golden.followup_patches_bytes);
        let tx_vis = runtime.visible_text(&text_id).unwrap();
        assert_eq!(tx_vis, tx_golden.post_followup_visible_text);
        let tx_hash = runtime.state_hash_hex().unwrap();
        assert_eq!(tx_hash, tx_golden.post_followup_kernel_state_hash);
        digests.push(ConnectorVectorDigest {
            id: tx_golden.id.clone(),
            kind: "binary-v1-transaction".to_string(),
            visible_text: tx_vis,
            state_hash_hex: tx_hash,
        });

        // 2. Anchor vector golden.
        let anchor_vec =
            collab_conformance::anchor_vector_golden("text-anchor-v1-concurrent-edits");
        let mut runtime_a =
            WasmRuntime::new(&document_id, &scope_id, &anchor_vec.actor_1_id).unwrap();
        let mut runtime_b =
            WasmRuntime::new(&document_id, &scope_id, &anchor_vec.actor_2_id).unwrap();
        let anchor_text_id = &anchor_vec.text_id;

        // The base change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
        let base_commit = commit_root_text_with(&mut runtime_a, anchor_text_id, "ab👋cd");
        assert_eq!(
            base_commit.created_id_hex_at(0).as_deref(),
            Some(anchor_text_id.as_str())
        );
        assert_eq!(base_commit.change_id_hex(), anchor_vec.base_change_id);
        assert_eq!(base_commit.outbound_change(), anchor_vec.base_change_bytes);
        runtime_b
            .apply_change(&base_commit.outbound_change())
            .unwrap();

        let specs = [
            (0usize, "AfterConcurrent", &anchor_vec.start_anchor_bytes),
            (
                3usize,
                "BeforeConcurrent",
                &anchor_vec.gap_before_anchor_bytes,
            ),
            (
                3usize,
                "AfterConcurrent",
                &anchor_vec.gap_after_anchor_bytes,
            ),
            (5usize, "BeforeConcurrent", &anchor_vec.end_anchor_bytes),
        ];
        let mut blobs = Vec::new();
        for (idx, (scalar_index, assoc, expected_bytes)) in specs.iter().enumerate() {
            let blob = runtime_a
                .anchor_at(anchor_text_id, *scalar_index, assoc)
                .unwrap();
            assert_eq!(&blob, *expected_bytes);
            assert_eq!(
                runtime_a.resolve_anchor(&blob).unwrap(),
                anchor_vec.initial_resolved[idx]
            );
            blobs.push(blob);
        }

        let apply_ins = runtime_a
            .apply_change(&anchor_vec.concurrent_insert_change_bytes)
            .unwrap();
        assert_eq!(
            apply_ins.patches_bytes(),
            anchor_vec.concurrent_insert_apply_patches_bytes
        );
        for (idx, blob) in blobs.iter().enumerate() {
            assert_eq!(
                runtime_a.resolve_anchor(blob).unwrap(),
                anchor_vec.post_insert_resolved[idx]
            );
        }

        let apply_del = runtime_a
            .apply_change(&anchor_vec.concurrent_delete_change_bytes)
            .unwrap();
        assert_eq!(
            apply_del.patches_bytes(),
            anchor_vec.concurrent_delete_apply_patches_bytes
        );
        for (idx, blob) in blobs.iter().enumerate() {
            assert_eq!(
                runtime_a.resolve_anchor(blob).unwrap(),
                anchor_vec.post_delete_resolved[idx]
            );
        }
        assert_eq!(
            runtime_a.try_resolve_anchor(&[0xff, 0x00]).err(),
            Some(CollabError::InvalidAnchor)
        );
        let a_vis = runtime_a.visible_text(anchor_text_id).unwrap();
        assert_eq!(a_vis, anchor_vec.post_delete_visible_text);
        let a_hash = runtime_a.state_hash_hex().unwrap();
        assert_eq!(a_hash, anchor_vec.post_delete_kernel_state_hash);
        digests.push(ConnectorVectorDigest {
            id: anchor_vec.id.clone(),
            kind: "binary-v1-anchor".to_string(),
            visible_text: a_vis,
            state_hash_hex: a_hash,
        });

        // 3. Undo vector golden.
        let undo_vec =
            collab_conformance::undo_vector_golden("selective-insertion-undo-and-rejections-v1");
        let mut undo_runtime =
            WasmRuntime::new(&document_id, &scope_id, &undo_vec.actor_id).unwrap();
        let undo_text_id = &undo_vec.text_id;

        // The first change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
        let u1 = commit_root_text_with(&mut undo_runtime, undo_text_id, "Hello ");
        assert_eq!(
            u1.created_id_hex_at(0).as_deref(),
            Some(undo_text_id.as_str())
        );
        assert_eq!(u1.change_id_hex(), undo_vec.setup_insert.change_id);

        let u2 = undo_runtime.insert_text(undo_text_id, 6, "brave ").unwrap();
        assert_eq!(u2.change_id_hex(), undo_vec.target_insert.change_id);

        let u3 = undo_runtime.insert_text(undo_text_id, 12, "world").unwrap();
        assert_eq!(u3.change_id_hex(), undo_vec.later_insert.change_id);

        let undone = undo_runtime.undo_change(&u2.change_id_hex()).unwrap();
        assert_eq!(undone.change_id_hex(), undo_vec.undo_change_id);
        assert_eq!(
            undone.outbound_change(),
            undo_vec.undo_outbound_change_bytes
        );
        assert_eq!(undone.patches_bytes(), undo_vec.undo_patches_bytes);
        assert_eq!(
            undone.state_hash_hex(),
            undo_vec.undo_post_kernel_state_hash
        );
        let u_vis = undo_runtime.visible_text(undo_text_id).unwrap();
        assert_eq!(u_vis, undo_vec.undo_post_visible_text);

        let del = undo_runtime.delete_text(undo_text_id, 5, 11).unwrap();
        assert_eq!(
            del.change_id_hex(),
            undo_vec.unsupported_delete_target.change_id
        );
        let undo_err = undo_runtime.try_undo_change(&del.change_id_hex()).err();
        assert!(matches!(undo_err, Some(CollabError::UnsupportedUndo(_))));
        assert_eq!(
            wasm_error_from_collab(undo_err.unwrap()).code(),
            "UnsupportedUndo"
        );
        let u_hash = undo_runtime.state_hash_hex().unwrap();
        assert_eq!(
            u_hash,
            undo_vec.unsupported_delete_target.post_kernel_state_hash
        );
        // RM4.7 review fix, X7: the digest pins one state, the state after the later delete, so the
        // visible text is sampled there too (the text after the undo was asserted above).
        digests.push(ConnectorVectorDigest {
            id: undo_vec.id.clone(),
            kind: "binary-v1-undo".to_string(),
            visible_text: undo_runtime.visible_text(undo_text_id).unwrap(),
            state_hash_hex: u_hash,
        });

        digests
    }

    #[test]
    fn w1_8_wasm_transaction_lifecycle_anchor_and_undo_match_binary_v1_goldens() {
        let digests = run_wasm_transaction_lifecycle_anchor_and_undo_digests();
        assert_eq!(digests.len(), 3);
    }

    #[test]
    fn invalid_hex_id_returns_js_error() {
        let error = parse_document_id("not-hex").unwrap_err();
        assert!(error.to_string().contains("invalid hex length"));
    }

    fn id_hex(byte: u8) -> String {
        [byte; 16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    #[test]
    fn snapshot_restore_and_registry_identity_hold_at_the_binding_boundary() {
        let zero = "0".repeat(32);
        let actor = format!("{}47", "0".repeat(30));
        let runtime = WasmRuntime::new(&zero, &zero, &actor).unwrap();
        assert_eq!(
            runtime.official_registry_sha256_hex(),
            collab_types::ComponentRegistryHash::from_bytes(
                collab_snapshot::kernel::official_registry_sha256()
            )
            .to_hex()
        );
        let bytes = runtime.snapshot().unwrap().snapshot_blob_bytes();
        let restored = WasmRuntime::try_from_snapshot(&bytes, &actor).unwrap();
        assert_eq!(
            restored.state_hash_hex().unwrap(),
            runtime.state_hash_hex().unwrap()
        );

        let rejections: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/conformance/vectors/contract-rejections.json"
        ))
        .unwrap();
        let case = rejections["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "snapshot-unknown-version")
            .unwrap();
        let hex = case["cbor_hex"].as_str().unwrap();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
        let error = match WasmRuntime::try_from_snapshot(&bytes, &actor) {
            Ok(_) => panic!("an unknown snapshot-blob version must be rejected"),
            Err(error) => error,
        };
        assert_eq!(error.code(), "UnsupportedArtifactVersion");
    }

    #[test]
    fn f1_wasm_drives_abstract_text_and_replication_vectors_with_identical_hashes() {
        use collab_conformance::{
            abstract_text_vectors, connector_apply_text_patches, connector_permutations,
            run_connector_conformance_suite, scalar_boundaries, AbstractTextVectorCommand,
            ConnectorVectorDigest,
        };
        use std::collections::BTreeMap;

        let reference_digests = run_connector_conformance_suite();
        assert_eq!(reference_digests.len(), 29);
        let mut wasm_digests: Vec<ConnectorVectorDigest> = Vec::new();

        let document_id = id_hex(0);
        let scope_id = id_hex(0);
        let base_actor = "00000000000000000000000000000001";
        let observer_actor = "00000000000000000000000000000009";
        // The text of every abstract vector is one root text that the first change of the base
        // runtime creates (ADR-0022 decision 2.3, RT1), so its identity is the same for every
        // vector.
        let text_id = first_root_text_hex(base_actor);

        for case in abstract_text_vectors() {
            if case.id == "unicode-index-conversion" {
                let mut rt = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
                let commit = commit_root_text_with(&mut rt, &text_id, &case.initial);
                assert_eq!(commit.state_hash_hex(), case.expected_state_hash_hex);
                for (scalar_idx, _, _) in scalar_boundaries(&case.initial) {
                    let blob = rt
                        .anchor_at(&text_id, scalar_idx, "BeforeConcurrent")
                        .unwrap();
                    assert_eq!(rt.resolve_anchor(&blob).unwrap(), scalar_idx);
                }
                let vis = rt.visible_text(&text_id).unwrap();
                let hash = rt.state_hash_hex().unwrap();
                assert_eq!(vis, case.expected_visible_text);
                assert_eq!(hash, case.expected_state_hash_hex);
                wasm_digests.push(ConnectorVectorDigest {
                    id: case.id,
                    kind: "text-v1".to_string(),
                    visible_text: vis,
                    state_hash_hex: hash,
                });
                continue;
            }

            let mut base = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
            commit_root_text_with(&mut base, &text_id, &case.initial);
            for mark in &case.setup_marks {
                base.set_mark_bool(
                    &text_id,
                    mark.start_scalar,
                    mark.end_scalar,
                    &mark.key,
                    mark.value,
                    &mark.boundary_mode,
                )
                .unwrap();
            }
            let mut anchor_blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
            for spec in &case.anchors {
                let blob = base
                    .anchor_at(&text_id, spec.scalar_index, &spec.association)
                    .unwrap();
                anchor_blobs.insert(spec.name.clone(), blob);
            }
            let base_snap = base.snapshot().unwrap().snapshot_blob_bytes();
            let base_visible = base.visible_text(&text_id).unwrap();

            let mut branch_changes: Vec<Vec<u8>> = Vec::new();
            for branch in &case.branches {
                let mut br_rt =
                    WasmRuntime::from_snapshot(&base_snap, &branch.actor_id_hex).unwrap();
                let mut batch = WasmCommandBatch::new();
                for cmd in &branch.commands {
                    match cmd {
                        AbstractTextVectorCommand::Insert { scalar_index, text } => {
                            let c =
                                WasmCommand::insert_text(&text_id, *scalar_index, text).unwrap();
                            batch.push(&c);
                        }
                        AbstractTextVectorCommand::Delete {
                            start_scalar,
                            end_scalar,
                        } => {
                            let c = WasmCommand::delete_text(&text_id, *start_scalar, *end_scalar)
                                .unwrap();
                            batch.push(&c);
                        }
                    }
                }
                let commit = br_rt.transact(true, &batch).unwrap();
                branch_changes.push(commit.outbound_change());
            }

            let mut canonical_vis: Option<String> = None;
            let mut canonical_hash: Option<String> = None;
            for delivery in &case.deliveries {
                let mut replica = WasmRuntime::from_snapshot(&base_snap, base_actor).unwrap();
                let mut projection = base_visible.clone();
                let mut accepted_total = 0usize;
                for &idx in delivery {
                    let applied = replica.apply_change(&branch_changes[idx]).unwrap();
                    accepted_total += applied.accepted_changes();
                    let patches = Patch::decode_list_v1(&applied.patches_bytes()).unwrap();
                    projection = connector_apply_text_patches(projection, &patches);
                }
                let vis = replica.visible_text(&text_id).unwrap();
                assert_eq!(projection, vis);
                assert_eq!(vis, case.expected_visible_text, "case {}", case.id);
                for forbidden in &case.forbidden_substrings {
                    assert!(!vis.contains(forbidden));
                }
                for run in &case.contiguous_runs {
                    assert!(vis.contains(run));
                }
                for (name, exp_idx) in &case.resolved_scalar_indexes {
                    let blob = anchor_blobs.get(name).unwrap();
                    assert_eq!(replica.resolve_anchor(blob).unwrap(), *exp_idx);
                }
                if let Some(exp_applied) = case.expected_change_applied_count {
                    assert_eq!(accepted_total, exp_applied);
                }
                let hash = replica.state_hash_hex().unwrap();
                assert_eq!(hash, case.expected_state_hash_hex);
                if let Some(ref prev_hash) = canonical_hash {
                    assert_eq!(&hash, prev_hash);
                } else {
                    canonical_hash = Some(hash);
                    canonical_vis = Some(vis);
                }
            }
            wasm_digests.push(ConnectorVectorDigest {
                id: case.id,
                kind: "text-v1".to_string(),
                visible_text: canonical_vis.unwrap(),
                state_hash_hex: canonical_hash.unwrap(),
            });
        }

        // Replication-v1 cases through WasmRuntime (`replication-v1-cases.json`):
        {
            let mut author = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
            let c1 = commit_root_text_with(&mut author, &text_id, "a1").outbound_change();
            let c2 = author
                .insert_text(&text_id, 2, "a2")
                .unwrap()
                .outbound_change();
            let mut replica = WasmRuntime::new(&document_id, &scope_id, observer_actor).unwrap();
            let first = replica.apply_change(&c2).unwrap();
            assert_eq!(first.accepted_changes(), 0);
            assert_eq!(first.pending_changes(), 1);
            assert_eq!(first.patch_count(), 0);
            let second = replica.apply_change(&c1).unwrap();
            assert_eq!(second.accepted_changes(), 2);
            assert_eq!(second.pending_changes(), 0);
            let second_patches = Patch::decode_list_v1(&second.patches_bytes()).unwrap();
            let proj = connector_apply_text_patches(String::new(), &second_patches);
            let vis = replica.visible_text(&text_id).unwrap();
            assert_eq!(proj, "a1a2");
            assert_eq!(vis, "a1a2");
            let hash = replica.state_hash_hex().unwrap();
            wasm_digests.push(ConnectorVectorDigest {
                id: "child-before-parent".to_string(),
                kind: "replication-v1".to_string(),
                visible_text: vis,
                state_hash_hex: hash,
            });
        }
        {
            let mut author = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
            let c1 = commit_root_text_with(&mut author, &text_id, "a1").outbound_change();
            let mut replica = WasmRuntime::new(&document_id, &scope_id, observer_actor).unwrap();
            let mut proj = String::new();
            for i in 0..3 {
                let app = replica.apply_change(&c1).unwrap();
                assert_eq!(app.accepted_changes(), if i == 0 { 1 } else { 0 });
                assert_eq!(app.pending_changes(), 0);
                if i > 0 {
                    assert_eq!(app.patch_count(), 0);
                }
                let patches = Patch::decode_list_v1(&app.patches_bytes()).unwrap();
                proj = connector_apply_text_patches(proj, &patches);
            }
            let vis = replica.visible_text(&text_id).unwrap();
            assert_eq!(proj, "a1");
            assert_eq!(vis, "a1");
            let hash = replica.state_hash_hex().unwrap();
            wasm_digests.push(ConnectorVectorDigest {
                id: "duplicate-change".to_string(),
                kind: "replication-v1".to_string(),
                visible_text: vis,
                state_hash_hex: hash,
            });
        }
        {
            let mut fork_a = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
            let mut fork_b = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
            // Two replicas of one actor create the same root text and fill it differently.
            let res_a = commit_root_text_with(&mut fork_a, &text_id, "fork-alpha");
            let res_b = commit_root_text_with(&mut fork_b, &text_id, "fork-beta");
            let (low_bytes, high_bytes, low_text) = if res_a.change_id_hex() < res_b.change_id_hex()
            {
                (
                    res_a.outbound_change(),
                    res_b.outbound_change(),
                    "fork-alpha",
                )
            } else {
                (
                    res_b.outbound_change(),
                    res_a.outbound_change(),
                    "fork-beta",
                )
            };
            let mut r1 = WasmRuntime::new(&document_id, &scope_id, observer_actor).unwrap();
            r1.apply_change(&low_bytes).unwrap();
            r1.apply_change(&high_bytes).unwrap();
            let mut r2 = WasmRuntime::new(&document_id, &scope_id, observer_actor).unwrap();
            r2.apply_change(&high_bytes).unwrap();
            r2.apply_change(&low_bytes).unwrap();
            assert_eq!(r1.visible_text(&text_id).unwrap(), low_text);
            assert_eq!(r2.visible_text(&text_id).unwrap(), low_text);
            assert_eq!(r1.state_hash_hex().unwrap(), r2.state_hash_hex().unwrap());
            wasm_digests.push(ConnectorVectorDigest {
                id: "actor-fork-deterministic-winner".to_string(),
                kind: "replication-v1".to_string(),
                visible_text: r1.visible_text(&text_id).unwrap(),
                state_hash_hex: r1.state_hash_hex().unwrap(),
            });
        }
        {
            let actors = [
                "00000000000000000000000000000001",
                "00000000000000000000000000000002",
                "00000000000000000000000000000003",
            ];
            let texts = ["a1", "b1", "c1"];
            // A base document creates the shared text, and each author restores its snapshot, so
            // the three changes stay concurrent edits of the same text.
            let mut vector_base = WasmRuntime::new(&document_id, &scope_id, base_actor).unwrap();
            commit_root_text_with(&mut vector_base, &text_id, "");
            let vector_blob = vector_base.snapshot().unwrap().snapshot_blob_bytes();
            let restore_from_base =
                |actor_hex: &str| WasmRuntime::from_snapshot(&vector_blob, actor_hex).unwrap();
            let mut changes = Vec::new();
            for (act, t) in actors.iter().zip(texts.iter()) {
                let mut rt = restore_from_base(act);
                changes.push(rt.insert_text(&text_id, 0, t).unwrap().outbound_change());
            }
            let mut perm_vis: Option<String> = None;
            let mut perm_hash: Option<String> = None;
            for order in connector_permutations(vec![0, 1, 2]) {
                let mut replica = restore_from_base(observer_actor);
                let mut proj = String::new();
                for idx in order {
                    let app = replica.apply_change(&changes[idx]).unwrap();
                    let patches = Patch::decode_list_v1(&app.patches_bytes()).unwrap();
                    proj = connector_apply_text_patches(proj, &patches);
                }
                let vis = replica.visible_text(&text_id).unwrap();
                assert_eq!(proj, "a1b1c1");
                assert_eq!(vis, "a1b1c1");
                let hash = replica.state_hash_hex().unwrap();
                if let Some(ref prev) = perm_hash {
                    assert_eq!(&hash, prev);
                } else {
                    perm_hash = Some(hash);
                    perm_vis = Some(vis);
                }
            }
            wasm_digests.push(ConnectorVectorDigest {
                id: "three-concurrent-change-permutations".to_string(),
                kind: "replication-v1".to_string(),
                visible_text: perm_vis.unwrap(),
                state_hash_hex: perm_hash.unwrap(),
            });

            let mut barrier = restore_from_base("00000000000000000000000000000004");
            for ch in &changes {
                barrier.apply_change(ch).unwrap();
            }
            let barrier_commit = barrier.insert_text(&text_id, 6, "!").unwrap();
            let barrier_bytes = barrier_commit.outbound_change();
            let barrier_hash = barrier_commit.state_hash_hex();
            let mut barrier_vis: Option<String> = None;
            let mut barrier_perm_hash: Option<String> = None;
            for order in connector_permutations(vec![0, 1, 2]) {
                let mut replica = restore_from_base(observer_actor);
                for idx in order {
                    replica.apply_change(&changes[idx]).unwrap();
                }
                replica.apply_change(&barrier_bytes).unwrap();
                let vis = replica.visible_text(&text_id).unwrap();
                let hash = replica.state_hash_hex().unwrap();
                assert_eq!(vis, "a1b1c1!");
                assert_eq!(hash, barrier_hash);
                barrier_vis = Some(vis);
                barrier_perm_hash = Some(hash);
            }
            wasm_digests.push(ConnectorVectorDigest {
                id: "merge-barrier-collapses-frontier".to_string(),
                kind: "replication-v1".to_string(),
                visible_text: barrier_vis.unwrap(),
                state_hash_hex: barrier_perm_hash.unwrap(),
            });
        }

        wasm_digests.extend(run_wasm_command_vectors_and_projections_digests());
        wasm_digests.extend(run_wasm_transaction_lifecycle_anchor_and_undo_digests());

        assert_eq!(wasm_digests.len(), 29);
        assert_eq!(wasm_digests, reference_digests);
        assert_eq!(
            wasm_digests,
            collab_conformance::pinned_connector_digests(),
            "WASM digests must equal the frozen connector-digests-v1.json pin by value"
        );

        if std::env::var_os("ARCANINE_PRINT_CONNECTOR_DIGESTS").is_some() {
            println!(
                "ARCANINE_CONNECTOR_DIGESTS_JSON={}",
                collab_conformance::format_connector_digests_json(&wasm_digests)
            );
        }
    }

    // RM4.5 R4: the generic write surface of the WASM binding. The surface is bytes: a host
    // command is canonical CBOR in the closed `host-command` grammar (the same bytes the C ABI
    // takes), and the commit and step results list the created identities.

    fn host_step_bytes(command: &Command) -> Vec<u8> {
        collab_history::encode_host_step(command).unwrap()
    }

    fn host_heading(level: i128) -> Command {
        Command::CreateComponent {
            definition: collab_conformance::regenerate::official_pinned_key("core.heading")
                .unwrap(),
            initial_fields: std::collections::BTreeMap::from([(
                "level".to_owned(),
                CanonicalValue::Int(level),
            )]),
            references: std::collections::BTreeMap::new(),
        }
    }

    /// Creates one root text through the host command surface (ADR-0022 decision 2.3, RT1) and
    /// returns the identity that the commit reports, with the commit: a host never chooses a text
    /// identity.
    fn create_root_text(runtime: &mut WasmRuntime) -> (String, WasmCommitResult) {
        let commit = runtime
            .try_transact_host_command(true, &host_step_bytes(&Command::CreateRootText))
            .unwrap();
        assert_eq!(commit.created_count(), 1);
        assert_eq!(
            commit.created_kind_at(0),
            Some(3),
            "created kind 3 is a root text"
        );
        (commit.created_id_hex_at(0).unwrap(), commit)
    }

    /// The root text that the first operation of the first change of `actor_hex` derives: a host
    /// that puts `CreateRootText` first in that change may name it in the same change (rule I4).
    fn first_root_text_hex(actor_hex: &str) -> String {
        collab_history::root_text_id_for_create(
            collab_types::OperationId::new(ActorId::from_hex(actor_hex).unwrap(), 1, 0).unwrap(),
        )
        .unwrap()
        .to_hex()
    }

    /// Commits `[CreateRootText, InsertText { text_id, 0, text }]` as one change through the host
    /// command entry (the insert is left out when `text` is empty).
    fn commit_root_text_with(
        runtime: &mut WasmRuntime,
        text_id: &str,
        text: &str,
    ) -> WasmCommitResult {
        let mut commands = vec![Command::CreateRootText];
        if !text.is_empty() {
            commands.push(Command::InsertText {
                text_id: TextId::from_hex(text_id).unwrap(),
                scalar_index: 0,
                text: text.to_string(),
            });
        }
        let bytes = match commands.as_slice() {
            [single] => host_step_bytes(single),
            many => collab_history::encode_host_transaction(many).unwrap(),
        };
        runtime.try_transact_host_command(true, &bytes).unwrap()
    }

    fn created_of_commit(result: &WasmCommitResult) -> Vec<(u8, String)> {
        (0..result.created_count())
            .map(|index| {
                (
                    result.created_kind_at(index).unwrap(),
                    result.created_id_hex_at(index).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn host_transact_matches_the_typed_surface_and_reports_no_identities_for_text() {
        let mut typed = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        let mut host = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        // Both runtimes share the actor, so the root text creation derives the same identity.
        let (text_id, _) = create_root_text(&mut typed);
        assert_eq!(create_root_text(&mut host).0, text_id);
        let a = typed.insert_text(&text_id, 0, "hello").unwrap();
        let b = host
            .try_transact_host_command(
                true,
                &host_step_bytes(&Command::InsertText {
                    text_id: TextId::from_hex(&text_id).unwrap(),
                    scalar_index: 0,
                    text: "hello".into(),
                }),
            )
            .unwrap();
        assert_eq!(a.change_id_hex(), b.change_id_hex());
        assert_eq!(a.outbound_change(), b.outbound_change());
        assert_eq!(a.patches_bytes(), b.patches_bytes());
        assert_eq!(a.state_hash_hex(), b.state_hash_hex());
        // A change that creates nothing reports an empty definite array.
        assert_eq!(b.created_bytes(), vec![0x80]);
        assert_eq!(b.created_count(), 0);
        assert_eq!(a.created_bytes(), vec![0x80]);
        assert_eq!(b.created_kind_at(0), None);
        assert_eq!(b.created_id_hex_at(0), None);
    }

    #[test]
    fn host_transact_reports_created_identities_in_creation_order() {
        let mut runtime = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        let commit = runtime
            .try_transact_host_command(true, &host_step_bytes(&host_heading(2)))
            .unwrap();
        let created = created_of_commit(&commit);
        let creating =
            collab_types::OperationId::new(ActorId::from_hex(&id_hex(3)).unwrap(), 1, 0).unwrap();
        let component = collab_history::component_id_for_create(creating).unwrap();
        let text = collab_history::owned_text_id_for_create(creating, "text").unwrap();
        assert_eq!(
            created,
            vec![(0, component.to_hex()), (1, text.to_hex())],
            "a component and its owned text, kinds 0 and 1"
        );
        // The bytes are the canonical created-identities list.
        assert_eq!(
            collab_history::decode_created_identities(&commit.created_bytes()).unwrap(),
            vec![
                collab_types::CreatedIdentity::Component(component),
                collab_types::CreatedIdentity::Text(text)
            ]
        );
        // The created text is writable by identity.
        runtime
            .try_transact_host_command(
                true,
                &host_step_bytes(&Command::InsertText {
                    text_id: text,
                    scalar_index: 0,
                    text: "Title".into(),
                }),
            )
            .unwrap();
        assert_eq!(runtime.visible_text(&text.to_hex()).unwrap(), "Title");
    }

    #[test]
    fn host_steps_name_the_identities_of_the_transaction_and_the_commit_lists_them() {
        let mut runtime = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        let tx = runtime.begin_transaction(true).unwrap();
        let step = runtime
            .try_execute_host_command(tx, &host_step_bytes(&host_heading(1)))
            .unwrap();
        assert!(step.patch_count() > 0);
        assert_eq!(step.created_count(), 2);
        assert_eq!(step.created_kind_at(0), Some(0));
        assert_eq!(step.created_kind_at(1), Some(1));
        let component = ComponentId::from_hex(&step.created_id_hex_at(0).unwrap()).unwrap();
        let text = TextId::from_hex(&step.created_id_hex_at(1).unwrap()).unwrap();
        let attach = runtime
            .try_execute_host_command(
                tx,
                &host_step_bytes(&Command::AttachComponent {
                    component_id: component,
                    target: PlacementTarget::ScopeRoot,
                    before: collab_types::BlockRef::Start,
                    after: collab_types::BlockRef::End,
                }),
            )
            .unwrap();
        assert_eq!(attach.created_count(), 0);
        assert_eq!(attach.created_bytes(), vec![0x80]);
        runtime
            .try_execute_host_command(
                tx,
                &host_step_bytes(&Command::InsertText {
                    text_id: text,
                    scalar_index: 0,
                    text: "Hi".into(),
                }),
            )
            .unwrap();
        let commit = runtime.commit_transaction(tx).unwrap();
        assert_eq!(
            created_of_commit(&commit),
            vec![(0, component.to_hex()), (1, text.to_hex())]
        );
        assert_eq!(runtime.visible_text(&text.to_hex()).unwrap(), "Hi");

        // The Rust runtime, driven directly with the same generic commands, produces the same
        // change, the same state, and the same created list.
        let mut reference = DocumentRuntime::new(
            DocumentId::from_hex(&id_hex(1)).unwrap(),
            ScopeId::from_hex(&id_hex(2)).unwrap(),
            ActorId::from_hex(&id_hex(3)).unwrap(),
        );
        let reference_tx = reference
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        collab_runtime::sugar::BlockPlacer::new(&reference)
            .unwrap()
            .place_text_block(
                &mut reference,
                reference_tx,
                collab_runtime::sugar::TextBlockKind::Heading { level: 1 },
                0,
            )
            .unwrap();
        reference
            .execute(
                reference_tx,
                Command::InsertText {
                    text_id: text,
                    scalar_index: 0,
                    text: "Hi".into(),
                },
            )
            .unwrap();
        let reference_commit = reference.commit(reference_tx).unwrap();
        assert_eq!(commit.outbound_change(), reference_commit.outbound_change);
        assert_eq!(
            commit.state_hash_hex(),
            reference_commit.state_hash.to_hex()
        );
    }

    #[test]
    fn a_host_transaction_is_one_atomic_change_and_a_failure_leaves_no_trace() {
        let mut runtime = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        let (text_hex, creation) = create_root_text(&mut runtime);
        let text_id = TextId::from_hex(&text_hex).unwrap();
        let typed_insert = runtime.insert_text(&text_hex, 0, "abc").unwrap();
        let before = runtime.state_hash_hex().unwrap();
        let failing = collab_history::encode_host_transaction(&[
            Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "NO".into(),
            },
            Command::DeleteText {
                text_id,
                start_scalar: 0,
                end_scalar: 99,
            },
        ])
        .unwrap();
        let error = runtime
            .try_transact_host_command(true, &failing)
            .err()
            .unwrap();
        assert_eq!(error.code(), "InvalidRange");
        assert_eq!(runtime.state_hash_hex().unwrap(), before);
        let batch = collab_history::encode_host_transaction(&[
            Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "d".into(),
            },
            Command::SetMark {
                text_id,
                start_scalar: 0,
                end_scalar: 2,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        ])
        .unwrap();
        let commit = runtime.try_transact_host_command(true, &batch).unwrap();
        assert_eq!(runtime.visible_text(&text_hex).unwrap(), "abcd");
        // One change: the next change takes the next sequence number, so applying the three
        // changes of the author (the root text creation, the typed insert, and the batch) to a
        // replica converges.
        let mut replica = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(9)).unwrap();
        replica.apply_change(&creation.outbound_change()).unwrap();
        replica
            .apply_change(&typed_insert.outbound_change())
            .unwrap();
        replica.apply_change(&commit.outbound_change()).unwrap();
        assert_eq!(
            replica.state_hash_hex().unwrap(),
            runtime.state_hash_hex().unwrap()
        );
    }

    #[test]
    fn host_commands_report_the_error_codes_of_the_typed_surface() {
        let mut runtime = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        let good = host_step_bytes(&Command::InsertText {
            text_id: TextId::from_hex(&id_hex(0x11)).unwrap(),
            scalar_index: 0,
            text: "x".into(),
        });
        let code = |result: Result<WasmCommitResult, CollabError>| result.err().unwrap().code();
        assert_eq!(code(runtime.try_transact_host_command(true, &[])), "Codec");
        let mut trailing = good.clone();
        trailing.push(0);
        assert_eq!(
            code(runtime.try_transact_host_command(true, &trailing)),
            "Codec"
        );
        // The step tags end at 18, so the first unknown tag is 19.
        let mut unknown_tag = good.clone();
        unknown_tag[1] = 0x13;
        assert_eq!(
            code(runtime.try_transact_host_command(true, &unknown_tag)),
            "Structural"
        );
        assert_eq!(
            code(runtime.try_transact_host_command(true, &vec![0u8; 1024 * 1024 + 1])),
            "LimitExceeded"
        );
        let out_of_range = host_step_bytes(&Command::DeleteText {
            text_id: TextId::from_hex(&id_hex(0x11)).unwrap(),
            start_scalar: 0,
            end_scalar: 9,
        });
        assert_eq!(
            code(runtime.try_transact_host_command(true, &out_of_range)),
            "InvalidRange"
        );
        // A step: a batch is not a step; an unknown handle is an unknown transaction.
        let tx = runtime.begin_transaction(true).unwrap();
        let batch = collab_history::encode_host_transaction(&[Command::InsertText {
            text_id: TextId::from_hex(&id_hex(0x11)).unwrap(),
            scalar_index: 0,
            text: "x".into(),
        }])
        .unwrap();
        assert_eq!(
            runtime
                .try_execute_host_command(tx, &batch)
                .err()
                .unwrap()
                .code(),
            "Structural"
        );
        assert_eq!(
            runtime
                .try_execute_host_command(tx + 100, &good)
                .err()
                .unwrap()
                .code(),
            "UnknownTransaction"
        );
        runtime.abort_transaction(tx).unwrap();
    }

    #[test]
    fn the_state_profile_accessor_returns_the_executed_set() {
        let runtime = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        let expected: Vec<String> = collab_snapshot::kernel::STATE_PROFILE_IDS
            .iter()
            .map(|id| (*id).to_owned())
            .collect();
        assert_eq!(runtime.state_profiles(), expected);
        let mut sorted = expected.clone();
        sorted.sort();
        assert_eq!(expected, sorted);
    }

    /// The bytes of one `[hash, type_id, schema_version]` entry of a `registry-keys` list.
    fn registry_key_entry(hash: &[u8; 32], type_id: &str, schema_version: u8) -> Vec<u8> {
        let mut entry = vec![0x83, 0x58, 0x20];
        entry.extend_from_slice(hash);
        assert!(type_id.len() < 24);
        entry.push(0x60 | type_id.len() as u8);
        entry.extend_from_slice(type_id.as_bytes());
        entry.push(schema_version);
        entry
    }

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn registry_keys_accessor_returns_the_effective_registry() {
        // S4: the accessor equals the encoding of the shared registry encoder, lists the
        // official keys, and lists a definition that a host appended.
        let mut runtime = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        let official = collab_snapshot::kernel::ComponentRegistry::official();
        let keys = runtime.try_registry_keys().unwrap();
        assert_eq!(keys, official.keys_cbor().unwrap());
        for type_id in [
            "core.paragraph",
            "core.heading",
            "core.dataset",
            "core.table-view",
            "core.chart-view",
        ] {
            let pinned = collab_conformance::regenerate::official_pinned_key(type_id).unwrap();
            assert!(
                contains_bytes(
                    &keys,
                    &registry_key_entry(&pinned.definition_hash, type_id, 1)
                ),
                "{type_id} is listed with the hash that the reference pins"
            );
        }

        let mut manifest = official
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.dataset".into(),
                schema_version: 1,
            })
            .unwrap()
            .manifest()
            .unwrap();
        let CanonicalValue::Map(entries) = &mut manifest else {
            panic!("a manifest is a map")
        };
        for (key, value) in entries.iter_mut() {
            if key == &CanonicalValue::Text("type_id".into()) {
                *value = CanonicalValue::Text("example.appended".into());
            }
        }
        let appended_hash =
            collab_snapshot::kernel::ComponentDefinition::from_manifest(manifest.clone())
                .unwrap()
                .hash();
        runtime
            .try_transact_host_command(
                true,
                &host_step_bytes(&Command::AppendRegistryDefinitions {
                    definitions: vec![manifest],
                }),
            )
            .unwrap();
        let after = runtime.try_registry_keys().unwrap();
        assert!(contains_bytes(
            &after,
            &registry_key_entry(&appended_hash, "example.appended", 1)
        ));
        assert_eq!(
            after,
            runtime.runtime.component_registry().keys_cbor().unwrap()
        );
    }

    /// RM4.5 F2 item 3: the WASM binding reports the layout record of the native ABI generation it
    /// belongs to, so a connector can tell a generated package of another generation. The WASM
    /// surface passes bytes and has no struct layout of its own; the record equals the struct sizes
    /// of schemas/native-abi-v1.json, which collab-ffi asserts against its real structs.
    #[test]
    fn abi_layout_matches_the_native_abi_manifest() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../../schemas/native-abi-v1.json")).unwrap();
        let size_of_struct = |name: &str| -> u32 {
            manifest["structs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"] == name)
                .unwrap_or_else(|| panic!("the manifest lists {name}"))["size"]
                .as_u64()
                .unwrap() as u32
        };
        let layout = WasmAbiLayout::current();
        assert_eq!(layout.command_size(), size_of_struct("ArcaCommand"));
        assert_eq!(
            layout.commit_result_size(),
            size_of_struct("ArcaCommitResult")
        );
        assert_eq!(layout.major(), 1);
        assert_eq!(layout.minor(), 2);
    }

    /// RM7a: the WASM binding mirrors native-abi 1.2 session undo/redo (`canUndo`, `canRedo`,
    /// `closeUndoGroup`, `undo`, `redo`) against a reference `DocumentRuntime` running the same
    /// session: insertion, deletion, and mark entries undo and redo to identical change ids,
    /// state hashes, and outbound bytes, and an empty stack returns `None`.
    #[test]
    fn rm7a_wasm_session_undo_redo_matches_the_reference_runtime() {
        let zero = "00".repeat(16);
        let actor_hex = "0000000000000000000000000000000a";
        let actor_core = ActorId::from_hex(actor_hex).unwrap();
        let text_core = collab_history::root_text_id_for_create(
            collab_types::OperationId::new(actor_core, 1, 0).unwrap(),
        )
        .unwrap();
        let text = text_core.to_hex();
        let mut runtime = WasmRuntime::try_new(&zero, &zero, actor_hex).unwrap();
        let mut reference =
            DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_core);

        fn check(result: Option<WasmCommitResult>, expected: Option<collab_runtime::CommitResult>) {
            match (result, expected) {
                (None, None) => {}
                (Some(result), Some(expected)) => {
                    assert_eq!(result.change_id_hex(), expected.change_id.to_hex());
                    assert_eq!(result.state_hash_hex(), expected.state_hash.to_hex());
                    assert_eq!(result.outbound_change(), expected.outbound_change);
                }
                (result, expected) => panic!(
                    "wasm performed {} but the reference performed {}",
                    result.is_some(),
                    expected.is_some()
                ),
            }
        }

        assert!(!runtime.can_undo());
        assert!(!runtime.can_redo());
        check(runtime.try_undo().unwrap(), reference.undo().unwrap());
        check(runtime.try_redo().unwrap(), reference.redo().unwrap());

        commit_root_text_with(&mut runtime, &text, "hello");
        reference
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::CreateRootText,
                    Command::InsertText {
                        text_id: text_core,
                        scalar_index: 0,
                        text: "hello".into(),
                    },
                ],
            )
            .unwrap();
        runtime.close_undo_group();
        reference.close_undo_group();
        runtime.try_insert_text(&text, 5, " world").unwrap();
        reference
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: text_core,
                    scalar_index: 5,
                    text: " world".into(),
                }],
            )
            .unwrap();
        runtime.close_undo_group();
        reference.close_undo_group();
        runtime.try_delete_text(&text, 0, 6).unwrap();
        reference
            .transact(
                TransactionMetadata::default(),
                &[Command::DeleteText {
                    text_id: text_core,
                    start_scalar: 0,
                    end_scalar: 6,
                }],
            )
            .unwrap();
        runtime.close_undo_group();
        reference.close_undo_group();
        runtime
            .try_set_mark_bool(&text, 0, 5, "core.bold", true, "expanding")
            .unwrap();
        reference
            .transact(
                TransactionMetadata::default(),
                &[Command::SetMark {
                    text_id: text_core,
                    start_scalar: 0,
                    end_scalar: 5,
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Expanding,
                }],
            )
            .unwrap();
        assert!(runtime.can_undo());
        assert!(!runtime.can_redo());

        for expected_text in ["world", "hello world", "hello"] {
            check(runtime.try_undo().unwrap(), reference.undo().unwrap());
            assert_eq!(runtime.try_visible_text(&text).unwrap(), expected_text);
            assert!(runtime.can_redo());
        }
        check(runtime.try_undo().unwrap(), reference.undo().unwrap());
        assert!(!runtime.can_undo());
        check(runtime.try_undo().unwrap(), reference.undo().unwrap());
        for expected_text in ["hello", "hello world", "world", "world"] {
            check(runtime.try_redo().unwrap(), reference.redo().unwrap());
            assert_eq!(runtime.try_visible_text(&text).unwrap(), expected_text);
        }
        assert!(!runtime.can_redo());
        check(runtime.try_redo().unwrap(), reference.redo().unwrap());
        assert_eq!(
            runtime.state_hash_hex().unwrap(),
            reference.state_hash().unwrap().to_hex()
        );
    }

    #[test]
    fn rm6c_wasm_abi_v1_1_parity_structured_errors_identity_batch_and_r0_projections() {
        fn cbor_head(out: &mut Vec<u8>, major: u8, len: usize) {
            let prefix = major << 5;
            if len < 24 {
                out.push(prefix | (len as u8));
            } else if len <= 0xff {
                out.push(prefix | 24);
                out.push(len as u8);
            } else if len <= 0xffff {
                out.push(prefix | 25);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(prefix | 26);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
        }
        fn encode_bstr_list(items: &[Vec<u8>]) -> Vec<u8> {
            let mut out = Vec::new();
            cbor_head(&mut out, 4, items.len());
            for item in items {
                cbor_head(&mut out, 2, item.len());
                out.extend_from_slice(item);
            }
            out
        }

        // 1. ABI version, checkAbiVersion, and abiCapabilities parity with collab-ffi v1.2.
        let version = abi_version();
        assert_eq!(version.major(), 1);
        assert_eq!(version.minor(), 2);

        for minimum_minor in 0..=2u16 {
            let checked = try_check_abi_version(1, minimum_minor).unwrap();
            assert_eq!((checked.major(), checked.minor()), (1, 2));
        }

        let err_1_3 = try_check_abi_version(1, 3).unwrap_err();
        assert_eq!(err_1_3.code(), "UnsupportedArtifactVersion");
        assert_eq!(err_1_3.status(), 17);
        assert_eq!(err_1_3.subcode(), 7);
        assert_eq!(err_1_3.primary_value(), (1u64 << 16) | 3);
        assert_eq!(err_1_3.secondary_value(), (1u64 << 16) | 2);

        let err_2_0 = try_check_abi_version(2, 0).unwrap_err();
        assert_eq!(err_2_0.code(), "UnsupportedArtifactVersion");
        assert_eq!(err_2_0.status(), 17);
        assert_eq!(err_2_0.subcode(), 7);
        assert_eq!(err_2_0.primary_value(), 2u64 << 16);
        assert_eq!(err_2_0.secondary_value(), (1u64 << 16) | 2);

        let caps = abi_capabilities();
        assert_eq!(caps.major(), 1);
        assert_eq!(caps.minor(), 2);
        assert_eq!(caps.default_change_body_version(), 2);
        assert_eq!(caps.default_canonical_state_epoch(), 4);
        assert_eq!(caps.default_snapshot_format_version(), 4);
        assert_eq!(caps.default_protocol_version(), 4);
        assert_eq!(caps.patch_format_version(), 1);
        assert_eq!(caps.text_anchor_version(), 1);
        assert_eq!(caps.supported_change_body_mask(), 1 << 1);
        assert_eq!(caps.supported_state_epoch_mask(), 1 << 3);
        assert_eq!(caps.supported_snapshot_version_mask(), 1 << 3);
        assert_eq!(caps.supported_protocol_version_mask(), 1 << 3);
        assert_eq!(caps.capability_flags(), 0x0000_00E5);

        // 2. Structured WasmError detail parity across error classes.
        let hex_err = wasm_error_from_collab(parse_document_id("abc").unwrap_err());
        assert_eq!(hex_err.code(), "InvalidHexLength");
        assert_eq!(hex_err.status(), 2);
        assert_eq!(hex_err.subcode(), 0);
        assert_eq!(hex_err.primary_value(), 3);
        assert_eq!(hex_err.secondary_value(), 32);

        let limit_err = wasm_error_from_collab(CollabError::limit_exceeded(
            LimitKind::CborNestingDepth,
            65,
            64,
        ));
        assert_eq!(limit_err.code(), "LimitExceeded");
        assert_eq!(limit_err.status(), 15);
        assert_eq!(limit_err.subcode(), 2);
        assert_eq!(limit_err.primary_value(), 65);
        assert_eq!(limit_err.secondary_value(), 64);

        // 3. Runtime identity getters on fresh and snapshot-restored runtimes.
        let doc_hex = id_hex(0x21);
        let scope_hex = id_hex(0x22);
        let actor_a = id_hex(0x23);
        let actor_b = id_hex(0x24);
        let mut rt_a = WasmRuntime::try_new(&doc_hex, &scope_hex, &actor_a).unwrap();
        assert_eq!(rt_a.document_id_hex(), doc_hex);
        assert_eq!(rt_a.scope_id_hex(), scope_hex);
        assert_eq!(rt_a.actor_id_hex(), actor_a);

        let (text_id, c_root) = create_root_text(&mut rt_a);
        let c_ins = rt_a.try_insert_text(&text_id, 0, "Link text").unwrap();

        let snap_bytes = rt_a.try_snapshot().unwrap().snapshot_blob_bytes();
        let mut rt_b = WasmRuntime::try_from_snapshot(&snap_bytes, &actor_b).unwrap();
        assert_eq!(rt_b.document_id_hex(), doc_hex);
        assert_eq!(rt_b.scope_id_hex(), scope_hex);
        assert_eq!(rt_b.actor_id_hex(), actor_b);

        // 4. Arbitrary canonical CBOR setMark (`core.link` map value: {"target": "_blank", "url": "https://example.com"}).
        // Canonical CBOR map(2): "url" (3 bytes: 0x63 75 72 6c) comes BEFORE "target" (6 bytes: 0x66 74 61 72 67 65 74)!
        let mut link_map_cbor = vec![0xa2];
        link_map_cbor.push(0x63);
        link_map_cbor.extend_from_slice(b"url");
        let url_bytes = b"https://example.com";
        link_map_cbor.push(0x60 | (url_bytes.len() as u8));
        link_map_cbor.extend_from_slice(url_bytes);
        link_map_cbor.push(0x66);
        link_map_cbor.extend_from_slice(b"target");
        link_map_cbor.push(0x66);
        link_map_cbor.extend_from_slice(b"_blank");

        let c_mark = rt_a
            .try_set_mark(&text_id, 0, 4, "core.link", &link_map_cbor, "Fixed")
            .unwrap();
        assert_eq!(c_mark.patch_count(), 1);
        assert_eq!(c_mark.patch_at(0).unwrap().kind(), "MarksChanged");

        // Non-canonical CBOR in setMark is rejected with Codec (status 19).
        let bad_cbor_err = wasm_error_from_collab(
            rt_a.try_set_mark(&text_id, 0, 4, "core.bold", &[0x18, 0x01], "Fixed")
                .unwrap_err(),
        );
        assert_eq!(bad_cbor_err.code(), "Codec");
        assert_eq!(bad_cbor_err.status(), 19);

        // 5. Batched applyChanges with atomic rollback on invalid later change.
        let mut replica = WasmRuntime::try_new(&doc_hex, &scope_hex, &id_hex(0x25)).unwrap();
        let before_hash = replica.try_state_hash_hex().unwrap();
        let bad_batch = encode_bstr_list(&[
            c_root.outbound_change(),
            c_ins.outbound_change(),
            vec![0xff, 0x00, 0x01],
        ]);
        let batch_err = wasm_error_from_collab(replica.try_apply_changes(&bad_batch).unwrap_err());
        assert_eq!(batch_err.code(), "Codec");
        assert_eq!(replica.try_state_hash_hex().unwrap(), before_hash);

        let good_batch = encode_bstr_list(&[
            c_root.outbound_change(),
            c_ins.outbound_change(),
            c_mark.outbound_change(),
        ]);
        let applied = replica.try_apply_changes(&good_batch).unwrap();
        assert_eq!(applied.accepted_changes(), 3);
        assert_eq!(applied.pending_changes(), 0);
        assert_eq!(applied.state_hash_hex(), rt_a.try_state_hash_hex().unwrap());
        assert_eq!(replica.try_visible_text(&text_id).unwrap(), "Link text");

        // 6. R0 projection cursor, projectionSnapshot, transactProjectedHostCommand,
        //    applyChangesProjected, and validatePatchBatch!
        let cursor0 = rt_b.projection_cursor();
        assert_eq!(cursor0.instance_id_hex().len(), 32);
        assert_ne!(cursor0.instance_id_hex(), "00".repeat(16));
        assert_eq!(cursor0.revision(), 0);

        let proj_snap = rt_b.try_projection_snapshot().unwrap();
        assert_eq!(
            proj_snap.cursor().instance_id_hex(),
            cursor0.instance_id_hex()
        );
        assert_eq!(proj_snap.cursor().revision(), 0);
        assert_eq!(
            proj_snap.artifact().kernel_state_hash_hex(),
            rt_b.try_state_hash_hex().unwrap()
        );

        let host_ins = host_step_bytes(&Command::InsertText {
            text_id: TextId::from_hex(&text_id).unwrap(),
            scalar_index: 9,
            text: "!".into(),
        });
        let proj_commit = rt_b
            .try_transact_projected_host_command(
                &cursor0.instance_id_hex(),
                cursor0.revision(),
                true,
                &host_ins,
            )
            .unwrap();
        assert_eq!(rt_b.projection_cursor().revision(), 1);
        assert_eq!(rt_b.try_visible_text(&text_id).unwrap(), "Link text!");

        // Stale revision fails closed with StaleProjectionRevision (status 21, subcode 1).
        let stale_err = wasm_error_from_collab(
            rt_b.try_transact_projected_host_command(
                &cursor0.instance_id_hex(),
                0,
                true,
                &host_ins,
            )
            .unwrap_err(),
        );
        assert_eq!(stale_err.code(), "StaleProjectionRevision");
        assert_eq!(stale_err.status(), 21);
        assert_eq!(stale_err.subcode(), 1);
        assert_eq!(stale_err.primary_value(), 0);
        assert_eq!(stale_err.secondary_value(), 1);

        // Mismatched instance fails closed with ProjectionInstanceMismatch (status 21, subcode 2).
        let wrong_inst_err = wasm_error_from_collab(
            rt_b.try_transact_projected_host_command(&id_hex(0x99), 1, true, &host_ins)
                .unwrap_err(),
        );
        assert_eq!(wrong_inst_err.code(), "ProjectionInstanceMismatch");
        assert_eq!(wrong_inst_err.status(), 21);
        assert_eq!(wrong_inst_err.subcode(), 2);

        // validatePatchBatch classifies Apply, IgnoredOld, and ResyncRequired subcodes 3..=6.
        let batch_bytes = proj_commit.patch_batch_bytes();
        let v_apply =
            try_validate_patch_batch(&cursor0.instance_id_hex(), 0, &batch_bytes).unwrap();
        assert_eq!(v_apply.disposition(), "apply");
        assert_eq!(v_apply.next_cursor().revision(), 1);

        let v_old = try_validate_patch_batch(&cursor0.instance_id_hex(), 1, &batch_bytes).unwrap();
        assert_eq!(v_old.disposition(), "ignored_old");
        assert_eq!(v_old.next_cursor().revision(), 1);

        let diff_inst = wasm_error_from_collab(
            try_validate_patch_batch(&id_hex(0x99), 0, &batch_bytes).unwrap_err(),
        );
        assert_eq!(diff_inst.code(), "ResyncRequired");
        assert_eq!(diff_inst.status(), 21);
        assert_eq!(diff_inst.subcode(), 3);

        // applyChangesProjected on a peer advances projection cursor once for the batch.
        let mut proj_peer = WasmRuntime::try_new(&doc_hex, &scope_hex, &id_hex(0x26)).unwrap();
        let peer_c0 = proj_peer.projection_cursor();
        let proj_applied = proj_peer.try_apply_changes_projected(&good_batch).unwrap();
        assert_eq!(proj_applied.apply().accepted_changes(), 3);
        let peer_v = try_validate_patch_batch(
            &peer_c0.instance_id_hex(),
            peer_c0.revision(),
            &proj_applied.patch_batch_bytes(),
        )
        .unwrap();
        assert_eq!(peer_v.disposition(), "apply");
        assert_eq!(peer_v.next_cursor().revision(), 1);
    }

    #[test]
    fn every_typed_commit_result_carries_its_created_identities() {
        // The typed text commands that remain report an empty created list, and the typed comment
        // command reports the thread that it created.
        let mut runtime = WasmRuntime::new(&id_hex(1), &id_hex(2), &id_hex(3)).unwrap();
        let (text_id, _) = create_root_text(&mut runtime);
        let insert = runtime.insert_text(&text_id, 0, "ab").unwrap();
        assert_eq!(insert.created_bytes(), vec![0x80]);
        let comment = runtime
            .create_text_comment(&text_id, 0, 2, "note", "tester", None)
            .unwrap();
        assert_eq!(
            created_of_commit(&comment)
                .iter()
                .map(|(kind, _)| *kind)
                .collect::<Vec<_>>(),
            vec![2]
        );
    }

    /// The WASM binding as a host surface (failure list item T15): every write goes through
    /// `transactHostCommand` and `executeHostCommand` with canonical CBOR host commands, and the
    /// created identities are read from the result accessors.
    struct WasmSurface;

    fn surface_error(error: CollabError) -> collab_conformance::host_surface::SurfaceError {
        collab_conformance::host_surface::SurfaceError(error.code().to_owned())
    }

    fn surface_commit(
        result: &WasmCommitResult,
    ) -> collab_conformance::host_surface::SurfaceCommit {
        collab_conformance::host_surface::SurfaceCommit {
            change_id_hex: result.change_id_hex(),
            outbound_change: result.outbound_change(),
            patches_cbor: result.patches_bytes(),
            state_hash_hex: result.state_hash_hex(),
            created: collab_history::decode_created_identities(&result.created_bytes()).unwrap(),
        }
    }

    impl collab_conformance::host_surface::HostSurface for WasmSurface {
        type Runtime = WasmRuntime;

        fn new_runtime(&mut self, actor: ActorId) -> WasmRuntime {
            WasmRuntime::try_new(&id_hex(0), &id_hex(0), &actor.to_hex()).unwrap()
        }

        fn restore_runtime(&mut self, snapshot: &[u8], actor: ActorId) -> WasmRuntime {
            WasmRuntime::try_from_snapshot(snapshot, &actor.to_hex()).unwrap()
        }

        fn dispose(&mut self, _runtime: WasmRuntime) {}

        fn transact(
            &mut self,
            runtime: &mut WasmRuntime,
            undoable: bool,
            host_command: &[u8],
        ) -> Result<
            collab_conformance::host_surface::SurfaceCommit,
            collab_conformance::host_surface::SurfaceError,
        > {
            runtime
                .try_transact_host_command(undoable, host_command)
                .map(|result| surface_commit(&result))
                .map_err(surface_error)
        }

        fn begin(
            &mut self,
            runtime: &mut WasmRuntime,
            undoable: bool,
        ) -> Result<u64, collab_conformance::host_surface::SurfaceError> {
            runtime
                .try_begin_transaction(undoable)
                .map_err(surface_error)
        }

        fn execute(
            &mut self,
            runtime: &mut WasmRuntime,
            transaction: u64,
            host_command: &[u8],
        ) -> Result<
            collab_conformance::host_surface::SurfaceStep,
            collab_conformance::host_surface::SurfaceError,
        > {
            runtime
                .try_execute_host_command(transaction, host_command)
                .map(|result| collab_conformance::host_surface::SurfaceStep {
                    patches_cbor: result.patches_bytes(),
                    created: collab_history::decode_created_identities(&result.created_bytes())
                        .unwrap(),
                })
                .map_err(surface_error)
        }

        fn commit(
            &mut self,
            runtime: &mut WasmRuntime,
            transaction: u64,
        ) -> Result<
            collab_conformance::host_surface::SurfaceCommit,
            collab_conformance::host_surface::SurfaceError,
        > {
            runtime
                .try_commit_transaction(transaction)
                .map(|result| surface_commit(&result))
                .map_err(surface_error)
        }

        fn abort(&mut self, runtime: &mut WasmRuntime, transaction: u64) {
            let _ = runtime.try_abort_transaction(transaction);
        }

        fn apply_change(
            &mut self,
            runtime: &mut WasmRuntime,
            change: &[u8],
        ) -> Result<
            collab_conformance::host_surface::SurfaceApply,
            collab_conformance::host_surface::SurfaceError,
        > {
            runtime
                .try_apply_change(change)
                .map(|result| collab_conformance::host_surface::SurfaceApply {
                    accepted_changes: result.accepted_changes(),
                    pending_changes: result.pending_changes(),
                    patches_cbor: result.patches_bytes(),
                    state_hash_hex: result.state_hash_hex(),
                })
                .map_err(surface_error)
        }

        fn undo_change(
            &mut self,
            runtime: &mut WasmRuntime,
            change_id_hex: &str,
        ) -> Result<
            collab_conformance::host_surface::SurfaceCommit,
            collab_conformance::host_surface::SurfaceError,
        > {
            runtime
                .try_undo_change(change_id_hex)
                .map(|result| surface_commit(&result))
                .map_err(surface_error)
        }

        fn visible_text(&mut self, runtime: &mut WasmRuntime, text_id: TextId) -> String {
            runtime.try_visible_text(&text_id.to_hex()).unwrap()
        }

        fn state_hash_hex(&mut self, runtime: &mut WasmRuntime) -> String {
            runtime.try_state_hash_hex().unwrap()
        }

        fn snapshot_blob(&mut self, runtime: &mut WasmRuntime) -> Vec<u8> {
            runtime.try_snapshot().unwrap().snapshot_blob_bytes()
        }

        fn registry_keys(&mut self, runtime: &mut Self::Runtime) -> Vec<u8> {
            runtime.try_registry_keys().expect("registry keys")
        }

        fn anchor_at(
            &mut self,
            runtime: &mut WasmRuntime,
            text_id: TextId,
            scalar_index: usize,
            association: AnchorAssociation,
        ) -> Vec<u8> {
            let association = match association {
                AnchorAssociation::BeforeConcurrent => "BeforeConcurrent",
                AnchorAssociation::AfterConcurrent => "AfterConcurrent",
            };
            runtime
                .try_anchor_at(&text_id.to_hex(), scalar_index, association)
                .unwrap()
        }

        fn resolve_anchor(&mut self, runtime: &mut WasmRuntime, anchor: &[u8]) -> usize {
            runtime.try_resolve_anchor(anchor).unwrap()
        }

        fn text_block_order(&mut self, runtime: &mut WasmRuntime) -> Vec<ComponentId> {
            runtime.runtime.text_block_order().unwrap()
        }
    }

    impl collab_conformance::host_surface::ReadSurface for WasmSurface {
        fn read(
            &mut self,
            runtime: &mut Self::Runtime,
            query: &[u8],
        ) -> Result<Vec<u8>, collab_conformance::host_surface::SurfaceError> {
            runtime.try_read(query).map_err(surface_error)
        }
    }

    #[test]
    fn f1_wasm_generic_surface_drives_every_vector_to_the_reference_digests_and_the_pin() {
        let generic =
            collab_conformance::host_surface::run_generic_conformance_suite(&mut WasmSurface);
        assert_eq!(generic.len(), 29);
        assert_eq!(
            generic,
            collab_conformance::host_surface::run_generic_conformance_suite(
                &mut collab_conformance::host_surface::RustHostSurface
            )
        );
        assert_eq!(
            generic,
            collab_conformance::run_connector_conformance_suite()
        );
        assert_eq!(
            generic,
            collab_conformance::pinned_connector_digests(),
            "the WASM generic surface must equal the frozen pin by value"
        );
    }

    #[test]
    fn c3_wasm_replays_the_host_scenarios_from_their_bytes() {
        assert_eq!(
            collab_conformance::host_surface::replay_host_scenarios(&mut WasmSurface),
            1
        );
    }

    #[test]
    fn step2_wasm_answers_the_recorded_reads_with_the_recorded_bytes() {
        assert_eq!(
            collab_conformance::host_surface::replay_host_scenario_reads(&mut WasmSurface),
            35
        );
    }

    #[test]
    fn rm10c_wasm_seal_seed_successor_and_reapply_plan_offline() {
        fn cbor_head(out: &mut Vec<u8>, major: u8, len: usize) {
            let prefix = major << 5;
            if len < 24 {
                out.push(prefix | (len as u8));
            } else if len <= 0xff {
                out.push(prefix | 24);
                out.push(len as u8);
            } else if len <= 0xffff {
                out.push(prefix | 25);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(prefix | 26);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
        }
        fn encode_bstr_list(items: &[Vec<u8>]) -> Vec<u8> {
            let mut out = Vec::new();
            cbor_head(&mut out, 4, items.len());
            for item in items {
                cbor_head(&mut out, 2, item.len());
                out.extend_from_slice(item);
            }
            out
        }

        let doc1 = id_hex(0x41);
        let scope1 = id_hex(0x42);
        let doc2 = id_hex(0x43);
        let actor1 = id_hex(0x11);
        let actor2 = id_hex(0x12);
        let actor3 = id_hex(0x13);

        let mut rt1 = WasmRuntime::try_new(&doc1, &scope1, &actor1).unwrap();
        assert!(!rt1.is_sealed());
        assert!(rt1.try_seal_info().unwrap().is_none());
        assert!(rt1.try_genesis_predecessor_link().unwrap().is_none());

        let (text1, _) = create_root_text(&mut rt1);
        rt1.try_insert_text(&text1, 0, "Hello world").unwrap();

        let pre_seal_snap = rt1.try_snapshot().unwrap().snapshot_blob_bytes();
        let mut offline_peer = WasmRuntime::try_from_snapshot(&pre_seal_snap, &actor2).unwrap();
        let refused_change = offline_peer
            .try_insert_text(&text1, 5, " brave")
            .unwrap()
            .outbound_change();

        let refused_cmd = host_step_bytes(&Command::InsertText {
            text_id: TextId::from_hex(&text1).unwrap(),
            scalar_index: 11,
            text: "!".into(),
        });

        let seal_bytes = rt1.try_seal(&doc2, &scope1).unwrap();
        assert!(rt1.is_sealed());
        assert_eq!(rt1.try_seal_info().unwrap(), Some(seal_bytes.clone()));
        let decoded_seal = collab_history::decode_seal_link(&seal_bytes).unwrap();
        assert_eq!(decoded_seal.successor_document_id.to_hex(), doc2);
        assert_eq!(decoded_seal.successor_scope_id.to_hex(), scope1);

        // Mutations on sealed runtime fail with DocumentSealed while reads continue working.
        let err = rt1.try_insert_text(&text1, 0, "nope").err().unwrap();
        assert_eq!(err.code(), "DocumentSealed");
        assert_eq!(rt1.try_visible_text(&text1).unwrap(), "Hello world");

        // Seed clean-genesis successor.
        let mut seeded = rt1.try_seed_successor(&doc2, &scope1, &actor1).unwrap();
        assert_eq!(seeded.seed_actor_id_hex().len(), 32);
        assert!(seeded.seed_change_count() >= 1);
        assert!(seeded.seed_change_at(0).is_some());
        let pred = collab_history::decode_predecessor_link(&seeded.predecessor_bytes()).unwrap();
        assert_eq!(pred.predecessor_document_id.to_hex(), doc1);
        assert_eq!(pred.predecessor_scope_id.to_hex(), scope1);

        let mut succ_rt = seeded.try_take_runtime().unwrap();
        let gen_pred = succ_rt
            .try_genesis_predecessor_link()
            .unwrap()
            .expect("genesis predecessor link must exist");
        assert_eq!(gen_pred, seeded.predecessor_bytes());

        let root_texts_cbor = succ_rt
            .try_read(
                &collab_history::encode_read_query(&collab_history::ReadQuery::RootTexts).unwrap(),
            )
            .unwrap();
        assert_eq!(root_texts_cbor.len(), 1 + 1 + 16);
        let new_text_id = TextId::try_from_slice(&root_texts_cbor[2..18])
            .unwrap()
            .to_hex();
        assert_eq!(
            succ_rt.try_visible_text(&new_text_id).unwrap(),
            "Hello world"
        );

        // Concurrent peer prepends "[PEER] " at index 0 in successor BEFORE re-application!
        let mut succ_peer = WasmRuntime::try_from_snapshot(
            &succ_rt.try_snapshot().unwrap().snapshot_blob_bytes(),
            &actor3,
        )
        .unwrap();
        let peer_edit = succ_peer
            .try_insert_text(&new_text_id, 0, "[PEER] ")
            .unwrap();
        succ_rt
            .try_apply_change(&peer_edit.outbound_change())
            .unwrap();
        assert_eq!(
            succ_rt.try_visible_text(&new_text_id).unwrap(),
            "[PEER] Hello world"
        );

        // Compile both refused changes and refused commands into canonical plans.
        let changes_cbor = encode_bstr_list(&[refused_change]);
        let change_plan_bytes = rt1
            .try_plan_refused_changes_reapply(&doc2, &scope1, &changes_cbor)
            .unwrap();

        let cmds_cbor = encode_bstr_list(&[refused_cmd]);
        let cmd_plan_bytes = rt1
            .try_plan_refused_commands_reapply(&doc2, &scope1, &cmds_cbor)
            .unwrap();

        let applied_1 = succ_rt
            .try_apply_reapply_plan(&change_plan_bytes, true, None)
            .unwrap();
        assert_eq!(applied_1.commit_count(), 1);
        let applied_2 = succ_rt
            .try_apply_reapply_plan(&cmd_plan_bytes, true, Some("reapply-grp".into()))
            .unwrap();
        assert_eq!(applied_2.commit_count(), 1);
        assert_eq!(
            succ_rt.try_visible_text(&new_text_id).unwrap(),
            "[PEER] Hello brave world!"
        );
    }

    #[test]
    fn block_kernel_v4_goldens_wasm_verifies_all_54_items() {
        const BLOCK_KERNEL_GOLDENS: &str =
            include_str!("../../../../tests/conformance/vectors/block-kernel-v4-goldens.json");

        fn bytes_to_hex_lower(bytes: &[u8]) -> String {
            let mut out = String::with_capacity(bytes.len() * 2);
            for byte in bytes {
                use std::fmt::Write as _;
                let _ = write!(&mut out, "{byte:02x}");
            }
            out
        }

        fn cbor_head(out: &mut Vec<u8>, major: u8, len: usize) {
            let prefix = major << 5;
            if len < 24 {
                out.push(prefix | (len as u8));
            } else if len <= 0xff {
                out.push(prefix | 24);
                out.push(len as u8);
            } else if len <= 0xffff {
                out.push(prefix | 25);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(prefix | 26);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
        }

        fn encode_bstr_list(items: &[Vec<u8>]) -> Vec<u8> {
            let mut out = Vec::new();
            cbor_head(&mut out, 4, items.len());
            for item in items {
                cbor_head(&mut out, 2, item.len());
                out.extend_from_slice(item);
            }
            out
        }

        fn canonical_value_to_golden_json(value: &CanonicalValue) -> serde_json::Value {
            match value {
                CanonicalValue::Bool(flag) => serde_json::json!({ "bool": flag }),
                CanonicalValue::Int(n) => serde_json::json!({ "int": n }),
                CanonicalValue::Text(s) => serde_json::json!({ "text": s }),
                CanonicalValue::Bytes(b) => serde_json::json!({ "bytes": bytes_to_hex_lower(b) }),
                CanonicalValue::Array(items) => serde_json::json!({
                    "array": items.iter().map(canonical_value_to_golden_json).collect::<Vec<_>>(),
                }),
                CanonicalValue::Map(entries) => {
                    let mut map = serde_json::Map::new();
                    for (k, v) in entries {
                        let CanonicalValue::Text(key) = k else {
                            panic!("expected text map key in mark value");
                        };
                        map.insert(key.clone(), canonical_value_to_golden_json(v));
                    }
                    serde_json::json!({ "map": map })
                }
                CanonicalValue::Null => serde_json::json!("null"),
            }
        }

        fn scalar_to_utf16_offsets(text: &str) -> Vec<usize> {
            let mut offsets = Vec::with_capacity(text.chars().count() + 1);
            let mut utf16 = 0usize;
            offsets.push(0);
            for ch in text.chars() {
                utf16 += ch.len_utf16();
                offsets.push(utf16);
            }
            offsets
        }

        let root: serde_json::Value = serde_json::from_str(BLOCK_KERNEL_GOLDENS).unwrap();
        let cases = root["cases"].as_array().unwrap();
        let rejections = root["rejections"].as_array().unwrap();
        let changes = root["changes"].as_array().unwrap();
        let frames = root["frames"].as_array().unwrap();
        assert_eq!(cases.len(), 16);
        assert_eq!(rejections.len(), 22);
        assert_eq!(changes.len(), 7);
        assert_eq!(frames.len(), 9);
        assert_eq!(
            cases.len() + rejections.len() + changes.len() + frames.len(),
            54
        );

        let actor_restore = id_hex(0x79);

        // 1. All 16 canonical snapshot cases
        for entry in cases {
            let id = entry["id"].as_str().unwrap();
            let blob_bytes =
                collab_conformance::hex_to_bytes(entry["snapshot_blob_hex"].as_str().unwrap());
            let expected_blob_hash = entry["snapshot_blob_hash"].as_str().unwrap();
            let expected_canonical_bytes =
                collab_conformance::hex_to_bytes(entry["canonical_state_hex"].as_str().unwrap());
            let expected_state_hash = entry["kernel_state_hash"].as_str().unwrap();
            let expected_registry_hash = entry["registry_hash"].as_str().unwrap();
            let registry_bytes =
                collab_conformance::hex_to_bytes(entry["registry_hex"].as_str().unwrap());
            let CanonicalValue::Array(reg_arr) =
                decode_canonical_value_cbor(&registry_bytes).unwrap()
            else {
                panic!("case {id}: registry_hex must be array");
            };
            let CanonicalValue::Array(carried_entries) = &reg_arr[1] else {
                panic!("case {id}: registry entries must be array");
            };

            let rt =
                WasmRuntime::try_from_snapshot(&blob_bytes, &actor_restore).unwrap_or_else(|err| {
                    panic!("case {id} failed WasmRuntime::try_from_snapshot: {err:?}")
                });
            assert_eq!(
                rt.try_state_hash_hex().unwrap(),
                expected_state_hash,
                "case {id}"
            );
            assert_eq!(
                rt.official_registry_sha256_hex(),
                expected_registry_hash,
                "case {id}"
            );

            let snap = rt.try_snapshot().unwrap();
            assert_eq!(snap.snapshot_blob_bytes(), blob_bytes, "case {id} blob");
            assert_eq!(
                snap.snapshot_blob_hash_hex(),
                expected_blob_hash,
                "case {id} blob hash"
            );
            assert_eq!(
                snap.canonical_state_bytes(),
                expected_canonical_bytes,
                "case {id} canonical state"
            );
            assert_eq!(
                snap.kernel_state_hash_hex(),
                expected_state_hash,
                "case {id} state hash"
            );

            let eff_query =
                collab_history::encode_read_query(&collab_history::ReadQuery::EffectiveRegistry)
                    .unwrap();
            let eff_bytes = rt.try_read(&eff_query).unwrap();
            let eff_entries = collab_history::decode_effective_registry_view(&eff_bytes).unwrap();
            assert_eq!(eff_entries.len(), 24 + carried_entries.len());
            for carried in carried_entries {
                let CanonicalValue::Array(pair) = carried else {
                    panic!("case {id}: carried entry must be array");
                };
                let CanonicalValue::Bytes(expected_hash) = &pair[0] else {
                    panic!("case {id}: carried hash must be bytes");
                };
                let found = eff_entries
                    .iter()
                    .find(|(h, _)| h.as_slice() == expected_hash.as_slice())
                    .unwrap_or_else(|| panic!("case {id} missing carried definition"));
                assert_eq!(found.1, pair[1], "case {id} carried manifest");
            }

            let root_children_bytes = rt.try_read(&[0x82, 0x02, 0x81, 0x00]).unwrap();
            assert!(!root_children_bytes.is_empty());

            for proj in entry["text_projections"].as_array().unwrap() {
                let text_id_hex = proj["text_id"].as_str().unwrap();
                let text_id = TextId::from_hex(text_id_hex).unwrap();
                let expected_visible = proj["visible_text"].as_str().unwrap();
                let text_query =
                    collab_history::encode_read_query(&collab_history::ReadQuery::Text(text_id))
                        .unwrap();
                let text_view_bytes = rt.try_read(&text_query).unwrap();
                let decoded_view = decode_canonical_value_cbor(&text_view_bytes).unwrap();
                let CanonicalValue::Array(items) = decoded_view else {
                    panic!("case {id}: text-view must be array");
                };
                assert_eq!(items.len(), 4);
                let CanonicalValue::Bytes(view_tid) = &items[0] else {
                    panic!("case {id}: text_id");
                };
                assert_eq!(view_tid.as_slice(), text_id.as_bytes().as_slice());
                let CanonicalValue::Text(actual_visible) = &items[1] else {
                    panic!("case {id}: visible_text");
                };
                assert_eq!(actual_visible, expected_visible, "case {id} visible_text");

                let offsets = scalar_to_utf16_offsets(actual_visible);
                let CanonicalValue::Array(mark_items) = &items[2] else {
                    panic!("case {id}: marks");
                };
                let mut actual_marks = serde_json::Map::new();
                for mark_item in mark_items {
                    let CanonicalValue::Array(m) = mark_item else {
                        panic!("mark tuple")
                    };
                    let CanonicalValue::Text(k) = &m[0] else {
                        panic!("mark key")
                    };
                    let CanonicalValue::Int(s) = m[1] else {
                        panic!("mark start")
                    };
                    let CanonicalValue::Int(e) = m[2] else {
                        panic!("mark end")
                    };
                    let arr = actual_marks
                        .entry(k.clone())
                        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                    arr.as_array_mut().unwrap().push(serde_json::json!([
                        offsets[s as usize],
                        offsets[e as usize],
                        canonical_value_to_golden_json(&m[3]),
                    ]));
                }
                let mut expected_marks = serde_json::Map::new();
                for (k, v) in proj["marks"].as_object().unwrap() {
                    if !v.as_array().unwrap().is_empty() {
                        expected_marks.insert(k.clone(), v.clone());
                    }
                }
                assert_eq!(actual_marks, expected_marks, "case {id} marks");

                let CanonicalValue::Array(inline_items) = &items[3] else {
                    panic!("case {id}: inlines");
                };
                let actual_inlines: Vec<(usize, String)> = inline_items
                    .iter()
                    .map(|inl| {
                        let CanonicalValue::Array(tuple) = inl else {
                            panic!("inline tuple")
                        };
                        let CanonicalValue::Int(idx) = tuple[0] else {
                            panic!("inline idx")
                        };
                        let CanonicalValue::Text(kind) = &tuple[1] else {
                            panic!("inline kind")
                        };
                        (offsets[idx as usize], kind.clone())
                    })
                    .collect();
                let mut expected_inlines: Vec<(usize, String)> = proj["inline_atoms"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|atom| {
                        atom["visible_utf16_index"]
                            .as_u64()
                            .map(|u| (u as usize, atom["kind"].as_str().unwrap().to_string()))
                    })
                    .collect();
                expected_inlines.sort_by_key(|(idx, _)| *idx);
                assert_eq!(actual_inlines, expected_inlines, "case {id} inlines");
            }
        }

        // 2. All 22 invalid v4 snapshot rejections
        for rej in rejections {
            let id = rej["id"].as_str().unwrap();
            let expected_err = rej["error"].as_str().unwrap();
            let blob_bytes =
                collab_conformance::hex_to_bytes(rej["snapshot_blob_hex"].as_str().unwrap());
            let err = match WasmRuntime::try_from_snapshot(&blob_bytes, &actor_restore) {
                Ok(_) => panic!("rejection {id} must fail WasmRuntime::try_from_snapshot"),
                Err(err) => err,
            };
            assert_eq!(err.code(), expected_err, "rejection {id} error code");
            let (status, subcode, _, _) = error_detail_from_collab(&err);
            match expected_err {
                "InvalidComponentPlacement" => {
                    assert_eq!((status, subcode), (24, 8), "rejection {id}")
                }
                "OwnershipConflict" => assert_eq!((status, subcode), (23, 6), "rejection {id}"),
                "UnsupportedComponentVersion" => {
                    assert_eq!((status, subcode), (23, 2), "rejection {id}")
                }
                "UnsupportedStateProfile" => {
                    assert_eq!((status, subcode), (23, 3), "rejection {id}")
                }
                "InvalidComponentDefinition" => {
                    assert_eq!((status, subcode), (23, 4), "rejection {id}")
                }
                "InvalidSnapshot" => {
                    assert_eq!(status, 18, "rejection {id}");
                    assert!(
                        (1..=13).contains(&subcode),
                        "rejection {id} subcode {subcode}"
                    );
                }
                "Structural" => assert_eq!((status, subcode), (20, 0), "rejection {id}"),
                "InvalidRange" => assert_eq!((status, subcode), (8, 0), "rejection {id}"),
                other => panic!("unexpected rejection error class {other} for {id}"),
            }
        }

        // 3. All 7 v2 changes verify change_id and cleanly decode & admit onto a fresh runtime
        let change_doc = id_hex(0x01);
        let change_scope = id_hex(0x02);
        let change_actor = id_hex(0x09);
        for ch in changes {
            let id = ch["id"].as_str().unwrap();
            let expected_change_id = ch["change_id"].as_str().unwrap();
            let cbor = collab_conformance::hex_to_bytes(ch["canonical_cbor_hex"].as_str().unwrap());
            assert_eq!(
                collab_conformance::compute_change_id_hex(&cbor),
                expected_change_id,
                "change {id} change_id"
            );
            let mut rt = WasmRuntime::try_new(&change_doc, &change_scope, &change_actor).unwrap();
            let batch_cbor = encode_bstr_list(&[cbor]);
            let apply = rt
                .try_apply_changes(&batch_cbor)
                .unwrap_or_else(|err| panic!("change {id} failed apply_changes: {err:?}"));
            assert!(
                apply.accepted_changes() + apply.pending_changes() >= 1,
                "change {id} must be accepted or buffered pending"
            );
        }

        // 4. All 9 v4 sync frames decode & re-encode byte-for-byte with expected frame tags
        for frame in frames {
            let id = frame["id"].as_str().unwrap();
            let raw =
                collab_conformance::hex_to_bytes(frame["canonical_cbor_hex"].as_str().unwrap());
            let expected_tag = match id {
                "client-hello-v4" => 1,
                "server-hello-v4" => 2,
                "change-batch-v4" => 5,
                "ack-v4" => 8,
                "registry-mismatch-v4" => 9,
                "presence-v4" => 10,
                "ping-v4" => 11,
                "pong-v4" => 12,
                "close-v4" => 13,
                other => panic!("unexpected golden frame id {other}"),
            };
            let actual_tag = collab_conformance::verify_wire_frame_round_trip(&raw)
                .unwrap_or_else(|err| panic!("frame {id} failed round-trip: {err}"));
            assert_eq!(actual_tag, expected_tag, "frame {id} tag");
        }
    }

    #[test]
    fn m3_seed_agent_entropy_and_snapshot_blob_hash_lanes_mix_projection_entropy() {
        let doc = id_hex(0xa1);
        let scope = id_hex(0xa2);
        let actor = id_hex(0xa3);
        let mut src_a = WasmRuntime::try_new(&doc, &scope, &actor).unwrap();
        let mut src_b = WasmRuntime::try_new(&doc, &scope, &actor).unwrap();
        let create_root = [0x82u8, 0x0f, 0x80];
        let created_a = src_a.try_transact_host_command(true, &create_root).unwrap();
        let created_b = src_b.try_transact_host_command(true, &create_root).unwrap();
        let tid_a = created_a.created[0].1.clone();
        let tid_b = created_b.created[0].1.clone();
        src_a.try_insert_text(&tid_a, 0, "A").unwrap();
        src_b.try_insert_text(&tid_b, 0, "B").unwrap();
        let snap_a = src_a.try_snapshot().unwrap().snapshot_blob_bytes();
        let snap_b = src_b.try_snapshot().unwrap().snapshot_blob_bytes();
        assert_eq!(snap_a.len(), snap_b.len());

        seed_agent_entropy(0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210);
        let restored_a = WasmRuntime::try_from_snapshot(&snap_a, &id_hex(0xa4)).unwrap();
        let restored_b = WasmRuntime::try_from_snapshot(&snap_b, &id_hex(0xa4)).unwrap();
        let inst_a = restored_a.projection_cursor().instance_id_hex();
        let inst_b = restored_b.projection_cursor().instance_id_hex();
        assert_ne!(inst_a, inst_b);
        assert_ne!(&inst_a[..16], &inst_b[..16]);
    }

    #[test]
    fn catalog_parity_v1_goldens_wasm_converges_all_49_families() {
        fn cbor_head(out: &mut Vec<u8>, major: u8, len: usize) {
            let prefix = major << 5;
            if len < 24 {
                out.push(prefix | (len as u8));
            } else if len <= 0xff {
                out.push(prefix | 24);
                out.push(len as u8);
            } else if len <= 0xffff {
                out.push(prefix | 25);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(prefix | 26);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
        }

        fn encode_bstr_list(items: &[&[u8]]) -> Vec<u8> {
            let mut out = Vec::new();
            cbor_head(&mut out, 4, items.len());
            for item in items {
                cbor_head(&mut out, 2, item.len());
                out.extend_from_slice(item);
            }
            out
        }

        let file = collab_conformance::catalog_parity_v1_goldens();
        assert_eq!(file.format_version, 1, "format_version must be 1");
        assert_eq!(file.families.len(), 51, "expected exactly 51 families");
        assert!(
            file.families.windows(2).all(|w| w[0].id < w[1].id),
            "families must be strictly sorted by id"
        );

        let observer = id_hex(0xee);
        let mut total_permutations = 0usize;

        let verify_runtime = |rt: &WasmRuntime,
                              family: &collab_conformance::CatalogParityFamily,
                              ctx: &str| {
            assert_eq!(
                rt.try_state_hash_hex().unwrap(),
                family.kernel_state_hash,
                "{} ({ctx}): kernel_state_hash mismatch",
                family.id
            );
            let snap = rt.try_snapshot().unwrap();
            assert_eq!(
                snap.canonical_state_bytes(),
                family.canonical_state_bytes,
                "{} ({ctx}): canonical_state_bytes mismatch",
                family.id
            );
            assert_eq!(
                snap.snapshot_blob_bytes(),
                family.snapshot_blob_bytes,
                "{} ({ctx}): snapshot_blob_bytes mismatch",
                family.id
            );
            assert_eq!(
                snap.snapshot_blob_hash_hex(),
                family.snapshot_blob_hash,
                "{} ({ctx}): snapshot_blob_hash mismatch",
                family.id
            );
            assert_eq!(
                snap.kernel_state_hash_hex(),
                family.kernel_state_hash,
                "{} ({ctx}): snapshot kernel_state_hash mismatch",
                family.id
            );

            for rd in &family.reads {
                let actual = rt
                    .try_read(&rd.query_cbor_bytes)
                    .unwrap_or_else(|e| panic!("{} ({ctx}) read {}: {e:?}", family.id, rd.id));
                assert_eq!(
                    actual, rd.view_cbor_bytes,
                    "{} ({ctx}) read {} bytes mismatch",
                    family.id, rd.id
                );
            }

            for tp in &family.table_projections {
                let proj = rt
                    .try_table_projection(&tp.component_id.to_hex())
                    .unwrap_or_else(|e| panic!("{} ({ctx}) table_projection: {e:?}", family.id));
                assert_eq!(
                    proj.projection_bytes(),
                    tp.projection_cbor_bytes,
                    "{} ({ctx}) table_projection bytes mismatch",
                    family.id
                );
            }

            for cp in &family.chart_projections {
                let proj = rt
                    .try_chart_projection(&cp.component_id.to_hex())
                    .unwrap_or_else(|e| panic!("{} ({ctx}) chart_projection: {e:?}", family.id));
                assert_eq!(
                    proj.projection_bytes(),
                    cp.projection_cbor_bytes,
                    "{} ({ctx}) chart_projection bytes mismatch",
                    family.id
                );
            }

            for cpe in &family.chart_projection_errors {
                let err = match rt.try_chart_projection(&cpe.component_id.to_hex()) {
                    Ok(_) => panic!("{} ({ctx}) expected chart_projection error", family.id),
                    Err(err) => err,
                };
                let wasm_err = wasm_error_from_collab(err);
                assert_eq!(
                    wasm_err.code(),
                    cpe.expected_error,
                    "{} ({ctx}) chart_projection_error code mismatch",
                    family.id
                );
                assert_eq!(
                    wasm_err.code(),
                    "InvalidRange",
                    "{} ({ctx}) expected InvalidRange",
                    family.id
                );
                assert_eq!(
                    wasm_err.status(),
                    8,
                    "{} ({ctx}) expected ARCA_STATUS_INVALID_RANGE (8)",
                    family.id
                );
                assert_eq!(
                    wasm_err.subcode(),
                    0,
                    "{} ({ctx}) expected subcode 0",
                    family.id
                );
            }
        };

        for family in &file.families {
            assert!(
                matches!(family.changes.len(), 3 | 4),
                "{}: expected 3 or 4 changes, got {}",
                family.id,
                family.changes.len()
            );
            assert!(
                !family.reads.is_empty(),
                "{}: reads must not be empty",
                family.id
            );
            for ch in &family.changes {
                assert_eq!(
                    collab_conformance::compute_change_id_hex(&ch.canonical_cbor_bytes),
                    ch.change_id,
                    "{}/{}: change_id mismatch",
                    family.id,
                    ch.id
                );
            }

            let doc_hex = family.document_id.to_hex();
            let scope_hex = family.scope_id.to_hex();
            let perms = collab_conformance::permutations_of_indices(family.changes.len());
            let mut saw_pending = false;

            for (perm_idx, order) in perms.iter().enumerate() {
                let mut rt = WasmRuntime::try_new(&doc_hex, &scope_hex, &observer).unwrap();
                let mut last_pending = usize::MAX;
                for &idx in order {
                    let ch = &family.changes[idx];
                    let applied = rt
                        .try_apply_change(&ch.canonical_cbor_bytes)
                        .unwrap_or_else(|e| {
                            panic!("{} perm {perm_idx} change {}: {e:?}", family.id, ch.id)
                        });
                    if applied.pending_changes() > 0 {
                        saw_pending = true;
                    }
                    last_pending = applied.pending_changes();
                }
                assert_eq!(
                    last_pending, 0,
                    "{} perm {perm_idx}: pending_changes != 0",
                    family.id
                );
                verify_runtime(&rt, family, &format!("perm-{perm_idx}"));
                total_permutations += 1;
            }
            assert!(
                saw_pending,
                "{}: expected at least one permutation to buffer pending changes",
                family.id
            );

            // Batched apply_changes (forward and reversed)
            for (label, reversed) in [("batch-fwd", false), ("batch-rev", true)] {
                let mut rt = WasmRuntime::try_new(&doc_hex, &scope_hex, &observer).unwrap();
                let batch_slices: Vec<&[u8]> = if reversed {
                    family
                        .changes
                        .iter()
                        .rev()
                        .map(|c| c.canonical_cbor_bytes.as_slice())
                        .collect()
                } else {
                    family
                        .changes
                        .iter()
                        .map(|c| c.canonical_cbor_bytes.as_slice())
                        .collect()
                };
                let batch_cbor = encode_bstr_list(&batch_slices);
                let applied = rt
                    .try_apply_changes(&batch_cbor)
                    .unwrap_or_else(|e| panic!("{} ({label}): {e:?}", family.id));
                assert_eq!(
                    applied.pending_changes(),
                    0,
                    "{} ({label}): pending_changes != 0",
                    family.id
                );
                assert_eq!(
                    applied.state_hash_hex(),
                    family.kernel_state_hash,
                    "{} ({label}): state_hash mismatch",
                    family.id
                );
                verify_runtime(&rt, family, label);
            }

            // Snapshot restore check
            let restored = WasmRuntime::try_from_snapshot(&family.snapshot_blob_bytes, &observer)
                .unwrap_or_else(|e| panic!("{} from_snapshot: {e:?}", family.id));
            verify_runtime(&restored, family, "from_snapshot");
        }

        assert_eq!(
            total_permutations, 648,
            "expected exactly 648 permutations across all 51 families"
        );
    }

    #[test]
    fn scope_policy_authoring_privileges_command_19_and_read_query_9() {
        use collab_history::{
            decode_scope_policy_view, encode_host_step, encode_read_query, ReadQuery,
        };
        use collab_snapshot::kernel::ComponentDefinition;
        use collab_types::{
            CanonicalValue, DefinitionKey, PinnedDefinitionKey, ProtectedAction,
            ProtectedDefinitionRule, ScopePolicyV1, ScopeRootLeading, ScopeRootLeadingEntry,
            ScopeRootPolicy, TextPolicyOverride,
        };
        use std::collections::{BTreeMap, BTreeSet};

        let mut rt = WasmRuntime::try_new(&id_hex(0x51), &id_hex(0x52), &id_hex(0x53)).unwrap();
        assert!(
            !rt.has_structural_privilege(),
            "new WasmRuntime must default to standard (non-structural) privileges"
        );

        let query_bytes = encode_read_query(&ReadQuery::ScopePolicy).unwrap();
        let before_view = rt.try_read(&query_bytes).unwrap();
        assert_eq!(decode_scope_policy_view(&before_view).unwrap(), None);

        let section_key = DefinitionKey::new("com.irrumpe.section", 1);
        let policy = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![section_key.clone()],
                allowed_capabilities: Vec::new(),
                max: Some(64),
                leading: Some(ScopeRootLeading {
                    entries: vec![
                        ScopeRootLeadingEntry {
                            definition: DefinitionKey::new("core.heading", 1),
                            field_equals: BTreeMap::from([(
                                "level".into(),
                                CanonicalValue::Int(1),
                            )]),
                            empty_texts: BTreeSet::new(),
                        },
                        ScopeRootLeadingEntry {
                            definition: DefinitionKey::new("core.paragraph", 1),
                            field_equals: BTreeMap::new(),
                            empty_texts: BTreeSet::from(["text".into()]),
                        },
                    ],
                    max: 4,
                }),
            }),
            protected_definitions: vec![ProtectedDefinitionRule {
                definition: section_key.clone(),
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
            text_policy_overrides: vec![TextPolicyOverride {
                definition: DefinitionKey::new("core.heading", 1),
                field: "text".into(),
                allowed_marks: Some(BTreeSet::from(["core.bold".into()])),
                allowed_inlines: Some(BTreeSet::new()),
            }],
        };

        let set_policy_cmd = encode_host_step(&Command::SetScopePolicy(policy.clone())).unwrap();
        let denied = rt
            .try_transact_host_command(false, &set_policy_cmd)
            .unwrap_err();
        assert!(matches!(denied, CollabError::PermissionDenied { .. }));
        let wasm_err = wasm_error_from_collab(denied);
        assert_eq!(wasm_err.code(), "PermissionDenied");
        assert_eq!(wasm_err.status(), 4);
        assert_eq!(wasm_err.subcode(), 0);
        assert_eq!(wasm_err.primary_value(), 0);
        assert_eq!(wasm_err.secondary_value(), 0);

        // Grant structural privilege and verify host command 19 + read query 9.
        rt.set_authoring_privileges(true);
        assert!(rt.has_structural_privilege());
        rt.try_transact_host_command(false, &set_policy_cmd)
            .unwrap();

        let after_view = rt.try_read(&query_bytes).unwrap();
        let state = decode_scope_policy_view(&after_view)
            .unwrap()
            .expect("scope_policy must be populated after tag 19");
        assert_eq!(state.effective(), Some(&policy));

        // Append protected section manifest and verify creation requires structural privilege.
        let mut manifest_entries = vec![
            (
                CanonicalValue::Text("manifest_format".into()),
                CanonicalValue::Int(1),
            ),
            (
                CanonicalValue::Text("type_id".into()),
                CanonicalValue::Text("com.irrumpe.section".into()),
            ),
            (
                CanonicalValue::Text("schema_version".into()),
                CanonicalValue::Int(1),
            ),
            (
                CanonicalValue::Text("state_profile".into()),
                CanonicalValue::Text("core.generic.v1".into()),
            ),
            (
                CanonicalValue::Text("capabilities".into()),
                CanonicalValue::Array(Vec::new()),
            ),
            (
                CanonicalValue::Text("fields".into()),
                CanonicalValue::Map(vec![(
                    CanonicalValue::Text("section_key".into()),
                    CanonicalValue::Map(vec![
                        (
                            CanonicalValue::Text("kind".into()),
                            CanonicalValue::Text("profile_state".into()),
                        ),
                        (
                            CanonicalValue::Text("required".into()),
                            CanonicalValue::Bool(true),
                        ),
                        (
                            CanonicalValue::Text("immutable".into()),
                            CanonicalValue::Bool(true),
                        ),
                        (
                            CanonicalValue::Text("state_class".into()),
                            CanonicalValue::Text("replicated".into()),
                        ),
                        (
                            CanonicalValue::Text("value_schema".into()),
                            CanonicalValue::Map(vec![
                                (
                                    CanonicalValue::Text("type".into()),
                                    CanonicalValue::Text("text".into()),
                                ),
                                (
                                    CanonicalValue::Text("max_bytes".into()),
                                    CanonicalValue::Int(64),
                                ),
                            ]),
                        ),
                        (
                            CanonicalValue::Text("unique_among_siblings".into()),
                            CanonicalValue::Bool(true),
                        ),
                    ]),
                )]),
            ),
            (
                CanonicalValue::Text("slots".into()),
                CanonicalValue::Map(vec![(
                    CanonicalValue::Text("content".into()),
                    CanonicalValue::Map(vec![
                        (CanonicalValue::Text("max".into()), CanonicalValue::Null),
                        (CanonicalValue::Text("min".into()), CanonicalValue::Int(0)),
                        (
                            CanonicalValue::Text("allowed_definitions".into()),
                            CanonicalValue::Array(Vec::new()),
                        ),
                        (
                            CanonicalValue::Text("allowed_capabilities".into()),
                            CanonicalValue::Array(vec![CanonicalValue::Text(
                                "core.flow-block".into(),
                            )]),
                        ),
                    ]),
                )]),
            ),
            (
                CanonicalValue::Text("commands".into()),
                CanonicalValue::Array(Vec::new()),
            ),
            (
                CanonicalValue::Text("anchors".into()),
                CanonicalValue::Array(Vec::new()),
            ),
            (
                CanonicalValue::Text("migration_policy".into()),
                CanonicalValue::Text("explicit_only".into()),
            ),
        ];
        manifest_entries.sort_by(|(a, _), (b, _)| {
            let (CanonicalValue::Text(ak), CanonicalValue::Text(bk)) = (a, b) else {
                unreachable!()
            };
            ak.len().cmp(&bk.len()).then_with(|| ak.cmp(bk))
        });
        let manifest = CanonicalValue::Map(manifest_entries);
        let def = ComponentDefinition::from_manifest(manifest.clone()).unwrap();
        let section_pin = PinnedDefinitionKey {
            type_id: def.key().type_id.clone(),
            schema_version: def.key().schema_version,
            definition_hash: def.hash(),
        };

        let append_cmd = encode_host_step(&Command::AppendRegistryDefinitions {
            definitions: vec![manifest],
        })
        .unwrap();
        rt.try_transact_host_command(false, &append_cmd).unwrap();

        let create_section_cmd = encode_host_step(&Command::CreateComponent {
            definition: section_pin,
            initial_fields: BTreeMap::from([(
                "section_key".into(),
                CanonicalValue::Text("intro".into()),
            )]),
            references: BTreeMap::new(),
        })
        .unwrap();
        rt.try_transact_host_command(false, &create_section_cmd)
            .unwrap();

        // Dropping structural privilege immediately blocks protected section creation.
        rt.set_authoring_privileges(false);
        assert!(!rt.has_structural_privilege());
        let create_denied = rt
            .try_transact_host_command(false, &create_section_cmd)
            .unwrap_err();
        assert!(matches!(
            create_denied,
            CollabError::PermissionDenied { .. }
        ));
        let create_wasm_err = wasm_error_from_collab(create_denied);
        assert_eq!(create_wasm_err.code(), "PermissionDenied");
        assert_eq!(create_wasm_err.status(), 4);
        assert_eq!(create_wasm_err.subcode(), 0);
    }

    #[test]
    fn item11_deferred_hash_methods_avoid_snapshot_hashing_and_match_eager_parity() {
        fn cbor_head(out: &mut Vec<u8>, major: u8, len: usize) {
            let prefix = major << 5;
            if len < 24 {
                out.push(prefix | (len as u8));
            } else if len <= 0xff {
                out.push(prefix | 24);
                out.push(len as u8);
            } else if len <= 0xffff {
                out.push(prefix | 25);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(prefix | 26);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
        }
        fn encode_bstr_list(items: &[Vec<u8>]) -> Vec<u8> {
            let mut out = Vec::new();
            cbor_head(&mut out, 4, items.len());
            for item in items {
                cbor_head(&mut out, 2, item.len());
                out.extend_from_slice(item);
            }
            out
        }

        let document_id = id_hex(0x41);
        let scope_id = id_hex(0x42);
        let author_id = id_hex(0x43);
        let peer_id = id_hex(0x44);

        let mut eager = WasmRuntime::try_new(&document_id, &scope_id, &author_id).unwrap();
        let mut deferred = WasmRuntime::try_new(&document_id, &scope_id, &author_id).unwrap();
        let mut peer_eager = WasmRuntime::try_new(&document_id, &scope_id, &peer_id).unwrap();
        let mut peer_deferred = WasmRuntime::try_new(&document_id, &scope_id, &peer_id).unwrap();

        // 1. transactHostCommandDeferredHash
        let create_cmd = collab_history::encode_host_step(&Command::CreateRootText).unwrap();
        let eager_create = eager.try_transact_host_command(true, &create_cmd).unwrap();
        let deferred_create = deferred
            .try_transact_host_command_deferred_hash(true, &create_cmd)
            .unwrap();
        assert!(!deferred.runtime.has_cached_snapshot());
        assert_eq!(
            deferred_create.change_id_hex(),
            eager_create.change_id_hex()
        );
        assert_eq!(
            deferred_create.outbound_change(),
            eager_create.outbound_change()
        );
        assert_eq!(
            deferred_create.patches_bytes(),
            eager_create.patches_bytes()
        );
        assert_eq!(
            deferred_create.created_bytes(),
            eager_create.created_bytes()
        );
        assert_eq!(deferred_create.created_count(), 1);
        assert_eq!(deferred_create.created_kind_at(0), Some(3));
        let text_id = deferred_create.created_id_hex_at(0).unwrap();
        assert_eq!(
            deferred.try_state_hash_hex().unwrap(),
            eager_create.state_hash_hex()
        );

        // 2. commitTransactionDeferredHash
        eager.close_undo_group();
        deferred.close_undo_group();
        let tx_eager = eager.try_begin_transaction(true).unwrap();
        let tx_deferred = deferred.try_begin_transaction(true).unwrap();
        let ins_cmd = WasmCommand::try_insert_text(&text_id, 0, "hello").unwrap();
        eager.try_execute_command(tx_eager, &ins_cmd).unwrap();
        deferred.try_execute_command(tx_deferred, &ins_cmd).unwrap();
        let eager_tx = eager.try_commit_transaction(tx_eager).unwrap();
        let deferred_tx = deferred
            .try_commit_transaction_deferred_hash(tx_deferred)
            .unwrap();
        assert!(!deferred.runtime.has_cached_snapshot());
        assert_eq!(deferred_tx.change_id_hex(), eager_tx.change_id_hex());
        assert_eq!(deferred_tx.outbound_change(), eager_tx.outbound_change());
        assert_eq!(deferred_tx.patches_bytes(), eager_tx.patches_bytes());
        assert_eq!(
            deferred.try_state_hash_hex().unwrap(),
            eager_tx.state_hash_hex()
        );

        // 3. transactDeferredHash
        eager.close_undo_group();
        deferred.close_undo_group();
        let mut batch = WasmCommandBatch::new();
        batch.push(&WasmCommand::try_insert_text(&text_id, 5, " world").unwrap());
        let eager_batch = eager.try_transact(true, &batch).unwrap();
        let deferred_batch = deferred.try_transact_deferred_hash(true, &batch).unwrap();
        assert!(!deferred.runtime.has_cached_snapshot());
        assert_eq!(deferred_batch.change_id_hex(), eager_batch.change_id_hex());
        assert_eq!(
            deferred_batch.outbound_change(),
            eager_batch.outbound_change()
        );
        assert_eq!(deferred_batch.patches_bytes(), eager_batch.patches_bytes());
        assert_eq!(
            deferred.try_state_hash_hex().unwrap(),
            eager_batch.state_hash_hex()
        );

        // 4. undoDeferredHash and redoDeferredHash
        let eager_undo = eager.try_undo().unwrap().unwrap();
        let deferred_undo = deferred.try_undo_deferred_hash().unwrap().unwrap();
        assert!(!deferred.runtime.has_cached_snapshot());
        assert_eq!(deferred_undo.change_id_hex(), eager_undo.change_id_hex());
        assert_eq!(
            deferred_undo.outbound_change(),
            eager_undo.outbound_change()
        );
        assert_eq!(deferred_undo.patches_bytes(), eager_undo.patches_bytes());
        assert_eq!(
            deferred.try_state_hash_hex().unwrap(),
            eager_undo.state_hash_hex()
        );

        let eager_redo = eager.try_redo().unwrap().unwrap();
        let deferred_redo = deferred.try_redo_deferred_hash().unwrap().unwrap();
        assert!(!deferred.runtime.has_cached_snapshot());
        assert_eq!(deferred_redo.change_id_hex(), eager_redo.change_id_hex());
        assert_eq!(
            deferred_redo.outbound_change(),
            eager_redo.outbound_change()
        );
        assert_eq!(deferred_redo.patches_bytes(), eager_redo.patches_bytes());
        assert_eq!(
            deferred.try_state_hash_hex().unwrap(),
            eager_redo.state_hash_hex()
        );

        // 5. undoChangeDeferredHash
        let target_change_id = deferred_redo.change_id_hex();
        let eager_uc = eager.try_undo_change(&target_change_id).unwrap();
        let deferred_uc = deferred
            .try_undo_change_deferred_hash(&target_change_id)
            .unwrap();
        assert!(!deferred.runtime.has_cached_snapshot());
        assert_eq!(deferred_uc.change_id_hex(), eager_uc.change_id_hex());
        assert_eq!(deferred_uc.outbound_change(), eager_uc.outbound_change());
        assert_eq!(deferred_uc.patches_bytes(), eager_uc.patches_bytes());
        assert_eq!(
            deferred.try_state_hash_hex().unwrap(),
            eager_uc.state_hash_hex()
        );

        // 6. transactProjectedHostCommandDeferredHash
        let text_id_typed = parse_text_id(&text_id).unwrap();
        let proj_cmd = collab_history::encode_host_step(&Command::InsertText {
            text_id: text_id_typed,
            scalar_index: 5,
            text: "!".into(),
        })
        .unwrap();
        let eager_cursor = eager.projection_cursor();
        let deferred_cursor = deferred.projection_cursor();
        assert_eq!(eager_cursor.revision(), deferred_cursor.revision());
        let eager_proj = eager
            .try_transact_projected_host_command(
                &eager_cursor.instance_id_hex(),
                eager_cursor.revision(),
                true,
                &proj_cmd,
            )
            .unwrap();
        let deferred_proj = deferred
            .try_transact_projected_host_command_deferred_hash(
                &deferred_cursor.instance_id_hex(),
                deferred_cursor.revision(),
                true,
                &proj_cmd,
            )
            .unwrap();
        assert!(!deferred.runtime.has_cached_snapshot());
        assert_eq!(
            deferred_proj.commit().change_id_hex(),
            eager_proj.commit().change_id_hex()
        );
        assert_eq!(
            deferred_proj.commit().outbound_change(),
            eager_proj.commit().outbound_change()
        );
        assert_eq!(
            deferred_proj.commit().patches_bytes(),
            eager_proj.commit().patches_bytes()
        );
        assert_eq!(
            deferred_proj.commit().created_bytes(),
            eager_proj.commit().created_bytes()
        );
        let validated = try_validate_patch_batch(
            &deferred_cursor.instance_id_hex(),
            deferred_cursor.revision(),
            &deferred_proj.patch_batch_bytes(),
        )
        .unwrap();
        assert_eq!(validated.disposition(), "apply");
        assert_eq!(
            validated.next_revision(),
            deferred.projection_cursor().revision()
        );
        assert_eq!(
            deferred.try_state_hash_hex().unwrap(),
            eager_proj.commit().state_hash_hex()
        );

        // 7. applyChangeDeferredHash, applyChangesDeferredHash, and applyChangesProjectedDeferredHash
        let eager_apply1 = peer_eager
            .try_apply_change(&deferred_create.outbound_change())
            .unwrap();
        let deferred_apply1 = peer_deferred
            .try_apply_change_deferred_hash(&deferred_create.outbound_change())
            .unwrap();
        assert!(!peer_deferred.runtime.has_cached_snapshot());
        assert_eq!(
            deferred_apply1.accepted_changes(),
            eager_apply1.accepted_changes()
        );
        assert_eq!(
            deferred_apply1.pending_changes(),
            eager_apply1.pending_changes()
        );
        assert_eq!(
            deferred_apply1.patches_bytes(),
            eager_apply1.patches_bytes()
        );
        assert_eq!(
            peer_deferred.try_state_hash_hex().unwrap(),
            eager_apply1.state_hash_hex()
        );

        let mid_batch = encode_bstr_list(&[
            deferred_tx.outbound_change(),
            deferred_batch.outbound_change(),
            deferred_undo.outbound_change(),
        ]);
        let eager_apply_batch = peer_eager.try_apply_changes(&mid_batch).unwrap();
        let deferred_apply_batch = peer_deferred
            .try_apply_changes_deferred_hash(&mid_batch)
            .unwrap();
        assert!(!peer_deferred.runtime.has_cached_snapshot());
        assert_eq!(
            deferred_apply_batch.accepted_changes(),
            eager_apply_batch.accepted_changes()
        );
        assert_eq!(
            deferred_apply_batch.pending_changes(),
            eager_apply_batch.pending_changes()
        );
        assert_eq!(
            deferred_apply_batch.patches_bytes(),
            eager_apply_batch.patches_bytes()
        );
        assert_eq!(
            peer_deferred.try_state_hash_hex().unwrap(),
            eager_apply_batch.state_hash_hex()
        );

        let tail_batch = encode_bstr_list(&[
            deferred_redo.outbound_change(),
            deferred_uc.outbound_change(),
            deferred_proj.commit().outbound_change(),
        ]);
        let peer_cursor_before = peer_deferred.projection_cursor();
        let eager_apply_proj = peer_eager.try_apply_changes_projected(&tail_batch).unwrap();
        let deferred_apply_proj = peer_deferred
            .try_apply_changes_projected_deferred_hash(&tail_batch)
            .unwrap();
        assert!(!peer_deferred.runtime.has_cached_snapshot());
        assert_eq!(
            deferred_apply_proj.apply().accepted_changes(),
            eager_apply_proj.apply().accepted_changes()
        );
        assert_eq!(
            deferred_apply_proj.apply().pending_changes(),
            eager_apply_proj.apply().pending_changes()
        );
        assert_eq!(
            deferred_apply_proj.apply().patches_bytes(),
            eager_apply_proj.apply().patches_bytes()
        );
        let peer_validated = try_validate_patch_batch(
            &peer_cursor_before.instance_id_hex(),
            peer_cursor_before.revision(),
            &deferred_apply_proj.patch_batch_bytes(),
        )
        .unwrap();
        assert_eq!(peer_validated.disposition(), "apply");
        assert_eq!(
            peer_validated.next_revision(),
            peer_deferred.projection_cursor().revision()
        );
        assert_eq!(
            peer_deferred.try_state_hash_hex().unwrap(),
            deferred.try_state_hash_hex().unwrap()
        );
        assert_eq!(
            peer_deferred.try_state_hash_hex().unwrap(),
            eager_apply_proj.apply().state_hash_hex()
        );
        assert_eq!(peer_deferred.try_visible_text(&text_id).unwrap(), "hello!");
    }

    #[test]
    fn adr0029_subcode_parity_conditional_commands_undo_marks_chunked_budget_and_id_map() {
        use collab_types::BlockRef;
        use std::collections::BTreeMap;

        // 1. Subcode parity for PreconditionFailed / DocumentSealed / UndoMarkEvicted / UndoMarkStale.
        let e_pre = wasm_error_from_collab(CollabError::PreconditionFailed {
            reason: "mismatch".into(),
        });
        assert_eq!((e_pre.status(), e_pre.subcode()), (12, 1));
        let e_seal = wasm_error_from_collab(CollabError::DocumentSealed {
            successor_document_id: DocumentId::from_bytes([1; 16]),
            successor_scope_id: ScopeId::from_bytes([2; 16]),
        });
        assert_eq!((e_seal.status(), e_seal.subcode()), (12, 2));
        let e_evicted = wasm_error_from_collab(CollabError::UndoMarkEvicted);
        assert_eq!((e_evicted.status(), e_evicted.subcode()), (12, 3));
        let e_stale = wasm_error_from_collab(CollabError::UndoMarkStale);
        assert_eq!((e_stale.status(), e_stale.subcode()), (12, 4));

        // 2. Tag-20 conditional host commands (eager + deferred + projected) + SubtreeRead/DocumentRead/ReadBatch.
        let doc = "01010101010101010101010101010101";
        let scope = "02020202020202020202020202020202";
        let actor = "03030303030303030303030303030303";
        let mut rt = WasmRuntime::try_new(doc, scope, actor).unwrap();

        // Create a quote containing a paragraph so tombstoneSubtree + SubtreeRead are exercised!
        let official = collab_snapshot::kernel::ComponentRegistry::official();
        let quote_def = official
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.blockquote".into(),
                schema_version: 1,
            })
            .unwrap();
        let para_def = official
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap();
        let quote_pin = collab_types::PinnedDefinitionKey {
            type_id: "core.blockquote".into(),
            schema_version: 1,
            definition_hash: quote_def.hash(),
        };
        let para_pin = collab_types::PinnedDefinitionKey {
            type_id: "core.paragraph".into(),
            schema_version: 1,
            definition_hash: para_def.hash(),
        };

        let create_quote = collab_history::encode_host_step(&Command::CreateComponent {
            definition: quote_pin,
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .unwrap();
        let cq = rt.try_transact_host_command(true, &create_quote).unwrap();
        let quote_id =
            match collab_history::decode_created_identities(&cq.created_bytes()).unwrap()[0] {
                CreatedIdentity::Component(id) => id,
                _ => panic!(),
            };

        let create_para = collab_history::encode_host_step(&Command::CreateComponent {
            definition: para_pin,
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .unwrap();
        let cp = rt.try_transact_host_command(true, &create_para).unwrap();
        let created_para = collab_history::decode_created_identities(&cp.created_bytes()).unwrap();
        let para_id = match created_para[0] {
            CreatedIdentity::Component(id) => id,
            _ => panic!(),
        };
        let text_id = match created_para[1] {
            CreatedIdentity::Text(id) => id,
            _ => panic!(),
        };

        // Attach quote at ScopeRoot and para inside quote's "content" slot.
        let attach_both = collab_history::encode_host_transaction(&[
            Command::AttachComponent {
                component_id: quote_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
            Command::AttachComponent {
                component_id: para_id,
                target: PlacementTarget::ComponentSlot {
                    parent: quote_id,
                    slot: "content".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        ])
        .unwrap();
        rt.try_transact_host_command(true, &attach_both).unwrap();

        // Tag-20 conditional transaction guarded by StateHashEquals succeeds, then fails when stale!
        let cur_hash = rt.runtime.state_hash().unwrap();
        let cond_cmd = collab_history::encode_host_conditional_transaction(
            &[collab_types::TransactionPrecondition::StateHashEquals(
                cur_hash,
            )],
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "hello".into(),
            }],
        )
        .unwrap();
        rt.try_transact_host_command(true, &cond_cmd).unwrap();
        assert_eq!(rt.try_visible_text(&text_id.to_hex()).unwrap(), "hello");
        assert!(matches!(
            rt.try_transact_host_command_deferred_hash(true, &cond_cmd),
            Err(CollabError::PreconditionFailed { .. })
        ));

        // Projected conditional transaction also enforces tag-20 preconditions!
        let cursor = rt.projection_cursor();
        let next_hash = rt.runtime.state_hash().unwrap();
        let cond_proj = collab_history::encode_host_conditional_transaction(
            &[collab_types::TransactionPrecondition::StateHashEquals(
                next_hash,
            )],
            &[Command::InsertText {
                text_id,
                scalar_index: 5,
                text: " world".into(),
            }],
        )
        .unwrap();
        let proj_res = rt
            .try_transact_projected_host_command(
                &cursor.instance_id_hex(),
                cursor.revision(),
                true,
                &cond_proj,
            )
            .unwrap();
        assert_eq!(
            proj_res.commit().state_hash_hex(),
            rt.try_state_hash_hex().unwrap()
        );
        assert_eq!(
            rt.try_visible_text(&text_id.to_hex()).unwrap(),
            "hello world"
        );

        // 3. Undo marks (depth, undoToMark, undoToMarkDeferredHash, UndoMarkStale).
        rt.close_undo_group();
        let mark = rt.undo_mark();
        let depth_at_mark = rt.undo_depth();
        for s in ["!", "?"] {
            let cmd = collab_history::encode_host_step(&Command::InsertText {
                text_id,
                scalar_index: rt.runtime.visible_text(text_id).chars().count(),
                text: s.into(),
            })
            .unwrap();
            rt.try_transact_host_command(true, &cmd).unwrap();
            rt.close_undo_group();
        }
        assert_eq!(rt.undo_depth(), depth_at_mark + 2);
        let rolled = rt.try_undo_to_mark(mark).unwrap();
        assert_eq!(rolled.change_count(), 2);
        assert_eq!(rt.undo_depth(), depth_at_mark);
        assert_eq!(rt.redo_depth(), 2);
        assert_eq!(
            rt.try_visible_text(&text_id.to_hex()).unwrap(),
            "hello world"
        );
        assert_eq!(
            rt.try_undo_to_mark(mark + 42).unwrap_err(),
            CollabError::UndoMarkStale
        );

        // Deferred undoToMark variant works cleanly without hashing eagerly!
        let mark2 = rt.undo_mark();
        let add_dot = collab_history::encode_host_step(&Command::InsertText {
            text_id,
            scalar_index: 11,
            text: ".".into(),
        })
        .unwrap();
        rt.try_transact_host_command_deferred_hash(true, &add_dot)
            .unwrap();
        let rolled2 = rt.try_undo_to_mark_deferred_hash(mark2).unwrap();
        assert_eq!(rolled2.change_count(), 1);
        assert!(!rt.runtime.has_cached_snapshot());
        assert_eq!(
            rt.try_visible_text(&text_id.to_hex()).unwrap(),
            "hello world"
        );

        // 4. Budget telemetry (budgetUsage, budgetReport, checkedBudgetReport, budgetReportCbor).
        let usage = rt.budget_usage();
        assert_eq!(usage.live_components(), 2);
        let report = rt.budget_report();
        assert!(report.metric_count() >= 1);
        let checked = rt.try_checked_budget_report().unwrap();
        assert_eq!(checked.metric_count(), report.metric_count());
        let report_cbor = rt.budget_report_cbor();
        let decoded_budget = collab_history::decode_budget_report_view(&report_cbor).unwrap();
        assert_eq!(
            decoded_budget.version,
            collab_history::BUDGET_REPORT_VIEW_VERSION
        );

        // 5. Placement diagnostics + lastErrorMessage + enriched WasmError on refusal!
        let diags = rt.try_placement_diagnostics().unwrap();
        assert_eq!(diags.count(), 0);
        let bad_place = collab_history::encode_host_step(&Command::AttachComponent {
            component_id: para_id,
            target: PlacementTarget::ComponentSlot {
                parent: para_id,
                slot: "invalid_slot".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        })
        .unwrap();
        let place_err = rt.try_transact_host_command(true, &bad_place).unwrap_err();
        let enriched = rt.wasm_error_from_runtime(place_err);
        assert!(rt.last_error_message().is_some());
        assert!(
            enriched.message().contains('='),
            "WasmError.message must include runtime last_error_message, got {:?}",
            enriched.message()
        );

        // 6. SeededSuccessor exposes successorIdMapCbor + successorIdMap, and standalone decodeSuccessorIdMap round-trips!
        let seeded = rt
            .try_seed_successor(
                "04040404040404040404040404040404",
                "05050505050505050505050505050505",
                "06060606060606060606060606060606",
            )
            .unwrap();
        let id_map_cbor = seeded.successor_id_map_cbor();
        assert!(!id_map_cbor.is_empty());
        let id_map = seeded.successor_id_map();
        assert_eq!(id_map.component_count(), 2);
        assert_eq!(id_map.text_count(), 1);
        let standalone = try_decode_successor_id_map(&id_map_cbor).unwrap();
        assert_eq!(standalone, id_map);
        assert!(standalone.map.components.contains_key(&quote_id));
        assert!(standalone.map.components.contains_key(&para_id));
        assert!(standalone.map.texts.contains_key(&text_id));

        // 7. Chunked transaction commit (>4,096 ops -> multiple chunks <= 2,048 ops each with group_id_hex)!
        let big_ops: Vec<Command> = (0..4_500)
            .map(|_| Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "k".into(),
            })
            .collect();
        let big_cbor = collab_history::encode_host_transaction(&big_ops).unwrap();
        let chunked = rt
            .try_transact_host_command_chunked(false, &big_cbor)
            .unwrap();
        assert!(chunked.change_count() >= 3);
        assert_eq!(chunked.group_id_hex().len(), 32);
        assert_eq!(
            rt.try_visible_text(&text_id.to_hex()).unwrap().len(),
            4_500 + "hello world".len()
        );

        // 8. tombstoneSubtree tombstones both child paragraph and parent quote atomically!
        let tomb = rt.try_tombstone_subtree(&quote_id.to_hex(), true).unwrap();
        assert_eq!(tomb.state_hash_hex(), rt.try_state_hash_hex().unwrap());
        assert_eq!(rt.budget_usage().live_components(), 0);
        assert_eq!(rt.budget_usage().tombstoned_components(), 2);
    }

    #[test]
    fn wave3_m2_wasm_runtime_clears_stale_last_error_across_fallible_calls() {
        use collab_types::{BlockRef, Command, PlacementTarget};
        use std::collections::BTreeMap;

        let mut rt = WasmRuntime::try_new(
            "01010101010101010101010101010101",
            "02020202020202020202020202020202",
            "03030303030303030303030303030303",
        )
        .unwrap();
        let official = collab_snapshot::kernel::ComponentRegistry::official();
        let para_def = official
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap();
        let para_pin = collab_types::PinnedDefinitionKey {
            type_id: "core.paragraph".into(),
            schema_version: 1,
            definition_hash: para_def.hash(),
        };
        let create_para = collab_history::encode_host_step(&Command::CreateComponent {
            definition: para_pin,
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .unwrap();
        let created = rt.try_transact_host_command(true, &create_para).unwrap();
        let para_hex = created.created_id_hex_at(0).unwrap();
        let para_id = ComponentId::from_hex(&para_hex).unwrap();

        let bad_place = collab_history::encode_host_step(&Command::AttachComponent {
            component_id: para_id,
            target: PlacementTarget::ComponentSlot {
                parent: para_id,
                slot: "stale_secret_slot".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        })
        .unwrap();

        // 1. Trigger placement refusal -> populates last_error_message with slot & component.
        let place_err = rt.try_transact_host_command(true, &bad_place).unwrap_err();
        let place_wasm = rt.wasm_error_from_runtime(place_err);
        assert!(place_wasm.message().contains("stale_secret_slot"));
        assert!(place_wasm.message().contains(&para_hex));

        // 2. Subsequent malformed CBOR in try_transact_host_command must NOT inherit stale detail.
        let cbor_err = rt
            .try_transact_host_command(true, &[0xff, 0xff])
            .unwrap_err();
        assert!(
            rt.last_error_message().is_none(),
            "stale last_error_message must be cleared before CBOR decode"
        );
        let cbor_wasm = rt.wasm_error_from_runtime(cbor_err);
        assert!(
            !cbor_wasm.message().contains("stale_secret_slot")
                && !cbor_wasm.message().contains(&para_hex),
            "CBOR decode WasmError leaked stale placement detail: {:?}",
            cbor_wasm.message()
        );

        // 3. Subsequent try_abort_transaction(bad_handle) must NOT inherit stale detail or primary_value.
        let _ = rt.try_transact_host_command(true, &bad_place).unwrap_err();
        let abort_err = rt.try_abort_transaction(999_999).unwrap_err();
        assert!(rt.last_error_message().is_none());
        let abort_wasm = rt.wasm_error_from_runtime(abort_err);
        assert!(
            !abort_wasm.message().contains("stale_secret_slot")
                && !abort_wasm.message().contains(&para_hex),
            "abortTransaction WasmError leaked stale placement detail: {:?}",
            abort_wasm.message()
        );
        assert_eq!(abort_wasm.primary_value(), 0);

        // 4. Subsequent try_undo_to_mark(stale) must NOT inherit stale placement detail.
        let _ = rt.try_transact_host_command(true, &bad_place).unwrap_err();
        let mark_err = rt.try_undo_to_mark(999_999).unwrap_err();
        let mark_wasm = rt.wasm_error_from_runtime(mark_err);
        assert!(
            !mark_wasm.message().contains("stale_secret_slot")
                && !mark_wasm.message().contains(&para_hex),
            "undoToMark WasmError leaked stale placement detail: {:?}",
            mark_wasm.message()
        );
    }

    #[test]
    fn wave_b_item1_chunked_commit_above_16384_created_identities_succeeds_and_converges() {
        use collab_types::{BlockRef, Command, PlacementTarget};
        use std::collections::BTreeMap;

        let doc = "11111111111111111111111111111111";
        let scope = "22222222222222222222222222222222";
        let mut rt = WasmRuntime::try_new(doc, scope, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
        let mut replica =
            WasmRuntime::try_new(doc, scope, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").unwrap();

        let official = collab_snapshot::kernel::ComponentRegistry::official();
        let para_def = official
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap();
        let para_pin = collab_types::PinnedDefinitionKey {
            type_id: "core.paragraph".into(),
            schema_version: 1,
            definition_hash: para_def.hash(),
        };
        let create_para = collab_history::encode_host_step(&Command::CreateComponent {
            definition: para_pin.clone(),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .unwrap();

        // Mirrors Irrumpe p1b / p14: 8,200 paragraphs = 16,400 created identities (> 16,384).
        let tx = rt.try_begin_transaction(true).unwrap();
        let mut last: Option<ComponentId> = None;
        for _ in 0..8_200 {
            let step = rt.try_execute_host_command(tx, &create_para).unwrap();
            let comp_hex = step.created_id_hex_at(0).unwrap();
            let comp_id = ComponentId::from_hex(&comp_hex).unwrap();
            let attach = collab_history::encode_host_step(&Command::AttachComponent {
                component_id: comp_id,
                target: PlacementTarget::ScopeRoot,
                before: match last {
                    None => BlockRef::Start,
                    Some(prev) => BlockRef::Component(prev),
                },
                after: BlockRef::End,
            })
            .unwrap();
            rt.try_execute_host_command(tx, &attach).unwrap();
            last = Some(comp_id);
        }

        let committed = rt.try_commit_transaction_chunked(tx).unwrap();
        assert_eq!(committed.created_count(), 16_400);
        assert!(committed.change_count() > 1);
        assert!(rt.can_undo(), "undoable chunked commit must retain canUndo");

        let decoded_created =
            collab_history::decode_created_identities(&committed.created_bytes()).unwrap();
        assert_eq!(decoded_created.len(), 16_400);
        assert_eq!(
            committed.created_kind_at(0),
            Some(0),
            "first created identity is component"
        );
        assert_eq!(
            committed.created_kind_at(1),
            Some(1),
            "second created identity is owned text"
        );

        // Apply all chunked outbound changes to a peer replica and assert bit-for-bit convergence.
        for idx in 0..committed.change_count() {
            let bytes = committed.outbound_change_at(idx).unwrap();
            replica.try_apply_change(&bytes).unwrap();
        }
        assert_eq!(
            rt.try_state_hash_hex().unwrap(),
            replica.try_state_hash_hex().unwrap()
        );

        // A subsequent ordinary write must ship cleanly and converge with zero divergence.
        let followup = rt.try_transact_host_command(true, &create_para).unwrap();
        replica
            .try_apply_change(&followup.outbound_change())
            .unwrap();
        assert_eq!(
            rt.try_state_hash_hex().unwrap(),
            replica.try_state_hash_hex().unwrap()
        );
    }

    #[test]
    fn wave_b_item2_wasm_principal_id_stamped_on_commits_chunked_and_undo_redo() {
        let mut rt = WasmRuntime::try_new(
            "33333333333333333333333333333333",
            "44444444444444444444444444444444",
            "55555555555555555555555555555555",
        )
        .unwrap();
        assert_eq!(rt.principal_id(), None);
        rt.set_principal_id(Some(String::new()));
        assert_eq!(rt.principal_id(), None);
        rt.set_principal_id(Some("user:wasm-alice".into()));
        assert_eq!(rt.principal_id().as_deref(), Some("user:wasm-alice"));

        let create_root =
            collab_history::encode_host_step(&collab_types::Command::CreateRootText).unwrap();
        let c1 = rt.try_transact_host_command(true, &create_root).unwrap();
        let rec1 = collab_history::ChangeRecord::decode(&c1.outbound_change()).unwrap();
        assert_eq!(
            rec1.body().metadata().principal_id,
            Some(MetadataValue::Text("user:wasm-alice".into()))
        );
        let text_id = TextId::from_hex(&c1.created_id_hex_at(0).unwrap()).unwrap();

        let mark_id = rt.undo_mark();
        let tx = rt.try_begin_transaction(true).unwrap();
        let insert_cmd = collab_history::encode_host_step(&collab_types::Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "hello".into(),
        })
        .unwrap();
        rt.try_execute_host_command(tx, &insert_cmd).unwrap();
        let c2 = rt.try_commit_transaction_chunked(tx).unwrap();
        for idx in 0..c2.change_count() {
            let rec =
                collab_history::ChangeRecord::decode(&c2.outbound_change_at(idx).unwrap()).unwrap();
            assert_eq!(
                rec.body().metadata().principal_id,
                Some(MetadataValue::Text("user:wasm-alice".into()))
            );
        }

        let undone = rt.try_undo().unwrap().expect("undo commit");
        let rec_undo = collab_history::ChangeRecord::decode(&undone.outbound_change()).unwrap();
        assert_eq!(
            rec_undo.body().metadata().principal_id,
            Some(MetadataValue::Text("user:wasm-alice".into()))
        );

        let redone = rt.try_redo().unwrap().expect("redo commit");
        let rec_redo = collab_history::ChangeRecord::decode(&redone.outbound_change()).unwrap();
        assert_eq!(
            rec_redo.body().metadata().principal_id,
            Some(MetadataValue::Text("user:wasm-alice".into()))
        );

        let to_mark = rt.try_undo_to_mark(mark_id).unwrap();
        assert!(to_mark.change_count() >= 1);
        for idx in 0..to_mark.change_count() {
            let rec =
                collab_history::ChangeRecord::decode(&to_mark.outbound_change_at(idx).unwrap())
                    .unwrap();
            assert_eq!(
                rec.body().metadata().principal_id,
                Some(MetadataValue::Text("user:wasm-alice".into()))
            );
        }

        rt.set_principal_id(None);
        assert_eq!(rt.principal_id(), None);
    }

    #[test]
    fn wave_c_wasm_tombstone_subtree_chunked_and_exact_budget_report() {
        use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
        use collab_types::{BlockRef, Command, PinnedDefinitionKey, PlacementTarget};
        use std::collections::BTreeMap;

        let mut rt = WasmRuntime::try_new(
            "01010101010101010101010101010101",
            "02020202020202020202020202020202",
            "04040404040404040404040404040404",
        )
        .unwrap();
        // Initialize exact baseline on fresh runtime before authoring edits.
        let init_checked = rt.try_checked_budget_report().unwrap();
        assert!(init_checked.metrics.iter().all(|m| m.exact));
        let official = ComponentRegistry::official();
        let pin = |type_id: &str| {
            let def = official
                .definition(&ComponentDefinitionKey {
                    type_id: type_id.into(),
                    schema_version: 1,
                })
                .unwrap();
            PinnedDefinitionKey {
                type_id: type_id.into(),
                schema_version: 1,
                definition_hash: def.hash(),
            }
        };
        let quote_pin = pin("core.blockquote");
        let para_pin = pin("core.paragraph");

        let q_cmd = collab_history::encode_host_step(&Command::CreateComponent {
            definition: quote_pin,
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .unwrap();
        let q_res = rt.try_transact_host_command(false, &q_cmd).unwrap();
        let quote_hex = q_res.created_id_hex_at(0).unwrap();
        let quote_id = ComponentId::from_hex(&quote_hex).unwrap();

        let attach_q = collab_history::encode_host_step(&Command::AttachComponent {
            component_id: quote_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        })
        .unwrap();
        rt.try_transact_host_command(false, &attach_q).unwrap();

        // Create and attach 10 child paragraphs, then check exact_budget_report and tombstone_subtree_chunked!
        let mut prev: Option<ComponentId> = None;
        for _ in 0..10 {
            let c_cmd = collab_history::encode_host_step(&Command::CreateComponent {
                definition: para_pin.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            })
            .unwrap();
            let c_res = rt
                .try_transact_host_command_deferred_hash(false, &c_cmd)
                .unwrap();
            let cid = ComponentId::from_hex(&c_res.created_id_hex_at(0).unwrap()).unwrap();
            let a_cmd = collab_history::encode_host_step(&Command::AttachComponent {
                component_id: cid,
                target: PlacementTarget::ComponentSlot {
                    parent: quote_id,
                    slot: "content".into(),
                },
                before: prev.map_or(BlockRef::Start, BlockRef::Component),
                after: BlockRef::End,
            })
            .unwrap();
            rt.try_transact_host_command_deferred_hash(false, &a_cmd)
                .unwrap();
            prev = Some(cid);
        }

        // Default checkedBudgetReport stays O(1) (`exact == false` on size metrics below 80%),
        // whereas exactBudgetReport() forces exact measurement (`exact == true` on all 5 metrics).
        let checked = rt.try_checked_budget_report().unwrap();
        assert!(!checked.metrics[3].exact && !checked.metrics[4].exact);

        let exact = rt.try_exact_budget_report().unwrap();
        assert!(exact.metrics.iter().all(|m| m.exact));
        let snap_bytes = rt.try_snapshot().unwrap().snapshot_blob_bytes.len() as u64;
        assert_eq!(exact.metrics[4].used, snap_bytes);

        let tomb = rt.try_tombstone_subtree_chunked(&quote_hex, true).unwrap();
        assert!(tomb.change_count() >= 1);
        assert_eq!(tomb.state_hash_hex(), rt.try_state_hash_hex().unwrap());
        assert_eq!(rt.budget_usage().live_components(), 0);
        assert_eq!(rt.budget_usage().tombstoned_components(), 11);

        // Undo brings all 11 components back, then verify deferred_hash variant too!
        rt.try_undo().unwrap().expect("undo chunked tombstone");
        assert_eq!(rt.budget_usage().live_components(), 11);
        let tomb_def = rt
            .try_tombstone_subtree_chunked_deferred_hash(&quote_hex, false)
            .unwrap();
        assert!(tomb_def.change_count() >= 1);
        assert_eq!(rt.budget_usage().live_components(), 0);
        assert_eq!(rt.budget_usage().tombstoned_components(), 11);
    }

    #[test]
    fn item_15a_15b_15d_wasm_diagnostics_and_1_5mib_execute_host_command() {
        use std::collections::BTreeMap;
        let doc = "15".repeat(16);
        let scp = "16".repeat(16);
        let act = "17".repeat(16);
        let mut rt = WasmRuntime::try_new(&doc, &scp, &act).unwrap();
        rt.set_authoring_privileges(true);

        let cv_map = |entries: Vec<(&str, CanonicalValue)>| {
            CanonicalValue::Map(
                entries
                    .into_iter()
                    .map(|(k, v)| (CanonicalValue::Text(k.into()), v))
                    .collect(),
            )
        };
        let manifest_with = |type_id: &str, fields: CanonicalValue, caps: Vec<&str>| {
            cv_map(vec![
                ("manifest_format", CanonicalValue::Int(1)),
                ("type_id", CanonicalValue::Text(type_id.into())),
                ("schema_version", CanonicalValue::Int(1)),
                (
                    "state_profile",
                    CanonicalValue::Text("core.generic.v1".into()),
                ),
                ("fields", fields),
                ("slots", CanonicalValue::Map(vec![])),
                ("commands", CanonicalValue::Array(vec![])),
                ("anchors", CanonicalValue::Array(vec![])),
                (
                    "capabilities",
                    CanonicalValue::Array(
                        caps.into_iter()
                            .map(|c| CanonicalValue::Text(c.into()))
                            .collect(),
                    ),
                ),
                (
                    "migration_policy",
                    CanonicalValue::Text("explicit_only".into()),
                ),
            ])
        };

        // 15(a): Invalid manifest surfaces exact rule name in WasmError.message with ABI (23, 4).
        let bad_manifest = manifest_with(
            "com.example.wasm-bad",
            cv_map(vec![(
                "title",
                cv_map(vec![
                    ("kind", CanonicalValue::Text("owned_resource".into())),
                    ("state_class", CanonicalValue::Text("replicated".into())),
                    ("required", CanonicalValue::Bool(true)),
                    ("primitive", CanonicalValue::Text("RText".into())),
                    ("text_policy", CanonicalValue::Text("plain".into())),
                    (
                        "allowed_marks",
                        CanonicalValue::Array(vec![CanonicalValue::Text("core.bold".into())]),
                    ),
                ]),
            )]),
            vec!["core.flow-block"],
        );
        let bad_cmd = collab_history::encode_host_step(&Command::AppendRegistryDefinitions {
            definitions: vec![bad_manifest],
        })
        .unwrap();
        let err = rt.try_transact_host_command(false, &bad_cmd).unwrap_err();
        let wasm_err = rt.wasm_error_from_runtime(err);
        assert_eq!(wasm_err.status, 23);
        assert_eq!(wasm_err.subcode, 4);
        assert_eq!(
            wasm_err.message,
            "reason=plain_text_forbids_allowed_marks_or_inlines; type_id=com.example.wasm-bad; field=title;"
        );

        // 15(b): Disallowed mark & inline surface component=, field=, mark=/inline= with ABI (20, 0).
        let restricted = manifest_with(
            "com.example.wasm-restricted",
            cv_map(vec![(
                "caption",
                cv_map(vec![
                    ("kind", CanonicalValue::Text("owned_resource".into())),
                    ("state_class", CanonicalValue::Text("replicated".into())),
                    ("required", CanonicalValue::Bool(true)),
                    ("primitive", CanonicalValue::Text("RText".into())),
                    ("text_policy", CanonicalValue::Text("rich".into())),
                    (
                        "allowed_marks",
                        CanonicalValue::Array(vec![CanonicalValue::Text("core.bold".into())]),
                    ),
                    (
                        "allowed_inlines",
                        CanonicalValue::Array(vec![CanonicalValue::Text("core.mention".into())]),
                    ),
                ]),
            )]),
            vec!["core.flow-block"],
        );
        let def_hash =
            collab_snapshot::kernel::ComponentDefinition::from_manifest(restricted.clone())
                .unwrap()
                .hash();
        let reg_cmd = collab_history::encode_host_step(&Command::AppendRegistryDefinitions {
            definitions: vec![restricted],
        })
        .unwrap();
        rt.try_transact_host_command(false, &reg_cmd).unwrap();
        let create_cmd = collab_history::encode_host_step(&Command::CreateComponent {
            definition: collab_types::PinnedDefinitionKey {
                type_id: "com.example.wasm-restricted".into(),
                schema_version: 1,
                definition_hash: def_hash,
            },
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .unwrap();
        let created = rt.try_transact_host_command(false, &create_cmd).unwrap();
        let comp_hex = created.created_id_hex_at(0).unwrap();
        let text_id = TextId::from_hex(&created.created_id_hex_at(1).unwrap()).unwrap();
        let ins_cmd = collab_history::encode_host_step(&Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "hello".into(),
        })
        .unwrap();
        rt.try_transact_host_command(false, &ins_cmd).unwrap();

        let bad_mark = collab_history::encode_host_step(&Command::SetMark {
            text_id,
            start_scalar: 0,
            end_scalar: 5,
            key: "core.italic".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: collab_types::MarkBoundaryMode::Expanding,
        })
        .unwrap();
        let mark_err = rt.try_transact_host_command(false, &bad_mark).unwrap_err();
        let mark_wasm = rt.wasm_error_from_runtime(mark_err);
        assert_eq!(mark_wasm.status, 20);
        assert_eq!(mark_wasm.subcode, 0);
        assert!(
            mark_wasm.message.contains(&format!(
                "reason=text_policy_violation; component={comp_hex}; field=caption; mark=core.italic;"
            )),
            "unexpected WASM mark error: {}",
            mark_wasm.message
        );

        let bad_inline = collab_history::encode_host_step(&Command::InsertInline {
            text_id,
            scalar_index: 1,
            kind: collab_types::inline_catalog::InlineKind::Date,
            value: cv_map(vec![("value", CanonicalValue::Text("2026-12-06".into()))]),
        })
        .unwrap();
        let inline_err = rt
            .try_transact_host_command(false, &bad_inline)
            .unwrap_err();
        let inline_wasm = rt.wasm_error_from_runtime(inline_err);
        assert_eq!(inline_wasm.status, 20);
        assert_eq!(inline_wasm.subcode, 0);
        assert!(
            inline_wasm.message.contains(&format!(
                "reason=text_policy_violation; component={comp_hex}; field=caption; inline=core.date;"
            )),
            "unexpected WASM inline error: {}",
            inline_wasm.message
        );

        // 15(d): 1.5 MiB InsertText host step via try_execute_host_command + try_commit_transaction_chunked!
        let big_text = "x".repeat(1_572_864);
        let big_step = collab_history::encode_host_step(&Command::InsertText {
            text_id,
            scalar_index: 5,
            text: big_text.clone(),
        })
        .unwrap();
        assert!(big_step.len() > collab_types::MAX_CHANGE_BYTES_V1);
        let tx = rt.try_begin_transaction(false).unwrap();
        rt.try_execute_host_command(tx, &big_step)
            .expect("WASM try_execute_host_command must accept 1.5 MiB step");
        let committed = rt.try_commit_transaction_chunked(tx).unwrap();
        assert!(committed.change_count() >= 2);
        assert_eq!(
            rt.runtime.text_view(text_id).unwrap().visible.len(),
            5 + big_text.len()
        );
    }
}
