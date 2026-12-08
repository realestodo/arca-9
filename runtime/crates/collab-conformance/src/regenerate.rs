//! Deliberate golden regeneration (RM4.4 item G; rebuilt by RM4.5 R2b under planner ruling K1).
//!
//! Nothing in this module asserts against a golden file. The deliberate command is the ignored
//! test `regenerate_vectors_from_reference` (below). Every state, change, frame, and hash that it
//! writes is computed by the reference implementation from a description in code:
//!
//! - the block-kernel cases are explicit change histories (module `histories`), executed through
//!   the reference runtime with fixed actors, explicit sequences, and explicit dependencies;
//! - the binary-v1 snapshots and replays are authored by commands in this module;
//! - the kernel rejections and the contract rejections are mutations of the rebuilt cases, each
//!   checked against the class its test pins;
//! - the frames are built from their scenario constants and the executable profile set.
//!
//! No value is migrated from a pin, and no pinned hash is read back (ADR-0022 decision 2.1: a
//! component or text identity cannot be fabricated, so a state that holds one can only come from
//! the operation that created it). The command writes only when `ARCANINE_REGENERATE_VECTORS=write`
//! is set; after a write it runs `python3 tools/oracle/verify.py` and fails if the oracle fails. It
//! does not roll back.

pub mod catalog_parity;
pub mod differential;
pub mod histories;

use collab_codec::{
    canonical_map, decode_canonical, decode_uvarint, decode_uvarint_u32, encode, encode_uvarint,
    CborValue,
};
use collab_snapshot::kernel::ComponentRegistry;
use collab_snapshot::Snapshot;
use collab_types::identifier_cbor::CborId;
use collab_types::{ActorId, CanonicalValue, DocumentId, ScopeId};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Number of fields of a component envelope before RM4.4 (the epoch-era shape).
pub const LEGACY_ENVELOPE_FIELDS: usize = 10;
/// Index at which RM4.4 inserts the pinned definition hash (ADR-0022 rule R-c).
pub const DEFINITION_HASH_INDEX: usize = 6;

fn map_entry_mut<'a>(
    entries: &'a mut [(CborValue, CborValue)],
    key: &str,
) -> Option<&'a mut CborValue> {
    entries
        .iter_mut()
        .find(|(candidate, _)| matches!(candidate, CborValue::Text(text) if text == key))
        .map(|(_, value)| value)
}

fn hex_string(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_to_bytes(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn text_of(value: &Value, what: &str) -> Result<String, String> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("{what} must be a string"))
}

fn actor_of(text: &str) -> Result<ActorId, String> {
    ActorId::from_hex(text).map_err(|error| format!("actor {text}: {error:?}"))
}

/// The official registry state (`[official, entries, diagnostics]`, ADR-0022 rule R-i) as a CBOR
/// value.
pub fn official_registry_state() -> Result<CborValue, String> {
    let bytes = ComponentRegistry::official()
        .canonical_bytes()
        .map_err(|error| format!("official registry encode: {error:?}"))?;
    decode_canonical(&bytes).map_err(|error| format!("official registry decode: {error:?}"))
}

/// Re-encodes a canonical state that is already in the RM4.4 shape and migrates an epoch-era one.
///
/// The regeneration no longer migrates any state: every state is rebuilt by a history (ruling K1).
/// This function stays as a fixed-point check. A rebuilt state must be returned unchanged, which
/// proves that it needs no migration: its registry is in the `[official, entries, diagnostics]`
/// shape and every envelope carries its pinned definition hash.
pub fn migrate_canonical_state(old_state: &[u8]) -> Result<Vec<u8>, String> {
    let mut state =
        decode_canonical(old_state).map_err(|error| format!("state decode: {error:?}"))?;
    let CborValue::Map(entries) = &mut state else {
        return Err("canonical state must be a map".into());
    };
    let registry = ComponentRegistry::official();
    let pins: BTreeMap<(String, u32), [u8; 32]> = registry
        .definitions()
        .map(|definition| {
            let key = definition.key();
            ((key.type_id.clone(), key.schema_version), definition.hash())
        })
        .collect();
    // A registry in the current shape, [official, entries, diagnostics] (its first element is a
    // byte string), is kept, so the definitions that operation 131 appended survive a second
    // pass. Any other shape is replaced by the official registry state.
    let registry =
        map_entry_mut(entries, "component_registry").ok_or("state lacks component_registry")?;
    let in_current_shape = matches!(
        registry,
        CborValue::Array(items) if matches!(items.first(), Some(CborValue::Bytes(_)))
    );
    if !in_current_shape {
        *registry = official_registry_state()?;
    }
    if let Some(CborValue::Array(components)) = map_entry_mut(entries, "components") {
        for envelope in components.iter_mut() {
            let CborValue::Array(fields) = envelope else {
                return Err("component envelope must be an array".into());
            };
            if fields.len() == LEGACY_ENVELOPE_FIELDS + 1 {
                // Already in the RM4.4 shape: the pin is checked by admission, not rewritten.
                continue;
            }
            if fields.len() != LEGACY_ENVELOPE_FIELDS {
                return Err(format!(
                    "component envelope has {} fields, expected the legacy {LEGACY_ENVELOPE_FIELDS}",
                    fields.len()
                ));
            }
            let type_id = match &fields[2] {
                CborValue::Text(text) => text.clone(),
                _ => return Err("envelope type-id must be text".into()),
            };
            let version = match &fields[3] {
                CborValue::Int(value) => u32::try_from(*value)
                    .map_err(|_| "envelope schema version out of range".to_string())?,
                _ => return Err("envelope schema version must be an integer".into()),
            };
            let hash = pins
                .get(&(type_id.clone(), version))
                .ok_or_else(|| format!("no official definition for {type_id}@{version}"))?;
            fields.insert(DEFINITION_HASH_INDEX, CborValue::Bytes(hash.to_vec()));
        }
    }
    encode(&state).map_err(|error| format!("state encode: {error:?}"))
}

/// Replaces the nested canonical state of a snapshot blob, keeping every other field.
pub fn replace_snapshot_state(old_blob: &[u8], new_state: &[u8]) -> Result<Vec<u8>, String> {
    let mut blob = decode_canonical(old_blob).map_err(|error| format!("blob decode: {error:?}"))?;
    let CborValue::Map(entries) = &mut blob else {
        return Err("snapshot blob must be a map".into());
    };
    *map_entry_mut(entries, "canonical_state").ok_or("blob lacks canonical_state")? =
        CborValue::Bytes(new_state.to_vec());
    encode(&blob).map_err(|error| format!("blob encode: {error:?}"))
}

fn snapshot_state_of(blob: &[u8]) -> Result<Vec<u8>, String> {
    let value = decode_canonical(blob).map_err(|error| format!("blob decode: {error:?}"))?;
    let CborValue::Map(entries) = value else {
        return Err("snapshot blob must be a map".into());
    };
    entries
        .into_iter()
        .find_map(|(key, value)| match (key, value) {
            (CborValue::Text(name), CborValue::Bytes(state)) if name == "canonical_state" => {
                Some(state)
            }
            _ => None,
        })
        .ok_or_else(|| "blob lacks canonical_state bytes".to_string())
}

/// Applies `edit` to the entries of the canonical state nested in a snapshot blob and returns the
/// blob with the edited state. The blob is not admitted here.
fn edit_state(
    blob: &[u8],
    edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    let mut state = decode_canonical(&snapshot_state_of(blob)?)
        .map_err(|error| format!("state decode: {error:?}"))?;
    let CborValue::Map(entries) = &mut state else {
        return Err("canonical state must be a map".into());
    };
    edit(entries)?;
    replace_snapshot_state(
        blob,
        &encode(&state).map_err(|error| format!("state encode: {error:?}"))?,
    )
}

// ---------------------------------------------------------------------------------------------
// Frames (ADR-0022 decision 7, SPEC-007)

fn cbor_text(value: &str) -> CborValue {
    CborValue::Text(value.into())
}

fn cbor_ints(values: &[i128]) -> CborValue {
    CborValue::Array(values.iter().map(|value| CborValue::Int(*value)).collect())
}

/// A wire frame of protocol 4 in its canonical envelope: the payload is the only part that
/// differs between the frame types.
fn wire_frame(
    frame_type: i128,
    session: [u8; 16],
    document: [u8; 16],
    scope: [u8; 16],
    payload: CborValue,
) -> Result<Vec<u8>, String> {
    wire_frame_with_request(frame_type, session, document, scope, None, payload)
}

fn wire_frame_with_request(
    frame_type: i128,
    session: [u8; 16],
    document: [u8; 16],
    scope: [u8; 16],
    request_id: Option<i128>,
    payload: CborValue,
) -> Result<Vec<u8>, String> {
    let envelope = canonical_map([
        (cbor_text("protocol_version"), CborValue::Int(4)),
        (cbor_text("frame_type"), CborValue::Int(frame_type)),
        (cbor_text("session_id"), CborValue::Bytes(session.to_vec())),
        (
            cbor_text("document_id"),
            CborValue::Bytes(document.to_vec()),
        ),
        (cbor_text("scope_id"), CborValue::Bytes(scope.to_vec())),
        (
            cbor_text("request_id"),
            request_id.map(CborValue::Int).unwrap_or(CborValue::Null),
        ),
        (cbor_text("checksum"), CborValue::Null),
        (cbor_text("payload"), payload),
    ])
    .map_err(|error| format!("frame envelope: {error:?}"))?;
    encode(&envelope).map_err(|error| format!("frame encode: {error:?}"))
}

/// The profiles a ClientHello advertises (rule H1): the set the reference executes.
fn state_profile_list() -> CborValue {
    CborValue::Array(
        collab_snapshot::kernel::STATE_PROFILE_IDS
            .iter()
            .map(|profile| cbor_text(profile))
            .collect(),
    )
}

/// The profiles a ServerHello advertises (rule H5): the profiles that the definitions of the room's
/// registry name. The room of every frame scenario holds the official registry.
fn room_profile_list() -> CborValue {
    CborValue::Array(
        ComponentRegistry::official()
            .state_profile_ids()
            .into_iter()
            .map(cbor_text)
            .collect(),
    )
}

/// The identifiers of one frame set and the constants that its scenario fixes.
struct FrameScenario {
    ids: [&'static str; 9],
    session: [u8; 16],
    document: [u8; 16],
    scope: [u8; 16],
    max_frame_bytes: i128,
    /// The kernel state hash that the ServerHello carries.
    server_state_hash: [u8; 32],
    /// The identities that the Ack frame reports as durable.
    ack_durable: Vec<[u8; 32]>,
    /// True makes the fifth frame the registry-mismatch Nack; false makes it the plain `Rejected`
    /// Nack.
    mismatch: bool,
}

/// The nine frames of a scenario: client hello, server hello, change batch, ack, nack, presence,
/// ping, pong, and close, in the order of `FrameScenario::ids`. The ClientHello carries the
/// executable state-profile set, the ServerHello the profiles of the room's registry, and the
/// hellos and the mismatch Nack the SHA-256 of the official file, all taken from the runtime
/// (ADR-0022 decision 7, rules H1, H2, and H5).
fn scenario_frames(scenario: &FrameScenario) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let official = collab_snapshot::kernel::official_registry_sha256();
    let frame = |frame_type: i128, payload: CborValue| {
        wire_frame(
            frame_type,
            scenario.session,
            scenario.document,
            scenario.scope,
            payload,
        )
    };
    let client_hello = frame(
        1,
        CborValue::Array(vec![
            CborValue::Int(scenario.max_frame_bytes),
            CborValue::Bool(true),
            cbor_ints(&[2]),
            cbor_ints(&[4]),
            cbor_ints(&[4]),
            CborValue::Bytes(official.to_vec()),
            state_profile_list(),
        ]),
    )?;
    let server_hello = frame(
        2,
        CborValue::Array(vec![
            CborValue::Int(scenario.max_frame_bytes),
            CborValue::Bool(true),
            CborValue::Int(2),
            CborValue::Int(4),
            CborValue::Int(4),
            CborValue::Bytes(scenario.server_state_hash.to_vec()),
            CborValue::Bytes(official.to_vec()),
            room_profile_list(),
        ]),
    )?;
    let change_batch = frame(5, CborValue::Array(Vec::new()))?;
    let ack = frame(
        8,
        CborValue::Array(vec![
            CborValue::Array(
                scenario
                    .ack_durable
                    .iter()
                    .map(|id| CborValue::Bytes(id.to_vec()))
                    .collect(),
            ),
            CborValue::Array(Vec::new()),
        ]),
    )?;
    let nack = if scenario.mismatch {
        frame(
            9,
            CborValue::Array(vec![
                cbor_text("ComponentRegistryMismatch"),
                cbor_text("registry mismatch"),
                CborValue::Null,
                CborValue::Array(Vec::new()),
                CborValue::Array(Vec::new()),
                CborValue::Array(Vec::new()),
                CborValue::Bytes(official.to_vec()),
            ]),
        )?
    } else {
        frame(
            9,
            CborValue::Array(vec![
                cbor_text("Rejected"),
                cbor_text("invalid"),
                CborValue::Null,
                CborValue::Array(Vec::new()),
                CborValue::Array(Vec::new()),
                CborValue::Array(Vec::new()),
                CborValue::Null,
            ]),
        )?
    };
    let presence = frame(
        10,
        CborValue::Array(vec![
            CborValue::Int(1),
            CborValue::Bytes(b"cursor".to_vec()),
        ]),
    )?;
    let ping = frame(11, CborValue::Null)?;
    let pong = frame(12, CborValue::Null)?;
    let close = frame(13, CborValue::Null)?;
    let bytes = [
        client_hello,
        server_hello,
        change_batch,
        ack,
        nack,
        presence,
        ping,
        pong,
        close,
    ];
    Ok(scenario.ids.into_iter().zip(bytes).collect())
}

/// The block-kernel frame scenario. The ServerHello advertises `room_state_hash`, the kernel state
/// hash of the room it speaks for (the placed hierarchy case).
fn block_kernel_frames(room_state_hash: [u8; 32]) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    scenario_frames(&FrameScenario {
        ids: [
            "client-hello-v4",
            "server-hello-v4",
            "change-batch-v4",
            "ack-v4",
            "registry-mismatch-v4",
            "presence-v4",
            "ping-v4",
            "pong-v4",
            "close-v4",
        ],
        session: [0x01; 16],
        document: [0; 16],
        scope: [0; 16],
        max_frame_bytes: 1_048_576,
        server_state_hash: room_state_hash,
        ack_durable: Vec::new(),
        mismatch: true,
    })
}

type ContractFrameEntry = (&'static str, u64, Vec<u8>);

/// Deterministic refused `ChangeBody` and `SuccessorReapplyPlan` payloads embedded inside the
/// `plan-reapply-request` and `plan-reapply-response` contract frame goldens (`RM10b`).
pub fn contract_reapply_fixtures() -> Result<(Vec<u8>, Vec<u8>), String> {
    let refused_change = collab_history::ChangeBody::new(collab_history::ChangeBodyInit {
        document_id: DocumentId::from_bytes([1; 16]),
        scope_id: ScopeId::from_bytes([2; 16]),
        actor_id: ActorId::from_bytes([3; 16]),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: collab_types::TransactionId::from_bytes([8; 16]),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![collab_types::Operation::RootTextCreate],
    })
    .map_err(|error| format!("plan-reapply-request change body: {error:?}"))?;
    let source_change_id = refused_change
        .change_id()
        .map_err(|error| format!("plan-reapply-request change id: {error:?}"))?;
    let refused_change_bytes = refused_change
        .canonical_bytes()
        .map_err(|error| format!("plan-reapply-request canonical bytes: {error:?}"))?;
    let plan = collab_history::SuccessorReapplyPlan {
        plan_format_version: collab_history::SUCCESSOR_REAPPLY_PLAN_VERSION,
        predecessor_document_id: DocumentId::from_bytes([1; 16]),
        predecessor_scope_id: ScopeId::from_bytes([2; 16]),
        predecessor_state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
        successor_document_id: DocumentId::from_bytes([13; 16]),
        successor_scope_id: ScopeId::from_bytes([14; 16]),
        source_change_ids: vec![source_change_id],
        steps: vec![
            collab_history::ReapplyStep::CreateRootText,
            collab_history::ReapplyStep::InsertText {
                text: collab_history::ReapplyIdRef::Created {
                    step_index: 0,
                    slot: 0,
                },
                pos: collab_history::ReapplyTextPos::Scalar(0),
                content: "reapplied".into(),
            },
        ],
        skipped: vec![collab_history::ReapplySkippedItem {
            source_index: 0,
            operation_index: Some(1),
            reason: collab_history::ReapplySkipReason::NoOp,
            detail: "merge barrier has no effect on clean successor genesis".into(),
        }],
    };
    let plan_bytes = collab_history::encode_successor_reapply_plan(&plan)
        .map_err(|error| format!("plan-reapply-response plan bytes: {error:?}"))?;
    Ok((refused_change_bytes, plan_bytes))
}

/// The contract-goldens frame scenario (document 0x01, scope 0x02, session 0x09, with ClientOpen
/// carrying the all-zero session id before room assignment).
fn contract_frames() -> Result<Vec<ContractFrameEntry>, String> {
    let base = scenario_frames(&FrameScenario {
        ids: [
            "client-hello",
            "server-hello",
            "change-batch",
            "ack",
            "nack",
            "presence-update",
            "ping",
            "pong",
            "close",
        ],
        session: [9; 16],
        document: [1; 16],
        scope: [2; 16],
        max_frame_bytes: 1024,
        server_state_hash: [10; 32],
        ack_durable: vec![[11; 32]],
        mismatch: false,
    })?;
    let base_tags = [1_u64, 2, 5, 8, 9, 10, 11, 12, 13];
    let mut out: Vec<ContractFrameEntry> = base
        .into_iter()
        .zip(base_tags)
        .map(|((id, bytes), tag)| (id, tag, bytes))
        .collect();

    let document = [1; 16];
    let scope = [2; 16];
    let session = [9; 16];
    let state_hash = [10; 32];
    let change_id = [11; 32];

    let registry_keys = ComponentRegistry::official()
        .keys_cbor()
        .map_err(|error| format!("official registry keys: {error:?}"))?;
    let command_bytes = collab_history::encode_host_step(&collab_types::Command::CreateRootText)
        .map_err(|error| format!("command-request host step: {error:?}"))?;
    let empty_patches = collab_types::Patch::encode_list_v1(&[])
        .map_err(|error| format!("empty patch-list: {error:?}"))?;
    let created =
        collab_history::encode_created_identities(&[collab_types::CreatedIdentity::RootText(
            collab_types::TextId::from_bytes([4; 16]),
        )])
        .map_err(|error| format!("created identities: {error:?}"))?;
    let query_bytes = collab_history::encode_read_query(&collab_history::ReadQuery::RootTexts)
        .map_err(|error| format!("read-request query: {error:?}"))?;
    let view_bytes = encode(&CborValue::Array(vec![CborValue::Bytes([4; 16].to_vec())]))
        .map_err(|error| format!("read-response view: {error:?}"))?;

    out.push((
        "client-open",
        14,
        wire_frame_with_request(
            14,
            [0; 16],
            document,
            scope,
            Some(1),
            CborValue::Array(vec![CborValue::Int(1024), CborValue::Bool(true)]),
        )?,
    ));
    out.push((
        "server-open",
        15,
        wire_frame_with_request(
            15,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Int(1024),
                CborValue::Bool(true),
                CborValue::Bytes(state_hash.to_vec()),
                CborValue::Bytes(registry_keys),
            ]),
        )?,
    ));
    out.push((
        "command-request",
        16,
        wire_frame_with_request(
            16,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Int(0),
                CborValue::Bytes(command_bytes),
                CborValue::Bool(true),
                cbor_text("typing"),
            ]),
        )?,
    ));
    out.push((
        "command-response",
        17,
        wire_frame_with_request(
            17,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Bytes(change_id.to_vec()),
                CborValue::Bytes(state_hash.to_vec()),
                CborValue::Bytes(empty_patches.clone()),
                CborValue::Bytes(created),
                CborValue::Bool(true),
                CborValue::Bool(false),
            ]),
        )?,
    ));
    out.push((
        "read-request",
        18,
        wire_frame_with_request(
            18,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![CborValue::Int(0), CborValue::Bytes(query_bytes)]),
        )?,
    ));
    out.push((
        "read-response",
        19,
        wire_frame_with_request(
            19,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Bytes(state_hash.to_vec()),
                CborValue::Bytes(view_bytes),
            ]),
        )?,
    ));
    out.push((
        "patch-push",
        20,
        wire_frame_with_request(
            20,
            session,
            document,
            scope,
            None,
            CborValue::Array(vec![
                CborValue::Array(vec![CborValue::Bytes(change_id.to_vec())]),
                CborValue::Bytes(state_hash.to_vec()),
                CborValue::Bytes(empty_patches),
            ]),
        )?,
    ));
    out.push((
        "version-summary",
        3,
        wire_frame_with_request(
            3,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Int(0),
                CborValue::Array(vec![CborValue::Array(vec![
                    CborValue::Bytes([3; 16].to_vec()),
                    CborValue::Int(1),
                ])]),
                CborValue::Array(vec![CborValue::Bytes(change_id.to_vec())]),
            ]),
        )?,
    ));
    out.push((
        "catch-up-batch",
        4,
        wire_frame_with_request(
            4,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Array(Vec::new()),
                CborValue::Bool(true),
                CborValue::Bytes(state_hash.to_vec()),
            ]),
        )?,
    ));
    out.push((
        "snapshot-start",
        6,
        wire_frame_with_request(
            6,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Int(1),
                CborValue::Bytes([12; 32].to_vec()),
                CborValue::Int(64),
                CborValue::Bytes(state_hash.to_vec()),
            ]),
        )?,
    ));
    out.push((
        "snapshot-chunk",
        7,
        wire_frame_with_request(
            7,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Int(0),
                CborValue::Bytes(b"chunk".to_vec()),
                CborValue::Bool(true),
            ]),
        )?,
    ));

    let successor_document = [13; 16];
    let successor_scope = [14; 16];
    let predecessor_document = [15; 16];
    let predecessor_scope = [16; 16];
    let predecessor_state_hash = [17; 32];
    let predecessor_head = [18; 32];
    let second_sealed_head = [19; 32];
    let (reapply_change_bytes, reapply_plan_bytes) = contract_reapply_fixtures()?;

    out.push((
        "seal-request",
        21,
        wire_frame_with_request(
            21,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Bytes(successor_document.to_vec()),
                CborValue::Bytes(successor_scope.to_vec()),
            ]),
        )?,
    ));
    out.push((
        "lineage-request",
        22,
        wire_frame_with_request(22, session, document, scope, Some(1), CborValue::Null)?,
    ));
    out.push((
        "scope-lineage",
        23,
        wire_frame_with_request(
            23,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Array(vec![
                    CborValue::Bytes(predecessor_document.to_vec()),
                    CborValue::Bytes(predecessor_scope.to_vec()),
                    CborValue::Bytes(predecessor_state_hash.to_vec()),
                    CborValue::Array(vec![CborValue::Bytes(predecessor_head.to_vec())]),
                ]),
                CborValue::Array(vec![
                    CborValue::Bytes(successor_document.to_vec()),
                    CborValue::Bytes(successor_scope.to_vec()),
                    CborValue::Bytes(state_hash.to_vec()),
                    CborValue::Array(vec![
                        CborValue::Bytes(change_id.to_vec()),
                        CborValue::Bytes(second_sealed_head.to_vec()),
                    ]),
                ]),
            ]),
        )?,
    ));
    out.push((
        "plan-reapply-request",
        24,
        wire_frame_with_request(
            24,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![
                CborValue::Int(0),
                CborValue::Array(vec![CborValue::Bytes(reapply_change_bytes)]),
            ]),
        )?,
    ));
    out.push((
        "plan-reapply-response",
        25,
        wire_frame_with_request(
            25,
            session,
            document,
            scope,
            Some(1),
            CborValue::Array(vec![CborValue::Bytes(reapply_plan_bytes)]),
        )?,
    ));

    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Alias definitions

/// Official template and the alias key that re-expresses it (RM4.4 evidence, run 3: the seven
/// example aliases of supported-profile-aliases-v4, each matched to the official template of its
/// profile and family). The paragraph and heading templates are the generic `@1` definitions
/// (RM4.5 R2b).
pub type AliasKey = (&'static str, u32);

pub const ALIAS_TEMPLATES: [(AliasKey, AliasKey); 7] = [
    (("example.chart-view", 1), ("core.chart-view", 1)),
    (("example.dataset", 1), ("core.dataset", 1)),
    (("example.heading", 1), ("core.heading", 1)),
    (("example.heading", 2), ("core.heading", 1)),
    (("example.paragraph", 1), ("core.paragraph", 1)),
    (("example.paragraph", 2), ("core.paragraph", 1)),
    (("example.table-view", 1), ("core.table-view", 1)),
];

/// The three actors that each carry a share of the alias definitions (RM4.4 run 6: restores the
/// three-actor clock of the HEAD golden, so that the placed and alias mutations of the HEAD
/// classes apply to it).
pub const ALIAS_ACTORS: [[u8; 16]; 3] = [[0x01; 16], [0x02; 16], [0xff; 16]];

/// The actor of the carrier change that holds a definition admission refuses (run 6).
pub const CARRIER_ACTOR: [u8; 16] = [0xb1; 16];

/// Derived definitions (run 6): the official template with its own key, and optionally its
/// state profile replaced. Used for aliases and for negative vectors.
pub fn derived_definition(
    template: (&str, u32),
    type_id: &str,
    schema_version: u32,
    state_profile: Option<&str>,
) -> Result<CanonicalValue, String> {
    let registry = ComponentRegistry::official();
    let source = registry
        .definitions()
        .find(|definition| {
            let key = definition.key();
            key.type_id == template.0 && key.schema_version == template.1
        })
        .ok_or_else(|| format!("no official template {}@{}", template.0, template.1))?;
    let mut manifest = source
        .manifest()
        .map_err(|error| format!("template manifest: {error:?}"))?;
    let CanonicalValue::Map(entries) = &mut manifest else {
        return Err("template manifest must be a map".into());
    };
    for (key, value) in entries.iter_mut() {
        match key {
            CanonicalValue::Text(name) if name == "type_id" => {
                *value = CanonicalValue::Text(type_id.to_string())
            }
            CanonicalValue::Text(name) if name == "schema_version" => {
                *value = CanonicalValue::Int(i128::from(schema_version))
            }
            CanonicalValue::Text(name) if name == "state_profile" => {
                if let Some(profile) = state_profile {
                    *value = CanonicalValue::Text(profile.to_string());
                }
            }
            _ => {}
        }
    }
    Ok(manifest)
}

/// The re-expressed alias definition `alias_type@alias_version` (rule R-a, R-g).
pub fn alias_definition(alias_type: &str, alias_version: u32) -> Result<CanonicalValue, String> {
    let (_, template) = ALIAS_TEMPLATES
        .iter()
        .find(|((candidate, version), _)| *candidate == alias_type && *version == alias_version)
        .ok_or_else(|| format!("no template for alias {alias_type}@{alias_version}"))?;
    derived_definition(*template, alias_type, alias_version, None)
}

/// The unsupported definition of RM4.4 run 6: the official table-view template under its own key,
/// with a state profile outside the implemented set (ADR-0022 decision 5, rule R-f step 2).
pub fn unsupported_definition() -> Result<CanonicalValue, String> {
    derived_definition(
        ("core.table-view", 1),
        "example.table-view",
        1,
        Some("unknown.profile"),
    )
}

fn oid_cbor(actor: [u8; 16], sequence: i128, index: i128) -> CborValue {
    CborValue::Array(vec![
        CborValue::Bytes(actor.to_vec()),
        CborValue::Int(sequence),
        CborValue::Int(index),
    ])
}

fn fresh_runtime(actor: [u8; 16]) -> collab_runtime::DocumentRuntime {
    collab_runtime::DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        ActorId::from_bytes(actor),
    )
}

/// Builds the supported-profile alias state through the reference runtime (ruling K1): the history
/// of `histories::supported_profile_aliases`, merged by an observer. Returns (canonical state
/// bytes, snapshot blob bytes).
pub fn build_alias_state() -> Result<(Vec<u8>, Vec<u8>), String> {
    let built = build_alias_case()?;
    Ok((built.state, built.blob))
}

/// A canonical change of `actor` (sequence 1, no dependencies) with one operation 131 that carries
/// `definitions`, and its identity. Nothing here is admitted.
pub fn carrier_change(
    actor: [u8; 16],
    definitions: &[CanonicalValue],
) -> Result<(Vec<u8>, String), String> {
    use collab_history::{ChangeBody, ChangeBodyInit, ValidatedChange};
    use collab_types::{ChangeMetadata, Operation, RegistryAppend, TransactionId};
    let body = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: ActorId::from_bytes(actor),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::from_bytes([0xb2; 16]),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::RegistryAppend(RegistryAppend {
            definitions: definitions.to_vec(),
        })],
    })
    .map_err(|error| format!("carrier body: {error:?}"))?;
    let bytes = body
        .canonical_bytes()
        .map_err(|error| format!("carrier encode: {error:?}"))?;
    let id = ValidatedChange::decode(&bytes)
        .map_err(|error| format!("carrier decode: {error:?}"))?
        .id()
        .to_hex();
    Ok((bytes, id))
}

/// A snapshot built around one carrier change (run 6). Its registry names the official set by its SHA-256 and holds the carried
/// definitions, each with provenance `[actor, 1, 0]`, sorted by hash.
/// `diagnostics` is written as given. `tamper_hash` replaces the stored hash of the first carried
/// definition by its hash with the low bit of the last byte flipped (a wrong definition-hash).
/// The snapshot is not admitted here: the caller records the class that admission must give.
pub struct Carrier {
    pub state: Vec<u8>,
    pub blob: Vec<u8>,
    pub change: Vec<u8>,
    pub change_id: String,
}

pub fn carrier_snapshot(
    actor: [u8; 16],
    definitions: &[CanonicalValue],
    diagnostics: &[([u8; 32], u64)],
    tamper_hash: bool,
) -> Result<Carrier, String> {
    use collab_snapshot::kernel::{unvalidated_definition_hash, unvalidated_manifest_cbor};
    let (change, change_id) = carrier_change(actor, definitions)?;
    let change_id_bytes = hex_to_bytes(&change_id);
    let mut entries: Vec<([u8; 32], CborValue)> = Vec::new();
    let official = official_registry_state()?;
    let CborValue::Array(parts) = &official else {
        return Err("official registry state must be an array".into());
    };
    let official_value = parts[0].clone();
    for (position, definition) in definitions.iter().enumerate() {
        let mut hash =
            unvalidated_definition_hash(definition).map_err(|error| format!("hash: {error:?}"))?;
        if tamper_hash && position == 0 {
            hash[31] ^= 0x01;
        }
        let manifest = unvalidated_manifest_cbor(definition)
            .map_err(|error| format!("manifest: {error:?}"))?;
        let entry = CborValue::Array(vec![
            CborValue::Bytes(hash.to_vec()),
            manifest,
            CborValue::Array(vec![oid_cbor(actor, 1, 0)]),
        ]);
        entries.push((hash, entry));
    }
    entries.sort_by_key(|entry| entry.0);
    let registry = CborValue::Array(vec![
        official_value,
        CborValue::Array(entries.into_iter().map(|(_, entry)| entry).collect()),
        CborValue::Array(
            diagnostics
                .iter()
                .map(|(hash, reason)| {
                    CborValue::Array(vec![
                        CborValue::Bytes(hash.to_vec()),
                        CborValue::Int(i128::from(*reason)),
                    ])
                })
                .collect(),
        ),
    ]);
    let fresh = fresh_runtime(actor).current_snapshot();
    let mut state = decode_canonical(
        &fresh
            .canonical_state_bytes()
            .map_err(|e| format!("{e:?}"))?,
    )
    .map_err(|error| format!("fresh state: {error:?}"))?;
    let CborValue::Map(fields) = &mut state else {
        return Err("state must be a map".into());
    };
    *map_entry_mut(fields, "actor_max").ok_or("state lacks actor_max")? = CborValue::Array(vec![
        CborValue::Array(vec![CborValue::Bytes(actor.to_vec()), CborValue::Int(1)]),
    ]);
    *map_entry_mut(fields, "heads").ok_or("state lacks heads")? =
        CborValue::Array(vec![CborValue::Bytes(change_id_bytes.clone())]);
    *map_entry_mut(fields, "component_registry").ok_or("state lacks component_registry")? =
        registry;
    let state_bytes = encode(&state).map_err(|error| format!("state encode: {error:?}"))?;
    let mut blob = decode_canonical(&fresh.snapshot_blob_bytes().map_err(|e| format!("{e:?}"))?)
        .map_err(|error| format!("fresh blob: {error:?}"))?;
    let CborValue::Map(blob_fields) = &mut blob else {
        return Err("blob must be a map".into());
    };
    *map_entry_mut(blob_fields, "actor_clock").ok_or("blob lacks actor_clock")? =
        CborValue::Array(vec![CborValue::Array(vec![
            CborValue::Bytes(actor.to_vec()),
            CborValue::Array(vec![CborValue::Array(vec![
                CborValue::Int(1),
                CborValue::Bytes(change_id_bytes),
            ])]),
            CborValue::Array(Vec::new()),
        ])]);
    let blob_bytes = encode(&blob).map_err(|error| format!("blob encode: {error:?}"))?;
    let blob_bytes = replace_snapshot_state(&blob_bytes, &state_bytes)?;
    Ok(Carrier {
        state: state_bytes,
        blob: blob_bytes,
        change,
        change_id,
    })
}

type FlatClockEntry = (Vec<u8>, u64, Vec<u8>, Vec<Vec<u8>>);

fn unpack_actor_clock(value: &CborValue) -> Result<Vec<FlatClockEntry>, String> {
    let CborValue::Array(streams) = value else {
        return Err("actor clock is not an array".into());
    };
    let mut out = Vec::new();
    for stream in streams {
        let CborValue::Array(parts) = stream else {
            return Err("actor clock stream must be an array".into());
        };
        let [CborValue::Bytes(actor), CborValue::Array(spans), CborValue::Array(overrides)] =
            parts.as_slice()
        else {
            return Err("actor clock stream shape mismatch".into());
        };
        let mut override_map: BTreeMap<u64, (bool, Vec<Vec<u8>>)> = BTreeMap::new();
        for ov in overrides {
            let CborValue::Array(ov_parts) = ov else {
                return Err("dep_override must be an array".into());
            };
            let [CborValue::Int(seq), CborValue::Bool(include_prev), CborValue::Array(extra_raw)] =
                ov_parts.as_slice()
            else {
                return Err("dep_override shape mismatch".into());
            };
            let seq = u64::try_from(*seq).map_err(|_| "dep_override seq out of u64")?;
            let mut extra = Vec::with_capacity(extra_raw.len());
            for dep in extra_raw {
                let CborValue::Bytes(dep_bytes) = dep else {
                    return Err("extra_dep must be bytes".into());
                };
                extra.push(dep_bytes.clone());
            }
            override_map.insert(seq, (*include_prev, extra));
        }
        for span in spans {
            let CborValue::Array(span_parts) = span else {
                return Err("actor clock span must be an array".into());
            };
            let [CborValue::Int(start_seq), CborValue::Bytes(change_ids)] = span_parts.as_slice()
            else {
                return Err("actor clock span shape mismatch".into());
            };
            let start_seq = u64::try_from(*start_seq).map_err(|_| "span start_seq out of u64")?;
            if change_ids.is_empty() || change_ids.len() % 32 != 0 {
                return Err("span change_ids must be a non-empty multiple of 32 bytes".into());
            }
            let count = change_ids.len() / 32;
            for idx in 0..count {
                let seq = start_seq + idx as u64;
                let cid = change_ids[32 * idx..32 * (idx + 1)].to_vec();
                let prev_in_span = if idx == 0 {
                    None
                } else {
                    Some(change_ids[32 * (idx - 1)..32 * idx].to_vec())
                };
                let deps = if let Some((include_prev, extra)) = override_map.get(&seq) {
                    let mut list = extra.clone();
                    if *include_prev {
                        if let Some(prev) = prev_in_span {
                            list.push(prev);
                        }
                    }
                    list.sort();
                    list
                } else {
                    prev_in_span.into_iter().collect()
                };
                out.push((actor.clone(), seq, cid, deps));
            }
        }
    }
    Ok(out)
}

fn pack_actor_clock(flat: &[FlatClockEntry]) -> CborValue {
    let mut streams = Vec::new();
    let mut idx = 0;
    while idx < flat.len() {
        let actor = &flat[idx].0;
        let group_start = idx;
        while idx < flat.len() && &flat[idx].0 == actor {
            idx += 1;
        }
        let group = &flat[group_start..idx];
        let mut spans = Vec::new();
        let mut overrides = Vec::new();
        let mut pos = 0;
        while pos < group.len() {
            let start_seq = group[pos].1;
            let span_start = pos;
            let mut change_ids = Vec::new();
            while pos < group.len() && (pos == span_start || group[pos].1 == group[pos - 1].1 + 1) {
                change_ids.extend_from_slice(&group[pos].2);
                pos += 1;
            }
            let span_items = &group[span_start..pos];
            spans.push(CborValue::Array(vec![
                CborValue::Int(i128::from(start_seq)),
                CborValue::Bytes(change_ids),
            ]));
            for (item_idx, (_, seq, _, deps)) in span_items.iter().enumerate() {
                let prev_in_span = if item_idx == 0 {
                    None
                } else {
                    Some(&span_items[item_idx - 1].2)
                };
                let (include_prev, mut extra) = match prev_in_span {
                    Some(prev) if deps.contains(prev) => {
                        let mut rest = deps.clone();
                        if let Some(found) = rest.iter().position(|d| d == prev) {
                            rest.remove(found);
                        }
                        (true, rest)
                    }
                    _ => (false, deps.clone()),
                };
                let unique_count = extra
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
                if unique_count == extra.len() {
                    extra.sort();
                }
                let is_default = (prev_in_span.is_none() && !include_prev && extra.is_empty())
                    || (prev_in_span.is_some() && include_prev && extra.is_empty());
                if !is_default {
                    overrides.push(CborValue::Array(vec![
                        CborValue::Int(i128::from(*seq)),
                        CborValue::Bool(include_prev),
                        CborValue::Array(extra.into_iter().map(CborValue::Bytes).collect()),
                    ]));
                }
            }
        }
        streams.push(CborValue::Array(vec![
            CborValue::Bytes(actor.clone()),
            CborValue::Array(spans),
            CborValue::Array(overrides),
        ]));
    }
    CborValue::Array(streams)
}

#[derive(Clone)]
pub(crate) struct UnpackedPlacementLogEntry {
    pub(crate) actor: [u8; 16],
    pub(crate) seq: u64,
    pub(crate) op_index: u32,
    pub(crate) comp_id: [u8; 16],
    pub(crate) action_tag: u8,
    pub(crate) target: Option<UnpackedPlacementTarget>,
    pub(crate) before: UnpackedBlockRef,
    pub(crate) after: UnpackedBlockRef,
}

#[derive(Clone)]
pub(crate) enum UnpackedPlacementTarget {
    Root,
    Slot([u8; 16], String),
}

#[derive(Clone)]
pub(crate) enum UnpackedBlockRef {
    Start,
    End,
    Component([u8; 16]),
}

fn copy_id16(slice: &[u8], what: &str) -> Result<[u8; 16], String> {
    slice
        .try_into()
        .map_err(|_| format!("{what} must be 16 bytes"))
}

pub(crate) fn unpack_placement_log(
    value: &CborValue,
) -> Result<Vec<UnpackedPlacementLogEntry>, String> {
    let CborValue::Array(parts) = value else {
        return Err("placement log must be an array".into());
    };
    let [CborValue::Array(actors_raw), CborValue::Array(slots_raw), CborValue::Int(count_raw), CborValue::Bytes(entries_bytes)] =
        parts.as_slice()
    else {
        return Err("packed placement log shape mismatch".into());
    };
    let mut actors = Vec::with_capacity(actors_raw.len());
    for raw in actors_raw {
        let CborValue::Bytes(bytes) = raw else {
            return Err("placement log actor must be bytes".into());
        };
        actors.push(copy_id16(bytes, "placement log actor")?);
    }
    let mut slots = Vec::with_capacity(slots_raw.len());
    for raw in slots_raw {
        let CborValue::Text(text) = raw else {
            return Err("placement log slot must be text".into());
        };
        slots.push(text.clone());
    }
    let count = usize::try_from(*count_raw).map_err(|_| "placement log count out of range")?;
    let mut offset = 0usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let actor_idx = decode_uvarint_u32(entries_bytes, &mut offset)
            .map_err(|e| format!("placement log actor_idx: {e:?}"))?
            as usize;
        let seq = decode_uvarint(entries_bytes, &mut offset)
            .map_err(|e| format!("placement log seq: {e:?}"))?;
        let op_index = decode_uvarint_u32(entries_bytes, &mut offset)
            .map_err(|e| format!("placement log op_index: {e:?}"))?;
        if offset + 17 > entries_bytes.len() {
            return Err("placement log truncated".into());
        }
        let comp_id = copy_id16(&entries_bytes[offset..offset + 16], "placement comp_id")?;
        let action_tag = entries_bytes[offset + 16];
        offset += 17;
        let (target, before, after) = if matches!(action_tag, 0 | 1 | 4) {
            if offset >= entries_bytes.len() {
                return Err("placement log target truncated".into());
            }
            let target_tag = entries_bytes[offset];
            offset += 1;
            let target = match target_tag {
                0 => UnpackedPlacementTarget::Root,
                1 => {
                    if offset + 16 > entries_bytes.len() {
                        return Err("placement log parent truncated".into());
                    }
                    let parent = copy_id16(&entries_bytes[offset..offset + 16], "parent_id")?;
                    offset += 16;
                    let slot_idx = decode_uvarint_u32(entries_bytes, &mut offset)
                        .map_err(|e| format!("slot_idx: {e:?}"))?
                        as usize;
                    let slot = slots.get(slot_idx).ok_or("slot_idx out of bounds")?.clone();
                    UnpackedPlacementTarget::Slot(parent, slot)
                }
                other => return Err(format!("unknown target_tag {other}")),
            };
            let mut refs = Vec::with_capacity(2);
            for _ in 0..2 {
                if offset >= entries_bytes.len() {
                    return Err("placement log ref truncated".into());
                }
                let ref_tag = entries_bytes[offset];
                offset += 1;
                let r = match ref_tag {
                    0 => UnpackedBlockRef::Start,
                    1 => UnpackedBlockRef::End,
                    2 => {
                        if offset + 16 > entries_bytes.len() {
                            return Err("placement log ref id truncated".into());
                        }
                        let id = copy_id16(&entries_bytes[offset..offset + 16], "ref_id")?;
                        offset += 16;
                        UnpackedBlockRef::Component(id)
                    }
                    other => return Err(format!("unknown ref_tag {other}")),
                };
                refs.push(r);
            }
            (Some(target), refs[0].clone(), refs[1].clone())
        } else {
            (None, UnpackedBlockRef::Start, UnpackedBlockRef::End)
        };
        let actor = *actors.get(actor_idx).ok_or("actor_idx out of bounds")?;
        out.push(UnpackedPlacementLogEntry {
            actor,
            seq,
            op_index,
            comp_id,
            action_tag,
            target,
            before,
            after,
        });
    }
    if offset != entries_bytes.len() {
        return Err("trailing bytes in placement log".into());
    }
    Ok(out)
}

pub(crate) fn pack_placement_log(entries: &[UnpackedPlacementLogEntry]) -> CborValue {
    let mut actors: Vec<[u8; 16]> = entries.iter().map(|e| e.actor).collect();
    actors.sort_unstable();
    actors.dedup();
    let mut slots: Vec<String> = entries
        .iter()
        .filter_map(|e| match &e.target {
            Some(UnpackedPlacementTarget::Slot(_, s)) => Some(s.clone()),
            _ => None,
        })
        .collect();
    slots.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    slots.dedup();

    let mut buf = Vec::new();
    for entry in entries {
        let actor_idx = actors.binary_search(&entry.actor).unwrap() as u64;
        encode_uvarint(actor_idx, &mut buf);
        encode_uvarint(entry.seq, &mut buf);
        encode_uvarint(u64::from(entry.op_index), &mut buf);
        buf.extend_from_slice(&entry.comp_id);
        buf.push(entry.action_tag);
        if let Some(target) = &entry.target {
            match target {
                UnpackedPlacementTarget::Root => buf.push(0),
                UnpackedPlacementTarget::Slot(parent, slot) => {
                    buf.push(1);
                    buf.extend_from_slice(parent);
                    let slot_idx = slots
                        .binary_search_by(|s| s.as_bytes().cmp(slot.as_bytes()))
                        .unwrap() as u64;
                    encode_uvarint(slot_idx, &mut buf);
                }
            }
            for r in [&entry.before, &entry.after] {
                match r {
                    UnpackedBlockRef::Start => buf.push(0),
                    UnpackedBlockRef::End => buf.push(1),
                    UnpackedBlockRef::Component(id) => {
                        buf.push(2);
                        buf.extend_from_slice(id);
                    }
                }
            }
        }
    }
    CborValue::Array(vec![
        CborValue::Array(
            actors
                .into_iter()
                .map(|a| CborValue::Bytes(a.to_vec()))
                .collect(),
        ),
        CborValue::Array(slots.into_iter().map(CborValue::Text).collect()),
        CborValue::Int(entries.len() as i128),
        CborValue::Bytes(buf),
    ])
}

#[derive(Clone)]
enum UnpackedAtomOrigin {
    Start,
    End,
    Atom(([u8; 16], u64, u32), u32),
}

#[derive(Clone)]
struct UnpackedTextRun {
    op_id: ([u8; 16], u64, u32),
    left: UnpackedAtomOrigin,
    right: UnpackedAtomOrigin,
    utf8: Vec<u8>,
    scalar_count: u32,
    head_side: u8,
}

#[derive(Clone)]
struct UnpackedTextDeletion {
    op_id: ([u8; 16], u64, u32),
    start_scalar: u32,
    scalar_count: u32,
}

fn unpack_snapshot_text(
    text_fields: &[(CborValue, CborValue)],
) -> Result<(Vec<UnpackedTextRun>, Vec<UnpackedTextDeletion>), String> {
    let find = |key: &str| -> Result<&CborValue, String> {
        text_fields
            .iter()
            .find(|(k, _)| matches!(k, CborValue::Text(t) if t == key))
            .map(|(_, v)| v)
            .ok_or_else(|| format!("text lacks {key}"))
    };
    let CborValue::Array(actors_raw) = find("actors")? else {
        return Err("text.actors must be an array".into());
    };
    let mut actors = Vec::with_capacity(actors_raw.len());
    for raw in actors_raw {
        let CborValue::Bytes(bytes) = raw else {
            return Err("text actor must be bytes".into());
        };
        actors.push(copy_id16(bytes, "text actor")?);
    }
    let CborValue::Array(runs_parts) = find("runs")? else {
        return Err("text.runs must be an array".into());
    };
    let [CborValue::Int(run_count), CborValue::Bytes(meta), CborValue::Bytes(utf8)] =
        runs_parts.as_slice()
    else {
        return Err("text.runs shape mismatch".into());
    };
    let run_count = usize::try_from(*run_count).map_err(|_| "run_count out of range")?;
    let mut offset = 0usize;
    let mut utf8_offset = 0usize;
    let mut runs = Vec::with_capacity(run_count);
    for _ in 0..run_count {
        let actor_idx = decode_uvarint_u32(meta, &mut offset)
            .map_err(|e| format!("run actor_idx: {e:?}"))? as usize;
        let seq = decode_uvarint(meta, &mut offset).map_err(|e| format!("run seq: {e:?}"))?;
        let op_index =
            decode_uvarint_u32(meta, &mut offset).map_err(|e| format!("run op_index: {e:?}"))?;
        if offset >= meta.len() {
            return Err("runs.meta truncated".into());
        }
        let flags = meta[offset];
        offset += 1;
        let head_side = flags & 0x01;
        let mut origins = Vec::with_capacity(2);
        for tag in [(flags >> 1) & 0x03, (flags >> 3) & 0x03] {
            let origin = match tag {
                0 => UnpackedAtomOrigin::Start,
                1 => UnpackedAtomOrigin::End,
                2 => {
                    let oa = decode_uvarint_u32(meta, &mut offset)
                        .map_err(|e| format!("origin actor_idx: {e:?}"))?
                        as usize;
                    let oseq = decode_uvarint(meta, &mut offset)
                        .map_err(|e| format!("origin seq: {e:?}"))?;
                    let oop = decode_uvarint_u32(meta, &mut offset)
                        .map_err(|e| format!("origin op_idx: {e:?}"))?;
                    let oscalar = decode_uvarint_u32(meta, &mut offset)
                        .map_err(|e| format!("origin scalar: {e:?}"))?;
                    let actor = *actors.get(oa).ok_or("origin actor_idx out of bounds")?;
                    UnpackedAtomOrigin::Atom((actor, oseq, oop), oscalar)
                }
                other => return Err(format!("invalid origin tag {other}")),
            };
            origins.push(origin);
        }
        let utf8_len =
            decode_uvarint_u32(meta, &mut offset).map_err(|e| format!("utf8_len: {e:?}"))? as usize;
        let scalar_count =
            decode_uvarint_u32(meta, &mut offset).map_err(|e| format!("scalar_count: {e:?}"))?;
        if utf8_offset + utf8_len > utf8.len() {
            return Err("runs.utf8 truncated".into());
        }
        let chunk = utf8[utf8_offset..utf8_offset + utf8_len].to_vec();
        utf8_offset += utf8_len;
        let actor = *actors.get(actor_idx).ok_or("run actor_idx out of bounds")?;
        runs.push(UnpackedTextRun {
            op_id: (actor, seq, op_index),
            left: origins[0].clone(),
            right: origins[1].clone(),
            utf8: chunk,
            scalar_count,
            head_side,
        });
    }
    if offset != meta.len() || utf8_offset != utf8.len() {
        return Err("trailing bytes in text.runs".into());
    }

    let CborValue::Array(del_parts) = find("deletions")? else {
        return Err("text.deletions must be an array".into());
    };
    let [CborValue::Int(del_count), CborValue::Bytes(intervals)] = del_parts.as_slice() else {
        return Err("text.deletions shape mismatch".into());
    };
    let del_count = usize::try_from(*del_count).map_err(|_| "del_count out of range")?;
    let mut d_off = 0usize;
    let mut deletions = Vec::with_capacity(del_count);
    for _ in 0..del_count {
        let da = decode_uvarint_u32(intervals, &mut d_off)
            .map_err(|e| format!("del actor_idx: {e:?}"))? as usize;
        let dseq = decode_uvarint(intervals, &mut d_off).map_err(|e| format!("del seq: {e:?}"))?;
        let dop =
            decode_uvarint_u32(intervals, &mut d_off).map_err(|e| format!("del op_idx: {e:?}"))?;
        let start_scalar =
            decode_uvarint_u32(intervals, &mut d_off).map_err(|e| format!("del start: {e:?}"))?;
        let scalar_count =
            decode_uvarint_u32(intervals, &mut d_off).map_err(|e| format!("del count: {e:?}"))?;
        let actor = *actors.get(da).ok_or("del actor_idx out of bounds")?;
        deletions.push(UnpackedTextDeletion {
            op_id: (actor, dseq, dop),
            start_scalar,
            scalar_count,
        });
    }
    if d_off != intervals.len() {
        return Err("trailing bytes in text.deletions".into());
    }
    Ok((runs, deletions))
}

fn pack_snapshot_text_into(
    text_fields: &mut [(CborValue, CborValue)],
    runs: &[UnpackedTextRun],
    deletions: &[UnpackedTextDeletion],
) -> Result<(), String> {
    let mut actors: Vec<[u8; 16]> = Vec::new();
    for run in runs {
        actors.push(run.op_id.0);
        for origin in [&run.left, &run.right] {
            if let UnpackedAtomOrigin::Atom((actor, _, _), _) = origin {
                actors.push(*actor);
            }
        }
    }
    for del in deletions {
        actors.push(del.op_id.0);
    }
    actors.sort_unstable();
    actors.dedup();

    let origin_tag = |origin: &UnpackedAtomOrigin| -> u8 {
        match origin {
            UnpackedAtomOrigin::Start => 0,
            UnpackedAtomOrigin::End => 1,
            UnpackedAtomOrigin::Atom(..) => 2,
        }
    };
    let mut meta = Vec::new();
    let mut utf8 = Vec::new();
    for run in runs {
        let actor_idx = actors.binary_search(&run.op_id.0).unwrap() as u64;
        encode_uvarint(actor_idx, &mut meta);
        encode_uvarint(run.op_id.1, &mut meta);
        encode_uvarint(u64::from(run.op_id.2), &mut meta);
        let flags =
            (run.head_side & 0x01) | (origin_tag(&run.left) << 1) | (origin_tag(&run.right) << 3);
        meta.push(flags);
        for origin in [&run.left, &run.right] {
            if let UnpackedAtomOrigin::Atom((oa, oseq, oop), oscalar) = origin {
                let oa_idx = actors.binary_search(oa).unwrap() as u64;
                encode_uvarint(oa_idx, &mut meta);
                encode_uvarint(*oseq, &mut meta);
                encode_uvarint(u64::from(*oop), &mut meta);
                encode_uvarint(u64::from(*oscalar), &mut meta);
            }
        }
        encode_uvarint(run.utf8.len() as u64, &mut meta);
        encode_uvarint(u64::from(run.scalar_count), &mut meta);
        utf8.extend_from_slice(&run.utf8);
    }

    let mut intervals = Vec::new();
    for del in deletions {
        let da_idx = actors.binary_search(&del.op_id.0).unwrap() as u64;
        encode_uvarint(da_idx, &mut intervals);
        encode_uvarint(del.op_id.1, &mut intervals);
        encode_uvarint(u64::from(del.op_id.2), &mut intervals);
        encode_uvarint(u64::from(del.start_scalar), &mut intervals);
        encode_uvarint(u64::from(del.scalar_count), &mut intervals);
    }

    *map_entry_mut(text_fields, "actors").ok_or("text lacks actors")? = CborValue::Array(
        actors
            .into_iter()
            .map(|a| CborValue::Bytes(a.to_vec()))
            .collect(),
    );
    *map_entry_mut(text_fields, "runs").ok_or("text lacks runs")? = CborValue::Array(vec![
        CborValue::Int(runs.len() as i128),
        CborValue::Bytes(meta),
        CborValue::Bytes(utf8),
    ]);
    *map_entry_mut(text_fields, "deletions").ok_or("text lacks deletions")? =
        CborValue::Array(vec![
            CborValue::Int(deletions.len() as i128),
            CborValue::Bytes(intervals),
        ]);
    Ok(())
}

/// The two clock mutations of the placed-base rejections (RM4.4 run 6). They repeat the
/// collab-snapshot test helper `mutate` for the two mutations that the placed-base vectors carry.
pub fn placed_mutation(base: &[u8], mutation: &str) -> Result<Vec<u8>, String> {
    let mut blob = decode_canonical(base).map_err(|error| format!("base: {error:?}"))?;
    let CborValue::Map(fields) = &mut blob else {
        return Err("snapshot is not a map".into());
    };
    let clock_slot = map_entry_mut(fields, "actor_clock").ok_or("no actor_clock")?;
    let mut flat = unpack_actor_clock(clock_slot)?;
    match mutation {
        "uncovered-dependency" => {
            let entry = flat.last_mut().ok_or("empty clock")?;
            if entry.3.is_empty() {
                entry.3.push(vec![0x99; 32]);
            } else {
                entry.3[0] = vec![0x99; 32];
            }
        }
        "self-dependency-cycle" => {
            let last_id = flat.last().ok_or("empty clock")?.2.clone();
            let first = flat.first_mut().ok_or("empty clock")?;
            first.3.push(last_id);
        }
        other => return Err(format!("unknown placed mutation {other}")),
    }
    *clock_slot = pack_actor_clock(&flat);
    encode(&blob).map_err(|error| format!("mutated encode: {error:?}"))
}

/// The five state mutations of the placed-base rejections (RM4.4, re-derived by ruling K1 as
/// mutations of the rebuilt placed hierarchy): each edits the placement section or the root
/// ownership of the canonical state and leaves the rest of the blob as it is.
pub fn placed_state_mutation(base: &[u8], mutation: &str) -> Result<Vec<u8>, String> {
    edit_state(base, |entries| {
        if mutation == "orphan-root-binding" {
            // A root binding `[0, text-id, created-by]` (ADR-0022 decision 2.3) whose identity is
            // not the derivation of its creating operation, and whose text has no state.
            *map_entry_mut(entries, "root_owned_resources")
                .ok_or("state lacks root_owned_resources")? =
                CborValue::Array(vec![CborValue::Array(vec![
                    CborValue::Int(0),
                    CborValue::Bytes(vec![0xff; 16]),
                    oid_cbor([0x01; 16], 1, 0),
                ])]);
            return Ok(());
        }
        let placement = map_entry_mut(entries, "component_placement")
            .ok_or("state lacks component_placement")?;
        let CborValue::Array(parts) = placement else {
            return Err("component_placement must be an array".into());
        };
        match mutation {
            "unsorted-log" => {
                let mut log = unpack_placement_log(&parts[0])?;
                if log.len() < 2 {
                    return Err("an unsorted log needs two entries".into());
                }
                log.reverse();
                parts[0] = pack_placement_log(&log);
            }
            "unknown-component" => {
                let mut log = unpack_placement_log(&parts[0])?;
                let entry = log.last_mut().ok_or("placement log is empty")?;
                entry.comp_id = [0x99; 16];
                parts[0] = pack_placement_log(&log);
            }
            "uncovered-operation" => {
                let mut log = unpack_placement_log(&parts[0])?;
                let entry = log.last_mut().ok_or("placement log is empty")?;
                entry.seq = 999;
                parts[0] = pack_placement_log(&log);
            }
            "mismatched-states" => {
                let CborValue::Array(states) = &mut parts[1] else {
                    return Err("lifecycle states must be an array".into());
                };
                // The first listed component takes the Tombstoned state, which its replayed
                // placement history does not give it.
                let Some(CborValue::Array(entry)) = states.first_mut() else {
                    return Err("lifecycle states are empty".into());
                };
                let tombstoned = CborValue::Array(vec![CborValue::Int(2)]);
                if entry[1] == tombstoned {
                    return Err("the first component is already tombstoned".into());
                }
                entry[1] = tombstoned;
            }
            other => return Err(format!("unknown placed state mutation {other}")),
        }
        Ok(())
    })
}

// ---------------------------------------------------------------------------------------------
// Block-kernel cases

/// One rebuilt case: its canonical state, its snapshot blob, and the projection of each of its texts
/// that the Rust reference gives (`text_projections`, RM4.7 T3a).
#[derive(Clone, Debug)]
pub struct Built {
    pub id: &'static str,
    pub state: Vec<u8>,
    pub blob: Vec<u8>,
    pub text_projections: Value,
}

/// The JSON of a canonical value in the convention of the codec goldens (`{"uint": "5"}`,
/// `{"int": "-1"}`, `{"bytes_hex": ".."}`, `{"text": ".."}`, `{"array": [..]}`, and
/// `{"map": [[key, value], ..]}`), extended by `{"bool": true}` and `{"null": true}` because a mark
/// value is either.
pub fn canonical_value_json(value: &CanonicalValue) -> Value {
    match value {
        CanonicalValue::Null => serde_json::json!({"null": true}),
        CanonicalValue::Bool(flag) => serde_json::json!({"bool": flag}),
        CanonicalValue::Int(number) if *number >= 0 => {
            serde_json::json!({"uint": number.to_string()})
        }
        CanonicalValue::Int(number) => serde_json::json!({"int": number.to_string()}),
        CanonicalValue::Bytes(bytes) => serde_json::json!({"bytes_hex": hex_string(bytes)}),
        CanonicalValue::Text(text) => serde_json::json!({"text": text}),
        CanonicalValue::Array(items) => {
            serde_json::json!({"array": items.iter().map(canonical_value_json).collect::<Vec<_>>()})
        }
        CanonicalValue::Map(entries) => serde_json::json!({"map": entries
            .iter()
            .map(|(key, item)| Value::Array(vec![
                canonical_value_json(key),
                canonical_value_json(item)
            ]))
            .collect::<Vec<_>>()}),
    }
}

/// The projection of every text of a runtime, as the Rust reference gives it (RM4.7 T3a): for each
/// text, sorted by text identity, the visible text, the projected ranges of every mark key that the
/// text holds (`[start, end, value]` in UTF-16 code units, from `projected_mark_ranges`, which
/// answers in scalar indexes), and every inline atom (from `inline_atoms`, sorted by OperationId)
/// with its visible UTF-16 index or `null` when it is deleted. The tools/oracle RText reference
/// recomputes all of it from the canonical state alone and never reads this function.
pub fn text_projections(runtime: &collab_runtime::DocumentRuntime) -> Result<Value, String> {
    let snapshot = runtime.current_snapshot();
    let mut texts: Vec<collab_types::TextId> = snapshot.texts().keys().copied().collect();
    texts.sort_by_key(|text_id| text_id.to_hex());
    let mut projections = Vec::new();
    for text_id in texts {
        let hex = text_id.to_hex();
        let visible = runtime.visible_text(text_id);
        let mut prefix = vec![0usize];
        for character in visible.chars() {
            prefix.push(prefix[prefix.len() - 1] + character.len_utf16());
        }
        let state = runtime
            .text(text_id)
            .ok_or_else(|| format!("text {hex} has no state"))?;
        let keys: std::collections::BTreeSet<String> = state
            .marks()
            .iter()
            .map(|record| record.span.key.clone())
            .collect();
        let mut marks = serde_json::Map::new();
        for key in keys {
            let ranges = runtime
                .projected_mark_ranges(text_id, &key)
                .map_err(|error| format!("text {hex} mark {key}: {error:?}"))?;
            let rendered: Vec<Value> = ranges
                .iter()
                .map(|(start, end, value)| {
                    serde_json::json!([prefix[*start], prefix[*end], canonical_value_json(value)])
                })
                .collect();
            marks.insert(key, Value::Array(rendered));
        }
        let mut atoms = runtime
            .inline_atoms(text_id)
            .map_err(|error| format!("text {hex} inline atoms: {error:?}"))?;
        atoms.sort_by_key(|atom| atom.operation_id);
        let atoms: Vec<Value> = atoms
            .iter()
            .map(|atom| {
                serde_json::json!({
                    "kind": atom.kind.id(),
                    "operation_id": [
                        hex_string(atom.operation_id.actor_id.as_bytes()),
                        atom.operation_id.actor_sequence,
                        atom.operation_id.operation_index
                    ],
                    "visible_utf16_index": atom.visible_scalar_index.map(|index| prefix[index]),
                })
            })
            .collect();
        projections.push(serde_json::json!({
            "inline_atoms": atoms,
            "marks": marks,
            "text_id": hex,
            "visible_text": visible,
        }));
    }
    Ok(Value::Array(projections))
}

fn built_from(
    id: &'static str,
    runtime: &collab_runtime::DocumentRuntime,
) -> Result<Built, String> {
    let snapshot = runtime.current_snapshot();
    Ok(Built {
        id,
        state: snapshot
            .canonical_state_bytes()
            .map_err(|error| format!("{id}: state: {error:?}"))?,
        blob: snapshot
            .snapshot_blob_bytes()
            .map_err(|error| format!("{id}: blob: {error:?}"))?,
        text_projections: text_projections(runtime).map_err(|error| format!("{id}: {error}"))?,
    })
}

/// The observer that merges a history. It authors nothing, so it appears in no clock.
const OBSERVER: [u8; 16] = [0xee; 16];

/// `empty-v4`: a new runtime over the official registry, and nothing else.
pub fn build_empty_case() -> Result<Built, String> {
    built_from("empty-v4", &fresh_runtime([0x01; 16]))
}

/// `populated-conflict-v4` (two actors, a real conflict in a dataset cell).
pub fn build_populated_conflict_case() -> Result<Built, String> {
    let history = histories::populated_conflict();
    let executed = histories::execute(&history)?;
    built_from(
        "populated-conflict-v4",
        &histories::merged(&history, &executed, OBSERVER)?,
    )
}

/// `generic-conflict-v4`: concurrent heading level writes and paragraph text insertions.
pub fn build_generic_conflict_case() -> Result<Built, String> {
    let history = histories::generic_conflict();
    let executed = histories::execute(&history)?;
    built_from(
        "generic-conflict-v4",
        &histories::merged(&history, &executed, OBSERVER)?,
    )
}

/// `snapshot-tail-v4`: the snapshot of the prefix (`author`, `base`) is restored, and the `tail`
/// change is applied to the restored runtime. The result equals the merge of the three changes.
pub fn build_snapshot_tail_case() -> Result<Built, String> {
    let history = histories::snapshot_tail();
    let executed = histories::execute(&history)?;
    let prefix = histories::replica(&history, &executed, OBSERVER, &["author", "base"])?;
    let prefix_blob = prefix
        .current_snapshot()
        .snapshot_blob_bytes()
        .map_err(|error| format!("snapshot-tail prefix: {error:?}"))?;
    let snapshot = Snapshot::decode_canonical(&prefix_blob)
        .map_err(|error| format!("snapshot-tail prefix admission: {error:?}"))?;
    let mut restored =
        collab_runtime::DocumentRuntime::from_snapshot(snapshot, ActorId::from_bytes(OBSERVER))
            .map_err(|error| format!("snapshot-tail restore: {error:?}"))?;
    restored
        .apply_change(executed.change("tail")?)
        .map_err(|error| format!("snapshot-tail tail: {error:?}"))?;
    let built = built_from("snapshot-tail-v4", &restored)?;
    let merged = built_from(
        "snapshot-tail-v4",
        &histories::merged(&history, &executed, OBSERVER)?,
    )?;
    if built.state != merged.state {
        return Err("snapshot-tail-v4: snapshot plus tail differs from the merged history".into());
    }
    Ok(built)
}

/// `placed-hierarchy-and-lifecycle-v4`: a container hierarchy with attach, move, detach,
/// tombstone, and restore (see `histories::placed_hierarchy`).
pub fn build_placed_case() -> Result<Built, String> {
    let history = histories::placed_hierarchy()?;
    let executed = histories::execute(&history)?;
    built_from(
        "placed-hierarchy-and-lifecycle-v4",
        &histories::merged(&history, &executed, OBSERVER)?,
    )
}

/// The four placement cases of RM4.6 P2 (see the histories of the same names).
pub fn build_placement_cases() -> Result<Vec<Built>, String> {
    let mut built = Vec::new();
    for (id, history) in [
        (
            "placed-inverted-anchors-v4",
            histories::placed_inverted_anchors()?,
        ),
        (
            "placed-restore-cascade-families-v4",
            histories::placed_restore_cascade_families()?,
        ),
        (
            "placed-root-placeable-refusal-v4",
            histories::placed_root_placeable_refusal()?,
        ),
        (
            "placed-concurrent-undo-redo-v4",
            histories::placed_concurrent_undo_redo()?,
        ),
    ] {
        let executed = histories::execute(&history)?;
        built.push(built_from(
            id,
            &histories::merged(&history, &executed, OBSERVER)?,
        )?);
    }
    Ok(built)
}

/// `supported-profile-aliases-v4`: aliases appended by 131 with a component created by 129.
pub fn build_alias_case() -> Result<Built, String> {
    let history = histories::supported_profile_aliases()?;
    let executed = histories::execute(&history)?;
    built_from(
        "supported-profile-aliases-v4",
        &histories::merged(&history, &executed, OBSERVER)?,
    )
}

/// `inline-atoms-v4` (RM4.7 T2, ADR-0024 decision 1): a root text with a typed U+FFFC, a mention, a
/// date that is then deleted, and an inline equation that a second actor inserts concurrently at the
/// gap of the mention (see `histories::inline_atoms`).
pub fn build_inline_atoms_case() -> Result<Built, String> {
    let history = histories::inline_atoms();
    let executed = histories::execute(&history)?;
    built_from(
        "inline-atoms-v4",
        &histories::merged(&history, &executed, OBSERVER)?,
    )
}

/// The `comments-v4` case: the merged state of the comment history (RM4.8, ADR-0024 decision 5).
pub fn build_comments_case() -> Result<Built, String> {
    let history = histories::comments();
    let executed = histories::execute(&history)?;
    built_from(
        "comments-v4",
        &histories::merged(&history, &executed, OBSERVER)?,
    )
}

/// The number of delivery orders that the check of `rtext-order-v4` runs: the first step is delivered
/// first and the other seven steps are permuted (7! orders).
pub const RTEXT_ORDER_DELIVERY_ORDERS: usize = 5040;

/// `rtext-order-v4` (RM4.7 T3a and T3b, SPEC-005 sections 8, 10, 11, and 13): two root texts with
/// concurrent inserts at one gap, a split run, a delete with concurrent inserts inside its range,
/// causal mark winners, Fixed and Expanding boundaries, two inline atoms of which one is deleted, and
/// two concurrent right siblings whose right origins differ (see `histories::rtext_order`). The base
/// step is delivered first and every permutation of the other seven steps must reach one state.
pub fn build_rtext_order_case() -> Result<Built, String> {
    let history = histories::rtext_order();
    let executed = histories::execute(&history)?;
    let (merged, orders) =
        histories::merged_after_prefix(&history, &executed, OBSERVER, &["base"])?;
    if orders != RTEXT_ORDER_DELIVERY_ORDERS {
        return Err(format!(
            "rtext-order-v4: {orders} delivery orders ran, expected {RTEXT_ORDER_DELIVERY_ORDERS}"
        ));
    }
    built_from("rtext-order-v4", &merged)
}

/// The number of delivery orders that the check of `rtext-order-h1-v4` runs: the first step is
/// delivered first and the other seven steps are permuted (7! orders).
pub const RTEXT_ORDER_H1_DELIVERY_ORDERS: usize = 5040;

/// `rtext-order-h1-v4` (RM4.7 review fix, X2): the history H1 of the RM4.7 review (see
/// `histories::rtext_order_h1`), whose text is `Z0YXPQWE` by SPEC-005 8.2. The first step is delivered
/// first and every permutation of the other seven steps must reach one state.
pub fn build_rtext_order_h1_case() -> Result<Built, String> {
    let history = histories::rtext_order_h1();
    let executed = histories::execute(&history)?;
    let (merged, orders) = histories::merged_after_prefix(&history, &executed, OBSERVER, &["e"])?;
    if orders != RTEXT_ORDER_H1_DELIVERY_ORDERS {
        return Err(format!(
            "rtext-order-h1-v4: {orders} delivery orders ran, expected {RTEXT_ORDER_H1_DELIVERY_ORDERS}"
        ));
    }
    built_from("rtext-order-h1-v4", &merged)
}

/// The number of delivery orders that the check of `rtext-order-h0-v4` runs: the first step is
/// delivered first and the other seven steps are permuted (7! orders).
pub const RTEXT_ORDER_H0_DELIVERY_ORDERS: usize = 5040;

/// `rtext-order-h0-v4` (RM4.7 review fix, X2, planner addition): the smaller history H0 of the review
/// (see `histories::rtext_order_h0`), whose text is `vuyxpqw` by SPEC-005 8.2. The first step is
/// delivered first and every permutation of the other seven steps must reach one state.
pub fn build_rtext_order_h0_case() -> Result<Built, String> {
    let history = histories::rtext_order_h0();
    let executed = histories::execute(&history)?;
    let (merged, orders) =
        histories::merged_after_prefix(&history, &executed, OBSERVER, &["base"])?;
    if orders != RTEXT_ORDER_H0_DELIVERY_ORDERS {
        return Err(format!(
            "rtext-order-h0-v4: {orders} delivery orders ran, expected {RTEXT_ORDER_H0_DELIVERY_ORDERS}"
        ));
    }
    built_from("rtext-order-h0-v4", &merged)
}

/// `multi-head-v4`: two heads, from two concurrent appends applied by a third actor.
pub fn build_multi_head_case() -> Result<Built, String> {
    let history = histories::multi_head()?;
    let executed = histories::execute(&history)?;
    built_from(
        "multi-head-v4",
        &histories::merged(&history, &executed, [0x33; 16])?,
    )
}

/// The rebuilt block-kernel material: the six cases in file order and the placement changes.
#[derive(Clone)]
pub struct KernelBuild {
    pub cases: Vec<Built>,
    pub placement: histories::Executed,
}

impl KernelBuild {
    pub fn case(&self, id: &str) -> Result<&Built, String> {
        self.cases
            .iter()
            .find(|case| case.id == id)
            .ok_or_else(|| format!("no rebuilt case {id}"))
    }
}

/// The rebuilt kernel, computed once per process: the histories are constants, the build is
/// deterministic, and `rtext-order-v4` alone checks 5,040 delivery orders.
pub fn build_kernel() -> Result<KernelBuild, String> {
    static KERNEL: std::sync::OnceLock<Result<KernelBuild, String>> = std::sync::OnceLock::new();
    KERNEL.get_or_init(build_kernel_uncached).clone()
}

fn build_kernel_uncached() -> Result<KernelBuild, String> {
    let mut cases = vec![
        build_empty_case()?,
        build_populated_conflict_case()?,
        build_snapshot_tail_case()?,
        build_placed_case()?,
        build_generic_conflict_case()?,
        build_alias_case()?,
        build_multi_head_case()?,
    ];
    cases.extend(build_placement_cases()?);
    cases.push(build_inline_atoms_case()?);
    cases.push(build_rtext_order_case()?);
    cases.push(build_rtext_order_h1_case()?);
    cases.push(build_rtext_order_h0_case()?);
    cases.push(build_comments_case()?);
    for case in &cases {
        // A rebuilt state needs no migration: it is a fixed point of the shape check.
        if migrate_canonical_state(&case.state)? != case.state {
            return Err(format!(
                "{}: the rebuilt state is not in the current shape",
                case.id
            ));
        }
    }
    let history = histories::placement_vectors()?;
    Ok(KernelBuild {
        cases,
        placement: histories::execute(&history)?,
    })
}

/// Rejection class of a snapshot blob, as the Rust admission reports it.
fn refusal_code(blob: &[u8]) -> Option<String> {
    Snapshot::decode_canonical(blob)
        .err()
        .map(|error| error.code().to_string())
}

/// The changes of the kernel file, in file order, with the history step that authored each and the
/// operation tag that the change carries first. The five placement changes carry one operation 128
/// each; the paragraph and heading creations carry one operation 129 each (the vectors name the
/// identities that the creation derives).
pub const PLACEMENT_VECTORS: [(&str, &str, i64); 7] = [
    ("attach-component-v2", "attach", 128),
    ("move-component-v2", "move", 128),
    ("detach-component-v2", "detach", 128),
    ("tombstone-component-v2", "tombstone", 128),
    ("restore-component-v2", "restore", 128),
    ("create-paragraph-v2", "create-paragraph", 129),
    ("create-heading-v2", "create-heading", 129),
];

/// A rejection of the kernel file: its identifier, the class admission must give, and its blob.
type Rejection = (&'static str, String, Vec<u8>);

/// The twenty-two typed snapshot admission rejections of the kernel file and the class each must give.
/// Each is a mutation of a rebuilt case or a carrier snapshot; the table is the expectation.
fn kernel_rejections(build: &KernelBuild) -> Result<Vec<Rejection>, String> {
    let placed = &build.case("placed-hierarchy-and-lifecycle-v4")?.blob;
    let conflict = build.case("populated-conflict-v4")?;
    // RM4.7 T2 (ADR-0024 decision 1, admission rules of `inlines`): the first entry of the text of
    // `inline-atoms-v4` is rewritten to name the ordinary run that holds "ab", a run whose payload
    // is not exactly one U+FFFC scalar. The list stays sorted and unique, so the only thing wrong
    // with the snapshot is that the entry names an ordinary run.
    let inline_case = build.case("inline-atoms-v4")?;
    let inline_on_ordinary_run = edit_state(&inline_case.blob, |entries| {
        let CborValue::Array(texts) = map_entry_mut(entries, "texts").ok_or("texts")? else {
            return Err("texts must be an array".into());
        };
        let CborValue::Map(text) = texts.first_mut().ok_or("the case holds a text")? else {
            return Err("a text must be a map".into());
        };
        let (runs, _) = unpack_snapshot_text(text)?;
        let first_run = runs.first().ok_or("the text holds a run")?;
        let ordinary_run = oid_cbor(
            first_run.op_id.0,
            i128::from(first_run.op_id.1),
            i128::from(first_run.op_id.2),
        );
        let CborValue::Array(inlines) = map_entry_mut(text, "inlines").ok_or("inlines")? else {
            return Err("inlines must be an array".into());
        };
        let Some(CborValue::Array(entry)) = inlines.first_mut() else {
            return Err("the text holds an inline entry".into());
        };
        entry[0] = ordinary_run;
        Ok(())
    })?;
    // RM4.7 review fix, X3 (SPEC-005 section 5.1): the first run of the text of `rtext-order-h1-v4`
    // whose two origins are atoms has them swapped, so its left origin no longer precedes its right
    // origin. The runs stay sorted and every origin still names an atom of the text, so the only thing
    // wrong with the snapshot is the order of the origins of that run.
    let h1_case = build.case("rtext-order-h1-v4")?;
    let origins_swapped = edit_state(&h1_case.blob, |entries| {
        let CborValue::Array(texts) = map_entry_mut(entries, "texts").ok_or("texts")? else {
            return Err("texts must be an array".into());
        };
        let CborValue::Map(text) = texts.first_mut().ok_or("the case holds a text")? else {
            return Err("a text must be a map".into());
        };
        let (mut runs, deletions) = unpack_snapshot_text(text)?;
        let mut swapped = false;
        for run in &mut runs {
            if matches!(run.left, UnpackedAtomOrigin::Atom(..))
                && matches!(run.right, UnpackedAtomOrigin::Atom(..))
            {
                std::mem::swap(&mut run.left, &mut run.right);
                swapped = true;
                break;
            }
        }
        if !swapped {
            return Err("the text holds no run whose two origins are atoms".into());
        }
        pack_snapshot_text_into(text, &runs, &deletions)
    })?;
    let duplicate_a = derived_definition(("core.paragraph", 1), "example.dup", 1, None)?;
    let duplicate_b = derived_definition(("core.heading", 1), "example.dup", 1, None)?;
    let core_outside = derived_definition(("core.paragraph", 1), "core.example", 1, None)?;
    let wrong_hash_definition = alias_definition("example.paragraph", 2)?;
    let unregistered = edit_state(&conflict.blob, |entries| {
        let CborValue::Array(components) =
            map_entry_mut(entries, "components").ok_or("components")?
        else {
            return Err("components must be an array".into());
        };
        let CborValue::Array(envelope) = &mut components[0] else {
            return Err("envelope".into());
        };
        envelope[2] = cbor_text("missing.component");
        Ok(())
    })?;
    // RM4.8 (ADR-0024 decision 5, rules K5 and K7; ADR-0022 rule R1 and decision 2.3): six
    // mutations of the comment thread of `comments-v4`. The thread is the canonical array
    // [comment-id, anchor, status, messages, quoted-context, created-by]; its messages are those of
    // the actors 0x07 (the creating operation), 0x08, and 0x09, and its status candidates those of
    // 0x08 and 0x09.
    let comments_case = build.case("comments-v4")?;
    let edit_thread = |edit: &dyn Fn(&mut Vec<CborValue>) -> Result<(), String>| {
        edit_state(&comments_case.blob, |entries| {
            let CborValue::Array(comments) =
                map_entry_mut(entries, "comments").ok_or("comments")?
            else {
                return Err("comments is an array".into());
            };
            let Some(CborValue::Array(thread)) = comments.first_mut() else {
                return Err("the case holds a comment thread".into());
            };
            edit(thread)
        })
    };
    let list_of = |value: &mut CborValue, what: &str| -> Result<Vec<CborValue>, String> {
        match value {
            CborValue::Array(items) => Ok(items.clone()),
            _ => Err(format!("{what} is an array")),
        }
    };
    let operation_id = |actor: u8, index: u32| -> Result<CborValue, String> {
        collab_types::OperationId::new(ActorId::from_bytes([actor; 16]), 1, index)
            .map(|id| collab_types::identifier_cbor::operation_id_to_cbor(&id))
            .map_err(|error| format!("{error:?}"))
    };
    // The identity is not the derivation of any message of the thread.
    let comment_identity_not_derived = edit_thread(&|thread| {
        thread[0] = CborValue::Bytes(vec![0x5a; 16]);
        Ok(())
    })?;
    // The messages are not ascending by OperationId.
    let comment_messages_unsorted = edit_thread(&|thread| {
        let mut messages = list_of(&mut thread[3], "messages")?;
        messages.swap(0, 1);
        thread[3] = CborValue::Array(messages);
        Ok(())
    })?;
    // A status candidate is the creating operation, which the other candidate follows.
    let comment_status_comparable = edit_thread(&|thread| {
        let messages = list_of(&mut thread[3], "messages")?;
        let CborValue::Array(first_message) = &messages[0] else {
            return Err("a message is a pair".into());
        };
        let creating = first_message[0].clone();
        let mut status = list_of(&mut thread[2], "status")?;
        let CborValue::Array(candidate) = &mut status[0] else {
            return Err("a status candidate is a pair".into());
        };
        candidate[0] = creating;
        thread[2] = CborValue::Array(status);
        Ok(())
    })?;
    // The last reply is an operation of the concurrent change of actor 0x0a.
    let comment_reply_not_after_thread = edit_thread(&|thread| {
        let mut messages = list_of(&mut thread[3], "messages")?;
        let last = messages.len() - 1;
        let CborValue::Array(message) = &mut messages[last] else {
            return Err("a message is a pair".into());
        };
        message[0] = operation_id(0x0a, 3)?;
        thread[3] = CborValue::Array(messages);
        Ok(())
    })?;
    // The last reply is an operation that the actor clock does not cover.
    let comment_operation_uncovered = edit_thread(&|thread| {
        let mut messages = list_of(&mut thread[3], "messages")?;
        let last = messages.len() - 1;
        let CborValue::Array(message) = &mut messages[last] else {
            return Err("a message is a pair".into());
        };
        message[0] = operation_id(0x0b, 0)?;
        thread[3] = CborValue::Array(messages);
        Ok(())
    })?;
    // The thread is anchored on the root text that the concurrent change of actor 0x0a created.
    let other_text = collab_history::root_text_id_for_create(
        collab_types::OperationId::new(ActorId::from_bytes([0x0a; 16]), 1, 0)
            .map_err(|error| format!("{error:?}"))?,
    )
    .map_err(|error| format!("{error:?}"))?;
    let comment_thread_before_its_text = edit_thread(&|thread| {
        let CborValue::Array(range) = &mut thread[1] else {
            return Err("an anchor range is a pair".into());
        };
        for anchor in range.iter_mut() {
            let CborValue::Array(fields) = anchor else {
                return Err("an anchor is an array".into());
            };
            fields[0] = other_text.to_cbor();
        }
        Ok(())
    })?;
    // The end anchor names the other root text: the two anchors of a thread name one text.
    let comment_anchor_two_texts = edit_thread(&|thread| {
        let CborValue::Array(range) = &mut thread[1] else {
            return Err("an anchor range is a pair".into());
        };
        let CborValue::Array(fields) = &mut range[1] else {
            return Err("an anchor is an array".into());
        };
        fields[0] = other_text.to_cbor();
        Ok(())
    })?;
    // Both anchors name a text that the snapshot does not hold.
    let comment_anchor_unknown_text = edit_thread(&|thread| {
        let CborValue::Array(range) = &mut thread[1] else {
            return Err("an anchor range is a pair".into());
        };
        for anchor in range.iter_mut() {
            let CborValue::Array(fields) = anchor else {
                return Err("an anchor is an array".into());
            };
            fields[0] = CborValue::Bytes(vec![0x5b; 16]);
        }
        Ok(())
    })?;
    Ok(vec![
        (
            "unsorted-placement-log-v4",
            "InvalidComponentPlacement".into(),
            placed_state_mutation(placed, "unsorted-log")?,
        ),
        (
            "unknown-component-in-placement-log-v4",
            "InvalidComponentPlacement".into(),
            placed_state_mutation(placed, "unknown-component")?,
        ),
        (
            "mismatched-placement-states-v4",
            "InvalidComponentPlacement".into(),
            placed_state_mutation(placed, "mismatched-states")?,
        ),
        (
            "uncovered-placement-operation-v4",
            "InvalidComponentPlacement".into(),
            placed_state_mutation(placed, "uncovered-operation")?,
        ),
        (
            "orphan-root-binding-v4",
            "OwnershipConflict".into(),
            placed_state_mutation(placed, "orphan-root-binding")?,
        ),
        (
            "unregistered-definition-v4",
            "UnsupportedComponentVersion".into(),
            unregistered,
        ),
        (
            // A current-shape registry whose unsupported profile arrives through a carrier change
            // of CARRIER_ACTOR, with a recomputed hash.
            "unsupported-profile-v4",
            "UnsupportedStateProfile".into(),
            carrier_snapshot(CARRIER_ACTOR, &[unsupported_definition()?], &[], false)?.blob,
        ),
        (
            "uncovered-dependency-placed-v4",
            "InvalidSnapshot".into(),
            placed_mutation(placed, "uncovered-dependency")?,
        ),
        (
            "self-dependency-cycle-placed-v4",
            // Planner ruling 6 of RM4.6 P2: a dependency cycle is the wrapper's ActorClock before
            // any kernel reduction, so a placed snapshot reports InvalidSnapshot like an unplaced one.
            "InvalidSnapshot".into(),
            placed_mutation(placed, "self-dependency-cycle")?,
        ),
        (
            "duplicate-key-without-diagnostic-v4",
            "InvalidComponentDefinition".into(),
            carrier_snapshot([0xb3; 16], &[duplicate_a, duplicate_b], &[], false)?.blob,
        ),
        (
            "core-type-outside-official-v4",
            "InvalidComponentDefinition".into(),
            carrier_snapshot([0xb4; 16], &[core_outside], &[], false)?.blob,
        ),
        (
            "wrong-definition-hash-v4",
            "InvalidComponentDefinition".into(),
            carrier_snapshot([0xb5; 16], &[wrong_hash_definition], &[], true)?.blob,
        ),
        (
            "inline-entry-names-an-ordinary-run-v4",
            "Structural".into(),
            inline_on_ordinary_run,
        ),
        (
            "text-run-origins-swapped-v4",
            "Structural".into(),
            origins_swapped,
        ),
        (
            "comment-identity-not-derived-v4",
            "InvalidSnapshot".into(),
            comment_identity_not_derived,
        ),
        (
            "comment-messages-unsorted-v4",
            "Structural".into(),
            comment_messages_unsorted,
        ),
        (
            "comment-status-comparable-v4",
            "InvalidSnapshot".into(),
            comment_status_comparable,
        ),
        (
            "comment-reply-not-after-thread-v4",
            "InvalidSnapshot".into(),
            comment_reply_not_after_thread,
        ),
        (
            "comment-operation-uncovered-v4",
            "InvalidSnapshot".into(),
            comment_operation_uncovered,
        ),
        (
            "comment-thread-before-its-text-v4",
            "InvalidSnapshot".into(),
            comment_thread_before_its_text,
        ),
        (
            "comment-anchor-two-texts-v4",
            "InvalidRange".into(),
            comment_anchor_two_texts,
        ),
        (
            "comment-anchor-unknown-text-v4",
            "InvalidSnapshot".into(),
            comment_anchor_unknown_text,
        ),
    ])
}

fn reads_file(path: &Path) -> Result<(String, Value), String> {
    let raw = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let root: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    Ok((raw, root))
}

fn pretty(root: &Value) -> Result<String, String> {
    Ok(format!(
        "{}\n",
        serde_json::to_string_pretty(root).map_err(|e| e.to_string())?
    ))
}

/// The old and new value of one field of one case, for the regeneration record.
fn report_move(what: &str, field: &str, old: &Value, new: &str) {
    let old = old.as_str().unwrap_or("<absent>");
    if old != new {
        println!("{what}: {field} {old} -> {new}");
    }
}

/// The rebuilt block-kernel file (ruling K1): six cases from histories, the five placement
/// changes from the placement history, the nine frames from their scenario, and the twelve
/// rejections as mutations of the rebuilt cases. Returns the rendered file and the rebuilt
/// material. Nothing is written here.
pub fn block_kernel_output(path: &Path) -> Result<(String, KernelBuild), String> {
    let (_, old) = reads_file(path)?;
    let build = build_kernel()?;
    let official_sha = hex_string(&collab_snapshot::kernel::official_registry_sha256());
    let old_case = |id: &str| -> Value {
        old["cases"]
            .as_array()
            .and_then(|cases| cases.iter().find(|case| case["id"] == id))
            .cloned()
            .unwrap_or(Value::Null)
    };

    let mut cases = Vec::new();
    let mut room_state_hash = [0u8; 32];
    for built in &build.cases {
        let id = built.id;
        let snapshot =
            Snapshot::decode_canonical(&built.blob).map_err(|error| format!("{id}: {error:?}"))?;
        if snapshot
            .canonical_state_bytes()
            .map_err(|e| format!("{id}: {e:?}"))?
            != built.state
        {
            return Err(format!("{id}: the blob does not hold the built state"));
        }
        let registry = snapshot
            .component_kernel()
            .registry()
            .canonical_bytes()
            .map_err(|e| format!("{id}: {e:?}"))?;
        let kernel_hash = snapshot
            .state_hash()
            .map_err(|e| format!("{id}: {e:?}"))?
            .to_hex();
        let blob_hash = snapshot
            .snapshot_blob_hash()
            .map_err(|e| format!("{id}: {e:?}"))?
            .to_hex();
        let previous = old_case(id);
        report_move(
            id,
            "kernel_state_hash",
            &previous["kernel_state_hash"],
            &kernel_hash,
        );
        report_move(
            id,
            "snapshot_blob_hash",
            &previous["snapshot_blob_hash"],
            &blob_hash,
        );
        if id == "placed-hierarchy-and-lifecycle-v4" {
            room_state_hash = hex_to_bytes(&kernel_hash)
                .try_into()
                .map_err(|_| "kernel state hash must be 32 bytes".to_string())?;
        }
        let mut entry = serde_json::Map::new();
        entry.insert(
            "canonical_state_hex".into(),
            Value::String(hex_string(&built.state)),
        );
        if id == "multi-head-v4" {
            // The frontier preimage is the sorted heads, which the oracle recomputes.
            let decoded = decode_canonical(&built.state).map_err(|e| format!("{id}: {e:?}"))?;
            let CborValue::Map(fields) = &decoded else {
                return Err("state must be a map".into());
            };
            let heads = match fields
                .iter()
                .find(|(key, _)| matches!(key, CborValue::Text(t) if t == "heads"))
            {
                Some((_, CborValue::Array(items))) => items
                    .iter()
                    .map(|item| match item {
                        CborValue::Bytes(bytes) => Ok(Value::String(hex_string(bytes))),
                        _ => Err("head must be bytes".to_string()),
                    })
                    .collect::<Result<Vec<Value>, String>>()?,
                _ => return Err("state lacks heads".into()),
            };
            if heads.len() < 2 {
                return Err("multi-head golden must carry at least two heads".into());
            }
            let frontier = snapshot
                .frontier_hash()
                .map_err(|e| format!("{id}: {e:?}"))?
                .to_hex();
            println!("{id}: {} heads, frontier_hash {frontier}", heads.len());
            entry.insert("frontier_hash".into(), Value::String(frontier));
            entry.insert("heads".into(), Value::Array(heads));
        }
        entry.insert("id".into(), Value::String(id.into()));
        entry.insert("kernel_state_hash".into(), Value::String(kernel_hash));
        entry.insert("registry_hash".into(), Value::String(official_sha.clone()));
        entry.insert("registry_hex".into(), Value::String(hex_string(&registry)));
        entry.insert("snapshot_blob_hash".into(), Value::String(blob_hash));
        entry.insert(
            "snapshot_blob_hex".into(),
            Value::String(hex_string(&built.blob)),
        );
        entry.insert("text_projections".into(), built.text_projections.clone());
        cases.push(Value::Object(entry));
    }

    // The placement and creation changes: the single-operation changes of the placement history.
    let mut changes = Vec::new();
    for (id, step, tag) in PLACEMENT_VECTORS {
        let bytes = build.placement.change(step)?;
        let change_id = build.placement.change_id(step)?.to_hex();
        println!("{id}: change {change_id} ({} bytes)", bytes.len());
        let mut entry = serde_json::json!({
            "canonical_cbor_hex": hex_string(bytes),
            "change_id": change_id,
            "id": id,
            "tag": tag,
        });
        if tag == 129 {
            // The identities that the creating operation derives (ADR-0022 decision 2.1).
            let label = if step == "create-paragraph" {
                "child"
            } else {
                "heading"
            };
            entry["derived"] = serde_json::json!({
                "component_id_hex": hex_string(build.placement.component(label)?.as_bytes()),
                "owned_text_ids": {"text": hex_string(build.placement.text(label)?.as_bytes())},
            });
        }
        changes.push(entry);
    }

    let frames: Vec<Value> = block_kernel_frames(room_state_hash)?
        .into_iter()
        .map(|(id, bytes)| {
            println!("{id}: frame {} bytes", bytes.len());
            serde_json::json!({"canonical_cbor_hex": hex_string(&bytes), "id": id})
        })
        .collect();

    let mut rejections = Vec::new();
    for (id, error, blob) in kernel_rejections(&build)? {
        let refusal = refusal_code(&blob);
        if refusal.as_deref() != Some(error.as_str()) {
            return Err(format!(
                "{id}: admission gives {refusal:?}, the vector expects {error}"
            ));
        }
        println!("{id}: refused with {error} (blob {} bytes)", blob.len());
        rejections.push(
            serde_json::json!({"error": error, "id": id, "snapshot_blob_hex": hex_string(&blob)}),
        );
    }

    let mut root = old;
    root["cases"] = Value::Array(cases);
    root["changes"] = Value::Array(changes);
    root["frames"] = Value::Array(frames);
    root["rejections"] = Value::Array(rejections);
    Ok((pretty(&root)?, build))
}

/// The minimal `core.generic.v1` definition that the operation 129 vector pins (RM4.5 R1): one
/// replicated text state field, and no slots, commands, anchors, or capabilities.
fn contract_card_hash() -> Result<[u8; 32], String> {
    let text = |value: &str| CanonicalValue::Text(value.into());
    let entry = |name: &str, value: CanonicalValue| (text(name), value);
    let title = CanonicalValue::Map(vec![
        entry("kind", text("profile_state")),
        entry("state_class", text("replicated")),
        entry("required", CanonicalValue::Bool(true)),
        entry("immutable", CanonicalValue::Bool(false)),
        entry(
            "value_schema",
            CanonicalValue::Map(vec![
                entry("type", text("text")),
                entry("max_bytes", CanonicalValue::Int(64)),
            ]),
        ),
    ]);
    let manifest = CanonicalValue::Map(vec![
        entry("manifest_format", CanonicalValue::Int(1)),
        entry("type_id", text("com.example.card")),
        entry("schema_version", CanonicalValue::Int(1)),
        entry("state_profile", text("core.generic.v1")),
        entry(
            "fields",
            CanonicalValue::Map(vec![
                entry("title", title),
                entry(
                    "body",
                    CanonicalValue::Map(vec![
                        entry("kind", text("owned_resource")),
                        entry("state_class", text("replicated")),
                        entry("required", CanonicalValue::Bool(true)),
                        entry("primitive", text("RText")),
                        entry("text_policy", text("rich")),
                    ]),
                ),
            ]),
        ),
        entry("slots", CanonicalValue::Map(Vec::new())),
        entry("commands", CanonicalValue::Array(Vec::new())),
        entry("anchors", CanonicalValue::Array(Vec::new())),
        entry("capabilities", CanonicalValue::Array(Vec::new())),
        entry("migration_policy", text("explicit_only")),
    ]);
    collab_snapshot::kernel::ComponentDefinition::from_manifest(manifest)
        .map(|definition| definition.hash())
        .map_err(|error| format!("card definition: {error:?}"))
}

/// Contract goldens: the nine frames from their scenario, and the operation vectors (RM4.4
/// item G). The operation 129 and 130 vectors are appended when absent, and the 131 vector is rebuilt.
pub fn contract_goldens_output(path: &Path) -> Result<String, String> {
    use collab_history::{ChangeBody, ChangeBodyInit};
    use collab_types::{
        ActorId, ChangeMetadata, DocumentId, Operation, RegistryAppend, ScopeId, TransactionId,
    };
    let (raw, mut root) = reads_file(path)?;
    if pretty(&root)? != raw {
        return Err(format!(
            "{}: unmodified render differs from the file",
            path.display()
        ));
    }
    let frames = contract_frames()?;
    let frame_entries = root["frames"]
        .as_array_mut()
        .ok_or("frames must be an array")?;
    for frame in frame_entries.iter_mut() {
        let id = text_of(&frame["id"], "frame id")?;
        let (_, _, bytes) = frames
            .iter()
            .find(|(name, _, _)| *name == id)
            .ok_or_else(|| format!("no contract frame {id}"))?;
        let old = text_of(&frame["canonical_cbor_hex"], "frame")?;
        let new = hex_string(bytes);
        if old != new {
            println!(
                "contract frame {id}: {} -> {} bytes",
                old.len() / 2,
                bytes.len()
            );
        }
        frame["canonical_cbor_hex"] = Value::String(new);
    }
    for (id, tag, bytes) in &frames {
        if !frame_entries.iter().any(|frame| frame["id"] == *id) {
            let new = hex_string(bytes);
            println!("contract frame {id}: added {} bytes", bytes.len());
            frame_entries.push(serde_json::json!({
                "canonical_cbor_hex": new,
                "id": *id,
                "tag": *tag
            }));
        }
    }
    let operations = root["operations"]
        .as_array_mut()
        .ok_or("operations must be an array")?;
    // RM4.5 R3: operations 96 and 112 to 115 are removed without a reader (ADR-0022 decision 1),
    // so their vectors leave the file (the removed tags are contract rejections instead). The
    // remaining vectors keep the actor sequence they were authored with.
    let before = operations.len();
    operations.retain(|operation| {
        operation["tag"]
            .as_u64()
            .is_some_and(|tag| collab_types::CHANGE_BODY_OPERATION_TAGS.contains(&tag))
    });
    if operations.len() != before {
        println!(
            "contract operations: {} vector(s) of removed operations dropped",
            before - operations.len()
        );
    }
    // RM4.5 R3: the comment-create vector is rebuilt in place from the reference. The payload
    // carries no identity (ADR-0022 rule I1), so the old bytes cannot be decoded as an operation.
    {
        let position = operations
            .iter()
            .position(|operation| operation["id"] == "comment-create")
            .ok_or("the contract goldens hold a comment-create vector")?;
        let old = hex_to_bytes(&text_of(
            &operations[position]["canonical_cbor_hex"],
            "comment-create vector",
        )?);
        let CborValue::Array(old_body) = decode_canonical(&old).map_err(|e| format!("{e:?}"))?
        else {
            return Err("a change body is an array".into());
        };
        let CborValue::Int(sequence) = old_body[4] else {
            return Err("the actor sequence is an integer".into());
        };
        let anchor = collab_types::TextAnchor {
            text_id: collab_types::TextId::from_bytes([4; 16]),
            left: collab_types::AtomRef::Start,
            right: collab_types::AtomRef::End,
            association: collab_types::AnchorAssociation::AfterConcurrent,
        };
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
            actor_sequence: u64::try_from(sequence).map_err(|e| format!("{e:?}"))?,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([8; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::CommentCreate(collab_types::CommentCreate {
                anchor: collab_types::TextRange {
                    start: anchor,
                    end: collab_types::TextAnchor {
                        association: collab_types::AnchorAssociation::BeforeConcurrent,
                        ..anchor
                    },
                },
                status: collab_types::CommentStatus::Open,
                message: collab_types::CommentMessage {
                    author: collab_types::MetadataValue::Text("agent".into()),
                    body: "note".into(),
                },
                quoted_context: None,
                created_by: collab_types::MetadataValue::Text("agent".into()),
            })],
        })
        .map_err(|error| format!("80 body: {error:?}"))?;
        let bytes = body
            .canonical_bytes()
            .map_err(|error| format!("80 encode: {error:?}"))?;
        println!("comment-create: operation 80 vector, {} bytes", bytes.len());
        let creating = collab_types::OperationId::new(
            ActorId::from_bytes([3; 16]),
            u64::try_from(sequence).map_err(|e| format!("{e:?}"))?,
            0,
        )
        .map_err(|error| format!("80 operation id: {error:?}"))?;
        let comment = collab_history::comment_id_for_create(creating)
            .map_err(|error| format!("80 comment id: {error:?}"))?;
        operations[position]["canonical_cbor_hex"] = Value::String(hex_string(&bytes));
        operations[position]["derived"] =
            serde_json::json!({"comment_id_hex": hex_string(comment.as_bytes())});
    }
    // RM4.7 T1 (ADR-0024 decision 3, rules M1 and M2): the text-mark-span vector carries the bare
    // key "bold", which the mark catalog refuses, so the old bytes cannot be decoded as a change
    // any more. The vector is migrated in place on its CBOR tree: the key becomes core.bold and
    // nothing else changes. The result is decoded again as a change, so the catalog admits it. A
    // vector that already holds a catalog key is left as it is.
    {
        let position = operations
            .iter()
            .position(|operation| operation["id"] == "text-mark-span")
            .ok_or("the contract goldens hold a text-mark-span vector")?;
        let old = hex_to_bytes(&text_of(
            &operations[position]["canonical_cbor_hex"],
            "text-mark-span vector",
        )?);
        let CborValue::Array(mut body) = decode_canonical(&old).map_err(|e| format!("{e:?}"))?
        else {
            return Err("a change body is an array".into());
        };
        let CborValue::Array(operation_list) = &mut body[8] else {
            return Err("the operations of a change body are an array".into());
        };
        let CborValue::Array(operation) = &mut operation_list[0] else {
            return Err("an operation is an array".into());
        };
        let CborValue::Array(payload) = &mut operation[1] else {
            return Err("the payload of operation 34 is an array".into());
        };
        if payload[3] == CborValue::Text("bold".into()) {
            payload[3] = CborValue::Text("core.bold".into());
            let bytes = encode(&CborValue::Array(body)).map_err(|e| format!("{e:?}"))?;
            collab_history::ChangeBody::decode_canonical(&bytes)
                .map_err(|error| format!("34 migrated body: {error:?}"))?;
            println!(
                "text-mark-span: operation 34 vector migrated to core.bold, {} -> {} bytes",
                old.len(),
                bytes.len()
            );
            operations[position]["canonical_cbor_hex"] = Value::String(hex_string(&bytes));
        }
    }
    // RM4.5 R1: operations 129 and 130 (ADR-0022 decisions 2 and 3). The 129 pins the minimal card
    // definition of contract_card_manifest by its definition hash; the 130 writes a map register.
    if !operations
        .iter()
        .any(|operation| operation["id"] == "component-create")
    {
        let created = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
            actor_sequence: operations.len() as u64 + 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([8; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::ComponentCreate(collab_types::ComponentCreate {
                definition: collab_types::PinnedDefinitionKey {
                    type_id: "com.example.card".into(),
                    schema_version: 1,
                    definition_hash: contract_card_hash()?,
                },
                initial_fields: BTreeMap::from([(
                    "title".to_owned(),
                    CanonicalValue::Text("Hello".into()),
                )]),
                references: BTreeMap::new(),
            })],
        })
        .map_err(|error| format!("129 body: {error:?}"))?;
        let bytes = created
            .canonical_bytes()
            .map_err(|error| format!("129 encode: {error:?}"))?;
        println!(
            "component-create: operation 129 vector, {} bytes",
            bytes.len()
        );
        let creating = collab_types::OperationId::new(
            ActorId::from_bytes([3; 16]),
            operations.len() as u64 + 1,
            0,
        )
        .map_err(|error| format!("129 operation id: {error:?}"))?;
        let component = collab_history::component_id_for_create(creating)
            .map_err(|error| format!("129 component id: {error:?}"))?;
        let body = collab_history::owned_text_id_for_create(creating, "body")
            .map_err(|error| format!("129 owned text id: {error:?}"))?;
        operations.push(serde_json::json!({
            "canonical_cbor_hex": hex_string(&bytes),
            "id": "component-create",
            "tag": 129,
            "derived": {
                "component_id_hex": hex_string(component.as_bytes()),
                "owned_text_ids": {"body": hex_string(body.as_bytes())}
            }
        }));
    }
    if !operations
        .iter()
        .any(|operation| operation["id"] == "component-set-field")
    {
        let written = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
            actor_sequence: operations.len() as u64 + 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([8; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::ComponentSetField(
                collab_types::ComponentSetField {
                    component_id: collab_types::ComponentId::from_bytes([4; 16]),
                    field: "tags".into(),
                    key: Some("urgent".into()),
                    value: collab_types::MarkValue::Set(CanonicalValue::Int(3)),
                },
            )],
        })
        .map_err(|error| format!("130 body: {error:?}"))?;
        let bytes = written
            .canonical_bytes()
            .map_err(|error| format!("130 encode: {error:?}"))?;
        println!(
            "component-set-field: operation 130 vector, {} bytes",
            bytes.len()
        );
        operations.push(serde_json::json!({"canonical_cbor_hex": hex_string(&bytes), "id": "component-set-field", "tag": 130}));
    }
    // RM4.6 P1: operation 36 (ADR-0022 decision 2.3, RT1). The payload is empty; the vector pins
    // the root text identity that the creating operation derives.
    if !operations
        .iter()
        .any(|operation| operation["id"] == "root-text-create")
    {
        let sequence = operations.len() as u64 + 1;
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
            actor_sequence: sequence,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([8; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::RootTextCreate],
        })
        .map_err(|error| format!("36 body: {error:?}"))?;
        let bytes = body
            .canonical_bytes()
            .map_err(|error| format!("36 encode: {error:?}"))?;
        println!(
            "root-text-create: operation 36 vector, {} bytes",
            bytes.len()
        );
        let creating = collab_types::OperationId::new(ActorId::from_bytes([3; 16]), sequence, 0)
            .map_err(|error| format!("36 operation id: {error:?}"))?;
        let root_text = collab_history::root_text_id_for_create(creating)
            .map_err(|error| format!("36 root text id: {error:?}"))?;
        operations.push(serde_json::json!({
            "canonical_cbor_hex": hex_string(&bytes),
            "id": "root-text-create",
            "tag": 36,
            "derived": {"root_text_id_hex": hex_string(root_text.as_bytes())}
        }));
    }
    // RM4.7 T2: operation 35 (ADR-0024 decision 1). One inline atom, a mention, at the start of a
    // text that the change does not create (the vector pins the wire shape, not the admission). The
    // vector takes the first free actor sequence after the vectors above and is rebuilt in place on
    // every run.
    {
        let sequence = 15;
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
            actor_sequence: sequence,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([8; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::TextInsertInline(
                collab_types::TextInsertInline {
                    text_id: collab_types::TextId::from_bytes([4; 16]),
                    left_origin: collab_types::AtomRef::Start,
                    right_origin: collab_types::AtomRef::End,
                    kind: collab_types::inline_catalog::InlineKind::Mention,
                    value: CanonicalValue::Map(vec![
                        (
                            CanonicalValue::Text("ref".into()),
                            CanonicalValue::Text("user:1".into()),
                        ),
                        (
                            CanonicalValue::Text("label".into()),
                            CanonicalValue::Text("Ada".into()),
                        ),
                    ]),
                },
            )],
        })
        .map_err(|error| format!("35 body: {error:?}"))?;
        let bytes = body
            .canonical_bytes()
            .map_err(|error| format!("35 encode: {error:?}"))?;
        println!(
            "text-insert-inline: operation 35 vector, {} bytes",
            bytes.len()
        );
        let rebuilt = serde_json::json!({"canonical_cbor_hex": hex_string(&bytes), "id": "text-insert-inline", "tag": 35});
        match operations
            .iter()
            .position(|operation| operation["id"] == "text-insert-inline")
        {
            Some(position) => operations[position] = rebuilt,
            None => operations.push(rebuilt),
        }
    }
    // RM4.8 K1c1 (ADR-0024 decision 5): the operation 81 and 82 vectors, rebuilt on every run. They
    // took the first free actor sequences after the existing vectors (16 and 17).
    for (id, tag, sequence, operation) in [
        (
            "comment-append-message",
            81u64,
            16u64,
            Operation::CommentAppendMessage(collab_types::CommentAppendMessage {
                comment_id: collab_types::CommentId::from_bytes([7; 16]),
                message: collab_types::CommentMessage {
                    author: collab_types::MetadataValue::Text("agent".into()),
                    body: "reply".into(),
                },
            }),
        ),
        (
            "comment-set-status",
            82u64,
            17u64,
            Operation::CommentSetStatus(collab_types::CommentSetStatus {
                comment_id: collab_types::CommentId::from_bytes([7; 16]),
                status: collab_types::CommentStatus::Resolved,
            }),
        ),
    ] {
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
            actor_sequence: sequence,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([8; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![operation],
        })
        .map_err(|error| format!("{tag} body: {error:?}"))?;
        let bytes = body
            .canonical_bytes()
            .map_err(|error| format!("{tag} encode: {error:?}"))?;
        println!("{id}: operation {tag} vector, {} bytes", bytes.len());
        let rebuilt =
            serde_json::json!({"canonical_cbor_hex": hex_string(&bytes), "id": id, "tag": tag});
        match operations
            .iter()
            .position(|operation| operation["id"] == id)
        {
            Some(position) => operations[position] = rebuilt,
            None => operations.push(rebuilt),
        }
    }
    // Wave 1 (ADR-0027): operation 132 (scope-policy-set), rebuilt on every run at sequence 18.
    {
        let sequence = 18u64;
        let policy = sample_scope_policy();
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
            actor_sequence: sequence,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([8; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::ScopePolicySet(policy)],
        })
        .map_err(|error| format!("132 body: {error:?}"))?;
        let bytes = body
            .canonical_bytes()
            .map_err(|error| format!("132 encode: {error:?}"))?;
        println!(
            "scope-policy-set: operation 132 vector, {} bytes",
            bytes.len()
        );
        let rebuilt = serde_json::json!({
            "canonical_cbor_hex": hex_string(&bytes),
            "id": "scope-policy-set",
            "tag": 132
        });
        match operations
            .iter()
            .position(|operation| operation["id"] == "scope-policy-set")
        {
            Some(position) => operations[position] = rebuilt,
            None => operations.push(rebuilt),
        }
    }
    // The vectors list the operations in the order of the registered tags.
    operations.sort_by_key(|operation| operation["tag"].as_u64().unwrap_or(u64::MAX));
    // The 131 carries an alias definition, so it follows the profile set of the reference runtime
    // and is rebuilt in place on every run (RM4.5 R2c), not kept when present.
    {
        let existing = operations
            .iter()
            .position(|operation| operation["id"] == "registry-append");
        // The vector keeps the actor sequence it was authored with (the removal of operations 96
        // and 112 to 115 shifts its position but does not renumber it).
        let sequence = match existing {
            Some(position) => {
                let old = hex_to_bytes(&text_of(
                    &operations[position]["canonical_cbor_hex"],
                    "registry-append vector",
                )?);
                let CborValue::Array(old_body) =
                    decode_canonical(&old).map_err(|e| format!("{e:?}"))?
                else {
                    return Err("a change body is an array".into());
                };
                let CborValue::Int(sequence) = old_body[4] else {
                    return Err("the actor sequence is an integer".into());
                };
                u64::try_from(sequence).map_err(|e| format!("{e:?}"))?
            }
            None => operations.len() as u64 + 1,
        };
        let definition = alias_definition("example.chart-view", 1)?;
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
            actor_sequence: sequence,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([8; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::RegistryAppend(RegistryAppend {
                definitions: vec![definition],
            })],
        })
        .map_err(|error| format!("131 body: {error:?}"))?;
        let bytes = body
            .canonical_bytes()
            .map_err(|error| format!("131 encode: {error:?}"))?;
        println!(
            "registry-append: operation 131 vector, {} bytes",
            bytes.len()
        );
        let rebuilt = serde_json::json!({"canonical_cbor_hex": hex_string(&bytes), "id": "registry-append", "tag": 131});
        match existing {
            Some(position) => operations[position] = rebuilt,
            None => operations.push(rebuilt),
        }
    }
    pretty(&root)
}

// ---------------------------------------------------------------------------------------------
// Binary-v1 snapshots and replays

/// One connector digest of a binary-v1 entry, in the order of connector-digests-v1.json, with the
/// post-state that the digest was computed from (RM4.7 T3b): the snapshot blob of the runtime whose
/// state hash is pinned, and the text whose visible text is pinned (`None` when the state holds no
/// text). Every digest pins one state: the visible text and the state hash are the ones of that state
/// (RM4.7 review fix, X7: the undo digest used to pair the text after the undo with the hash after the
/// later delete).
#[derive(Clone, Debug)]
pub struct DigestValue {
    pub id: String,
    pub kind: &'static str,
    pub visible_text: String,
    pub state_hash_hex: String,
    pub snapshot_blob: Vec<u8>,
    pub visible_text_id: Option<collab_types::TextId>,
}

/// The text projections of the state that a snapshot blob holds, as the Rust reference gives them: the
/// blob is admitted and restored into a runtime, which answers the query functions (RM4.7 T3b).
pub fn blob_text_projections(blob: &[u8]) -> Result<Value, String> {
    let snapshot =
        Snapshot::decode_canonical(blob).map_err(|error| format!("blob admission: {error:?}"))?;
    let runtime =
        collab_runtime::DocumentRuntime::from_snapshot(snapshot, ActorId::from_bytes(OBSERVER))
            .map_err(|error| format!("blob restore: {error:?}"))?;
    text_projections(&runtime)
}

/// A post-state of a replay vector: the snapshot blob of `runtime` as hex and the projection of each
/// text, recorded at the moment the vector pins `pinned_hash`. It refuses when the admitted blob does
/// not report that hash (so a blob taken one step early or late cannot be filed under the pin) and
/// when the projections of the restored blob differ from those of the live runtime.
fn post_state(
    what: &str,
    runtime: &collab_runtime::DocumentRuntime,
    pinned_hash: &str,
) -> Result<(Vec<u8>, Value), String> {
    let blob = runtime
        .current_snapshot()
        .snapshot_blob_bytes()
        .map_err(|error| format!("{what}: blob: {error:?}"))?;
    let admitted =
        Snapshot::decode_canonical(&blob).map_err(|error| format!("{what}: {error:?}"))?;
    let hash = admitted
        .state_hash()
        .map_err(|error| format!("{what}: {error:?}"))?
        .to_hex();
    if hash != pinned_hash {
        return Err(format!(
            "{what}: the recorded blob has state hash {hash}, the vector pins {pinned_hash}"
        ));
    }
    let live = text_projections(runtime)?;
    if blob_text_projections(&blob)? != live {
        return Err(format!(
            "{what}: the projections of the restored blob differ from those of the live runtime"
        ));
    }
    Ok((blob, live))
}

/// Writes the post-state fields of a replay entry: `post_snapshot_blob_hex` and `post_text_projections`
/// when the entry pins one hash, and `<pin>_snapshot_blob_hex` and `<pin>_text_projections` for each
/// pinned hash of an entry that pins several. The report names the size, not the bytes.
fn put_post_state(
    entry: &mut Value,
    what: &str,
    pin_field: Option<&str>,
    state: &(Vec<u8>, Value),
) {
    let (blob_field, projection_field) = match pin_field {
        None => (
            "post_snapshot_blob_hex".to_string(),
            "post_text_projections".to_string(),
        ),
        Some(pin) => (
            format!("{pin}_snapshot_blob_hex"),
            format!("{pin}_text_projections"),
        ),
    };
    let blob = string_value(hex_string(&state.0));
    if entry[&blob_field] != blob {
        println!("{what}: {blob_field} set ({} bytes)", state.0.len());
    }
    entry[&blob_field] = blob;
    if entry[&projection_field] != state.1 {
        println!("{what}: {projection_field} set");
    }
    entry[&projection_field] = state.1.clone();
}

pub struct BinaryReplays {
    pub digests: Vec<DigestValue>,
}

/// The actor that authors the command base.
const COMMAND_BASE_ACTOR: [u8; 16] = [0x01; 16];

/// The command-vector base document (ruling K1): one change of actor 0x01 that creates a paragraph
/// (operations 129 and 128), creates a root text (operation 36) that it writes and marks, and
/// creates a dataset, a table view, a chart view, and two cells. Every later command vector applies
/// one command to a replica of it, and names the root text that the base creates.
pub fn build_command_base() -> Result<collab_runtime::DocumentRuntime, String> {
    use crate::vector_command::{execute_vector, VectorCommand};
    use collab_runtime::sugar::{BlockPlacer, TextBlockKind};
    use collab_types::{
        Command, DatasetCellValue, DatasetField, DatasetFieldType, MarkBoundaryMode,
        TransactionMetadata,
    };
    let mut runtime = crate::runtime_for_actor(ActorId::from_bytes(COMMAND_BASE_ACTOR));
    // One transaction executed step by step: the dataset is created by the transaction, so its
    // derived identity (ADR-0022 decision 2.1) is read from the step result.
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .map_err(|error| format!("command base: {error:?}"))?;
    let mut placer =
        BlockPlacer::new(&runtime).map_err(|error| format!("command base: {error:?}"))?;
    let mut step = |runtime: &mut collab_runtime::DocumentRuntime,
                    command: VectorCommand|
     -> Result<collab_types::CommandResult, String> {
        execute_vector(runtime, handle, &mut placer, &command)
            .map_err(|error| format!("command base: {error:?}"))
    };
    step(
        &mut runtime,
        VectorCommand::TextBlock {
            kind: TextBlockKind::Paragraph,
            block_index: 0,
        },
    )?;
    let text_id = match step(&mut runtime, Command::CreateRootText.into())?
        .created
        .as_slice()
    {
        [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
        other => {
            return Err(format!(
                "a root text creation reports one root text: {other:?}"
            ))
        }
    };
    step(
        &mut runtime,
        Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "alpha👋beta".into(),
        }
        .into(),
    )?;
    step(
        &mut runtime,
        Command::SetMark {
            text_id,
            start_scalar: 0,
            end_scalar: 5,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        }
        .into(),
    )?;
    let created = step(
        &mut runtime,
        VectorCommand::Dataset {
            fields: vec![
                DatasetField {
                    field_id: "name".into(),
                    field_type: DatasetFieldType::Text,
                },
                DatasetField {
                    field_id: "score".into(),
                    field_type: DatasetFieldType::Int,
                },
            ],
        },
    )?;
    let collab_types::CreatedIdentity::Component(dataset_id) = created.created[0] else {
        return Err("a dataset creation reports its component first".into());
    };
    step(&mut runtime, VectorCommand::TableView { dataset_id })?;
    step(
        &mut runtime,
        VectorCommand::ChartView {
            dataset_id,
            label_field_id: "name".into(),
            value_field_id: "score".into(),
        },
    )?;
    step(
        &mut runtime,
        VectorCommand::DatasetCell {
            dataset_id,
            row_id: "row-1".into(),
            field_id: "name".into(),
            value: DatasetCellValue::Text("Ada".into()),
        },
    )?;
    step(
        &mut runtime,
        VectorCommand::DatasetCell {
            dataset_id,
            row_id: "row-1".into(),
            field_id: "score".into(),
            value: DatasetCellValue::Int(9),
        },
    )?;
    runtime
        .commit(handle)
        .map_err(|error| format!("command base: {error:?}"))?;
    Ok(runtime)
}

/// Sets `entry[field]` to `new`, reporting the move from the old value.
fn put(entry: &mut Value, what: &str, field: &str, new: Value) {
    if entry[field] != new {
        println!("{what}: {field} {} -> {}", entry[field], new);
    }
    entry[field] = new;
}

fn string_value(text: impl Into<String>) -> Value {
    Value::String(text.into())
}

/// Replays the binary-v1 vectors through the reference runtime and writes every derived value of
/// the file: the two snapshots, the command base and its ten cases, the transaction lifecycle, the
/// anchor vector, and the undo vector. Returns the connector digests of the fifteen entries.
pub fn binary_replays(root: &mut Value) -> Result<BinaryReplays, String> {
    use crate::vector_command::{execute_vector, transact_vectors, VectorCommand};
    use collab_history::encode_text_anchor_v1;
    use collab_runtime::sugar::{BlockPlacer, TextBlockKind};
    use collab_types::{
        AnchorAssociation, CanonicalValue as Canon, ChangeId, Command, MarkBoundaryMode, Patch,
        TransactionMetadata,
    };
    let mut digests = Vec::new();
    let patches_hex = |patches: &[Patch]| -> Result<String, String> {
        Ok(hex_string(
            &Patch::encode_list_v1(patches).map_err(|error| format!("{error:?}"))?,
        ))
    };

    // The two snapshots: an empty runtime and the populated document.
    let base_actor = crate::actor("00000000000000000000000000000001");
    let empty_runtime = crate::runtime_for_actor(base_actor);
    let populated = crate::build_populated_golden_document();
    let pop_text = crate::populated_text_id(&populated);
    for (id, runtime, digest_id) in [
        ("empty", &empty_runtime, "empty-runtime"),
        ("populated", &populated, "populated-authoring"),
    ] {
        let snapshot = runtime.current_snapshot();
        let blob = snapshot
            .snapshot_blob_bytes()
            .map_err(|error| format!("{id}: {error:?}"))?;
        let admitted =
            Snapshot::decode_canonical(&blob).map_err(|error| format!("{id}: {error:?}"))?;
        let entry = root["snapshots"]
            .as_array_mut()
            .and_then(|items| items.iter_mut().find(|item| item["id"] == id))
            .ok_or_else(|| format!("no snapshot {id}"))?;
        let what = format!("snapshot {id}");
        if id == "populated" {
            put(
                entry,
                &what,
                "description",
                string_value(
                    "Snapshot of build_populated_golden_document(): one paragraph (a core.paragraph@1 \
                     component whose identity and owned text are derived by the creating operation, \
                     and whose owned text stays empty), one root text that an explicit operation 36 \
                     creates (ADR-0022 decision 2.3) with two insertion runs and one deletion \
                     interval (visible text XYcd), one anchored comment on that text, one dataset \
                     with causal register cells, and one table view and one chart view over it.",
                ),
            );
        }
        put(
            entry,
            &what,
            "snapshot_blob_hex",
            string_value(hex_string(&blob)),
        );
        put(
            entry,
            &what,
            "kernel_state_hash",
            string_value(
                admitted
                    .state_hash()
                    .map_err(|e| format!("{e:?}"))?
                    .to_hex(),
            ),
        );
        put(
            entry,
            &what,
            "view_hash",
            string_value(admitted.view_hash().map_err(|e| format!("{e:?}"))?.to_hex()),
        );
        put(
            entry,
            &what,
            "frontier_hash",
            string_value(
                admitted
                    .frontier_hash()
                    .map_err(|e| format!("{e:?}"))?
                    .to_hex(),
            ),
        );
        put(
            entry,
            &what,
            "snapshot_blob_hash",
            string_value(
                admitted
                    .snapshot_blob_hash()
                    .map_err(|e| format!("{e:?}"))?
                    .to_hex(),
            ),
        );
        put(entry, &what, "text_projections", text_projections(runtime)?);
        digests.push(DigestValue {
            id: digest_id.into(),
            kind: "binary-v1-snapshot",
            visible_text: runtime.visible_text(pop_text),
            state_hash_hex: runtime.state_hash().map_err(|e| format!("{e:?}"))?.to_hex(),
            snapshot_blob: blob.clone(),
            visible_text_id: (id == "populated").then_some(pop_text),
        });
    }

    // Command vectors: the rebuilt base, one transaction per case.
    let base_runtime = build_command_base()?;
    let base_blob = base_runtime
        .current_snapshot()
        .snapshot_blob_bytes()
        .map_err(|error| format!("base blob: {error:?}"))?;
    let base =
        Snapshot::decode_canonical(&base_blob).map_err(|error| format!("base: {error:?}"))?;
    let command_actor = actor_of(&text_of(&root["command_vectors"]["actor_id"], "actor_id")?)?;
    // The command vectors name the root text that the base creates; its identity is derived.
    let command_text = crate::populated_text_id(&base_runtime);
    put(
        &mut root["command_vectors"],
        "command base",
        "text_id",
        string_value(hex_string(command_text.as_bytes())),
    );
    put(
        &mut root["command_vectors"],
        "command base",
        "base_snapshot_blob_hex",
        string_value(hex_string(&base_blob)),
    );
    put(
        &mut root["command_vectors"],
        "command base",
        "base_kernel_state_hash",
        string_value(base.state_hash().map_err(|e| format!("{e:?}"))?.to_hex()),
    );
    let case_ids: Vec<String> = root["command_vectors"]["cases"]
        .as_array()
        .ok_or("command cases")?
        .iter()
        .map(|case| text_of(&case["id"], "case id"))
        .collect::<Result<_, _>>()?;
    for id in case_ids {
        let mut runtime =
            collab_runtime::DocumentRuntime::from_snapshot(base.clone(), command_actor)
                .map_err(|error| format!("{id}: {error:?}"))?;
        let command = crate::command_for_golden_id(&id, &runtime);
        let result = transact_vectors(&mut runtime, TransactionMetadata::default(), &[command])
            .map_err(|error| format!("{id}: {error:?}"))?;
        let entry = root["command_vectors"]["cases"]
            .as_array_mut()
            .and_then(|cases| cases.iter_mut().find(|case| case["id"] == id.as_str()))
            .ok_or_else(|| format!("no command case {id}"))?;
        let what = format!("command {id}");
        let state = post_state(&what, &runtime, &result.state_hash.to_hex())?;
        put_post_state(entry, &what, None, &state);
        put(
            entry,
            &what,
            "change_id",
            string_value(result.change_id.to_hex()),
        );
        put(
            entry,
            &what,
            "outbound_change_cbor_hex",
            string_value(hex_string(&result.outbound_change)),
        );
        put(
            entry,
            &what,
            "patches_cbor_hex",
            string_value(patches_hex(&result.patches)?),
        );
        put(
            entry,
            &what,
            "post_kernel_state_hash",
            string_value(result.state_hash.to_hex()),
        );
        digests.push(DigestValue {
            id,
            kind: "binary-v1-command",
            visible_text: runtime.visible_text(command_text),
            state_hash_hex: result.state_hash.to_hex(),
            snapshot_blob: state.0,
            visible_text_id: Some(command_text),
        });
    }

    // Transaction lifecycle. Step 0 creates the root text (operation 36) and reports its identity;
    // the heading is created by operations 129 and 128; the later steps write the root text.
    let tx_id = text_of(&root["transaction_lifecycle"][0]["id"], "tx id")?;
    let mut tx_rt = crate::runtime_for_actor(actor_of(&text_of(
        &root["transaction_lifecycle"][0]["actor_id"],
        "tx actor",
    )?)?);
    let tx_initial = tx_rt.state_hash().map_err(|e| format!("{e:?}"))?.to_hex();
    let initial_state = post_state("transaction initial", &tx_rt, &tx_initial)?;
    let tx = tx_rt
        .begin_transaction(TransactionMetadata::default())
        .map_err(|e| format!("{e:?}"))?;
    let mut tx_placer = BlockPlacer::new(&tx_rt).map_err(|e| format!("{e:?}"))?;
    let step0 = tx_rt
        .execute(tx, Command::CreateRootText)
        .map_err(|e| format!("{e:?}"))?;
    let tx_text = match step0.created.as_slice() {
        [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
        other => {
            return Err(format!(
                "a root text creation reports one root text: {other:?}"
            ))
        }
    };
    if !step0.patches.is_empty() {
        return Err(format!("{tx_id}: an empty root text shows no patch"));
    }
    let step1 = execute_vector(
        &mut tx_rt,
        tx,
        &mut tx_placer,
        &VectorCommand::TextBlock {
            kind: TextBlockKind::Heading { level: 1 },
            block_index: 0,
        },
    )
    .map_err(|e| format!("{e:?}"))?;
    let step2 = tx_rt
        .execute(
            tx,
            Command::InsertText {
                text_id: tx_text,
                scalar_index: 0,
                text: "Hi🌍!".into(),
            },
        )
        .map_err(|e| format!("{e:?}"))?;
    let step3 = tx_rt.execute(
        tx,
        Command::DeleteText {
            text_id: tx_text,
            start_scalar: 2,
            end_scalar: 99,
        },
    );
    if step3.err() != Some(collab_types::CollabError::InvalidRange) {
        return Err(format!("{tx_id}: step 3 must fail with InvalidRange"));
    }
    let step4 = tx_rt
        .execute(
            tx,
            Command::SetMark {
                text_id: tx_text,
                start_scalar: 0,
                end_scalar: 3,
                key: "core.bold".into(),
                value: Canon::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        )
        .map_err(|e| format!("{e:?}"))?;
    let committed = tx_rt.commit(tx).map_err(|e| format!("{e:?}"))?;
    let commit_state = post_state(
        "transaction post-commit",
        &tx_rt,
        &committed.state_hash.to_hex(),
    )?;
    let post_commit_visible = tx_rt.visible_text(tx_text);
    let failed = tx_rt.transact(
        TransactionMetadata::default(),
        &[
            Command::InsertText {
                text_id: tx_text,
                scalar_index: 4,
                text: " NO".into(),
            },
            Command::DeleteText {
                text_id: tx_text,
                start_scalar: 0,
                end_scalar: 99,
            },
        ],
    );
    if failed.err() != Some(collab_types::CollabError::InvalidRange) {
        return Err(format!(
            "{tx_id}: the failed transact must fail with InvalidRange"
        ));
    }
    let followup = tx_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: tx_text,
                scalar_index: 4,
                text: "?".into(),
            }],
        )
        .map_err(|e| format!("{e:?}"))?;
    let followup_state = post_state(
        "transaction post-followup",
        &tx_rt,
        &followup.state_hash.to_hex(),
    )?;
    let tx_visible = tx_rt.visible_text(tx_text);
    let tx_state = tx_rt.state_hash().map_err(|e| format!("{e:?}"))?.to_hex();
    {
        let entry = &mut root["transaction_lifecycle"][0];
        let what = format!("transaction {tx_id}");
        put_post_state(
            entry,
            &what,
            Some("initial_kernel_state_hash"),
            &initial_state,
        );
        put_post_state(
            entry,
            &what,
            Some("post_commit_kernel_state_hash"),
            &commit_state,
        );
        put_post_state(
            entry,
            &what,
            Some("post_followup_kernel_state_hash"),
            &followup_state,
        );
        put(
            entry,
            &what,
            "text_id",
            string_value(hex_string(tx_text.as_bytes())),
        );
        put(
            entry,
            &what,
            "initial_kernel_state_hash",
            string_value(tx_initial),
        );
        put(
            entry,
            &what,
            "step_1_patches_cbor_hex",
            string_value(patches_hex(&step1.patches)?),
        );
        put(
            entry,
            &what,
            "step_2_patches_cbor_hex",
            string_value(patches_hex(&step2.patches)?),
        );
        put(
            entry,
            &what,
            "step_4_patches_cbor_hex",
            string_value(patches_hex(&step4.patches)?),
        );
        put(
            entry,
            &what,
            "committed_change_id",
            string_value(committed.change_id.to_hex()),
        );
        put(
            entry,
            &what,
            "committed_outbound_change_cbor_hex",
            string_value(hex_string(&committed.outbound_change)),
        );
        put(
            entry,
            &what,
            "committed_patches_cbor_hex",
            string_value(patches_hex(&committed.patches)?),
        );
        put(
            entry,
            &what,
            "post_commit_kernel_state_hash",
            string_value(committed.state_hash.to_hex()),
        );
        put(
            entry,
            &what,
            "post_commit_visible_text",
            string_value(post_commit_visible),
        );
        put(
            entry,
            &what,
            "followup_change_id",
            string_value(followup.change_id.to_hex()),
        );
        put(
            entry,
            &what,
            "followup_outbound_change_cbor_hex",
            string_value(hex_string(&followup.outbound_change)),
        );
        put(
            entry,
            &what,
            "followup_patches_cbor_hex",
            string_value(patches_hex(&followup.patches)?),
        );
        put(
            entry,
            &what,
            "post_followup_kernel_state_hash",
            string_value(followup.state_hash.to_hex()),
        );
        put(
            entry,
            &what,
            "post_followup_visible_text",
            string_value(tx_visible.clone()),
        );
    }
    digests.push(DigestValue {
        id: tx_id.clone(),
        kind: "binary-v1-transaction",
        visible_text: tx_visible,
        state_hash_hex: tx_state,
        snapshot_blob: followup_state.0.clone(),
        visible_text_id: Some(tx_text),
    });

    // Anchors: actor 1 authors the base text, actor 2 applies it and authors a concurrent insert
    // and a concurrent delete, which actor 1 then applies while four anchors track the text.
    let anchor_id = text_of(&root["anchor_vectors"][0]["id"], "anchor id")?;
    let anchor_actor = actor_of(&text_of(&root["anchor_vectors"][0]["actor_1_id"], "a1")?)?;
    // The base change of actor 1 creates the root text and fills it (ADR-0022 decision 2.3); the
    // identity derives from the first operation of that change.
    let a_text = collab_history::root_text_id_for_create(
        collab_types::OperationId::new(anchor_actor, 1, 0).map_err(|e| format!("{e:?}"))?,
    )
    .map_err(|e| format!("{e:?}"))?;
    let mut a1 = crate::runtime_for_actor(anchor_actor);
    let mut a2 = crate::runtime_for_actor(actor_of(&text_of(
        &root["anchor_vectors"][0]["actor_2_id"],
        "a2",
    )?)?);
    let a_base = a1
        .transact(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id: a_text,
                    scalar_index: 0,
                    text: "ab👋cd".into(),
                },
            ],
        )
        .map_err(|e| format!("{e:?}"))?;
    if a_base.created != vec![collab_types::CreatedIdentity::RootText(a_text)] {
        return Err(format!(
            "{anchor_id}: the base creates the derived root text"
        ));
    }
    let anchor_base_state = post_state("anchor base", &a1, &a_base.state_hash.to_hex())?;
    a2.apply_change(&a_base.outbound_change)
        .map_err(|e| format!("{e:?}"))?;
    let insert_change = a2
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: a_text,
                scalar_index: 3,
                text: "XY".into(),
            }],
        )
        .map_err(|e| format!("{e:?}"))?;
    let delete_change = a2
        .transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id: a_text,
                start_scalar: 0,
                end_scalar: 2,
            }],
        )
        .map_err(|e| format!("{e:?}"))?;
    let anchors = [
        a1.anchor_at(a_text, 0, AnchorAssociation::AfterConcurrent)
            .map_err(|e| format!("{e:?}"))?,
        a1.anchor_at(a_text, 3, AnchorAssociation::BeforeConcurrent)
            .map_err(|e| format!("{e:?}"))?,
        a1.anchor_at(a_text, 3, AnchorAssociation::AfterConcurrent)
            .map_err(|e| format!("{e:?}"))?,
        a1.anchor_at(a_text, 5, AnchorAssociation::BeforeConcurrent)
            .map_err(|e| format!("{e:?}"))?,
    ];
    let resolved = |runtime: &collab_runtime::DocumentRuntime| -> Result<Value, String> {
        let mut values = Vec::new();
        for anchor in &anchors {
            values.push(Value::from(
                runtime
                    .resolve_anchor(anchor)
                    .map_err(|e| format!("{e:?}"))? as u64,
            ));
        }
        Ok(Value::Array(values))
    };
    let initial_resolved = resolved(&a1)?;
    let ins = a1
        .apply_change(&insert_change.outbound_change)
        .map_err(|e| format!("{e:?}"))?;
    let post_insert_resolved = resolved(&a1)?;
    let anchor_insert_state = post_state("anchor post-insert", &a1, &ins.state_hash.to_hex())?;
    let post_insert_visible = a1.visible_text(a_text);
    let del = a1
        .apply_change(&delete_change.outbound_change)
        .map_err(|e| format!("{e:?}"))?;
    let post_delete_resolved = resolved(&a1)?;
    let anchor_delete_state = post_state("anchor post-delete", &a1, &del.state_hash.to_hex())?;
    let anchor_visible = a1.visible_text(a_text);
    let anchor_state = a1.state_hash().map_err(|e| format!("{e:?}"))?.to_hex();
    {
        let entry = &mut root["anchor_vectors"][0];
        let what = format!("anchor {anchor_id}");
        put_post_state(
            entry,
            &what,
            Some("base_kernel_state_hash"),
            &anchor_base_state,
        );
        put_post_state(
            entry,
            &what,
            Some("post_insert_kernel_state_hash"),
            &anchor_insert_state,
        );
        put_post_state(
            entry,
            &what,
            Some("post_delete_kernel_state_hash"),
            &anchor_delete_state,
        );
        put(
            entry,
            &what,
            "text_id",
            string_value(hex_string(a_text.as_bytes())),
        );
        put(
            entry,
            &what,
            "base_change_id",
            string_value(a_base.change_id.to_hex()),
        );
        put(
            entry,
            &what,
            "base_change_cbor_hex",
            string_value(hex_string(&a_base.outbound_change)),
        );
        put(
            entry,
            &what,
            "base_patches_cbor_hex",
            string_value(patches_hex(&a_base.patches)?),
        );
        put(
            entry,
            &what,
            "base_kernel_state_hash",
            string_value(a_base.state_hash.to_hex()),
        );
        for (field, anchor) in [
            ("start_anchor_cbor_hex", &anchors[0]),
            ("gap_before_anchor_cbor_hex", &anchors[1]),
            ("gap_after_anchor_cbor_hex", &anchors[2]),
            ("end_anchor_cbor_hex", &anchors[3]),
        ] {
            put(
                entry,
                &what,
                field,
                string_value(hex_string(
                    &encode_text_anchor_v1(anchor).map_err(|e| format!("{e:?}"))?,
                )),
            );
        }
        put(entry, &what, "initial_resolved", initial_resolved);
        put(
            entry,
            &what,
            "concurrent_insert_change_id",
            string_value(insert_change.change_id.to_hex()),
        );
        put(
            entry,
            &what,
            "concurrent_insert_change_cbor_hex",
            string_value(hex_string(&insert_change.outbound_change)),
        );
        put(
            entry,
            &what,
            "concurrent_insert_apply_patches_cbor_hex",
            string_value(patches_hex(&ins.patches)?),
        );
        put(
            entry,
            &what,
            "post_insert_kernel_state_hash",
            string_value(ins.state_hash.to_hex()),
        );
        put(
            entry,
            &what,
            "post_insert_visible_text",
            string_value(post_insert_visible),
        );
        put(entry, &what, "post_insert_resolved", post_insert_resolved);
        put(
            entry,
            &what,
            "concurrent_delete_change_id",
            string_value(delete_change.change_id.to_hex()),
        );
        put(
            entry,
            &what,
            "concurrent_delete_change_cbor_hex",
            string_value(hex_string(&delete_change.outbound_change)),
        );
        put(
            entry,
            &what,
            "concurrent_delete_apply_patches_cbor_hex",
            string_value(patches_hex(&del.patches)?),
        );
        put(
            entry,
            &what,
            "post_delete_kernel_state_hash",
            string_value(del.state_hash.to_hex()),
        );
        put(
            entry,
            &what,
            "post_delete_visible_text",
            string_value(anchor_visible.clone()),
        );
        put(entry, &what, "post_delete_resolved", post_delete_resolved);
    }
    digests.push(DigestValue {
        id: anchor_id.clone(),
        kind: "binary-v1-anchor",
        visible_text: anchor_visible,
        state_hash_hex: anchor_state,
        snapshot_blob: anchor_delete_state.0.clone(),
        visible_text_id: Some(a_text),
    });

    // Undo.
    let undo_id = text_of(&root["undo_vectors"][0]["id"], "undo id")?;
    let undo_actor = actor_of(&text_of(
        &root["undo_vectors"][0]["actor_id"],
        "undo actor",
    )?)?;
    // The first change creates the root text and fills it (ADR-0022 decision 2.3).
    let u_text = collab_history::root_text_id_for_create(
        collab_types::OperationId::new(undo_actor, 1, 0).map_err(|e| format!("{e:?}"))?,
    )
    .map_err(|e| format!("{e:?}"))?;
    let mut u_rt = crate::runtime_for_actor(undo_actor);
    let insert = |scalar: usize, text: &str| Command::InsertText {
        text_id: u_text,
        scalar_index: scalar,
        text: text.into(),
    };
    let u1 = u_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateRootText, insert(0, "Hello ")],
        )
        .map_err(|e| format!("{e:?}"))?;
    if u1.created != vec![collab_types::CreatedIdentity::RootText(u_text)] {
        return Err(format!(
            "{undo_id}: the first change creates the derived root text"
        ));
    }
    let u1_state = post_state("undo setup_insert", &u_rt, &u1.state_hash.to_hex())?;
    let u2 = u_rt
        .transact(TransactionMetadata::default(), &[insert(6, "brave ")])
        .map_err(|e| format!("{e:?}"))?;
    let u2_state = post_state("undo target_insert", &u_rt, &u2.state_hash.to_hex())?;
    let u3 = u_rt
        .transact(TransactionMetadata::default(), &[insert(12, "world")])
        .map_err(|e| format!("{e:?}"))?;
    let u3_state = post_state("undo later_insert", &u_rt, &u3.state_hash.to_hex())?;
    let target: ChangeId = u2.change_id;
    let undo_res = u_rt
        .undo_change(target, TransactionMetadata::default())
        .map_err(|e| format!("{e:?}"))?;
    let undo_state = post_state("undo undo", &u_rt, &undo_res.state_hash.to_hex())?;
    let visible_after_undo = u_rt.visible_text(u_text);
    let u_del = u_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id: u_text,
                start_scalar: 5,
                end_scalar: 11,
            }],
        )
        .map_err(|e| format!("{e:?}"))?;
    let u_del_state = post_state(
        "undo unsupported_delete_target",
        &u_rt,
        &u_del.state_hash.to_hex(),
    )?;
    if u_rt
        .undo_change(u_del.change_id, TransactionMetadata::default())
        .is_ok()
    {
        return Err(format!("{undo_id}: undo of a delete must be refused"));
    }
    let u_state = u_rt.state_hash().map_err(|e| format!("{e:?}"))?.to_hex();
    put(
        &mut root["undo_vectors"][0],
        &format!("undo {undo_id}"),
        "text_id",
        string_value(hex_string(u_text.as_bytes())),
    );
    for (step, result, state) in [
        ("setup_insert", &u1, &u1_state),
        ("target_insert", &u2, &u2_state),
        ("later_insert", &u3, &u3_state),
        ("undo", &undo_res, &undo_state),
        ("unsupported_delete_target", &u_del, &u_del_state),
    ] {
        let entry = &mut root["undo_vectors"][0][step];
        let what = format!("undo {undo_id}/{step}");
        put_post_state(entry, &what, None, state);
        put(
            entry,
            &what,
            "change_id",
            string_value(result.change_id.to_hex()),
        );
        put(
            entry,
            &what,
            "outbound_change_cbor_hex",
            string_value(hex_string(&result.outbound_change)),
        );
        put(
            entry,
            &what,
            "patches_cbor_hex",
            string_value(patches_hex(&result.patches)?),
        );
        put(
            entry,
            &what,
            "post_kernel_state_hash",
            string_value(result.state_hash.to_hex()),
        );
    }
    {
        let entry = &mut root["undo_vectors"][0]["undo"];
        let what = format!("undo {undo_id}/undo");
        put(
            entry,
            &what,
            "target_change_id",
            string_value(target.to_hex()),
        );
        put(
            entry,
            &what,
            "post_visible_text",
            string_value(visible_after_undo.clone()),
        );
    }
    // The digest pins one state, the state after the later delete: the text and the hash are both
    // taken there (RM4.7 review fix, X7). The text after the undo is the vector's own expectation
    // (`post_visible_text` of the undo step above).
    digests.push(DigestValue {
        id: undo_id.clone(),
        kind: "binary-v1-undo",
        visible_text: u_rt.visible_text(u_text),
        state_hash_hex: u_state,
        snapshot_blob: u_del_state.0.clone(),
        visible_text_id: Some(u_text),
    });
    Ok(BinaryReplays { digests })
}

/// Binary-v1 goldens: snapshots, command base and post-state hashes, and the transaction, anchor,
/// and undo vectors, all replayed through the reference runtime (ruling K1). Returns the rendered
/// file and the replayed digests.
pub fn binary_output(path: &Path) -> Result<(String, BinaryReplays), String> {
    let (_, mut root) = reads_file(path)?;
    let replays = binary_replays(&mut root)?;
    Ok((pretty(&root)?, replays))
}

/// Connector pin (RM4.4 run 6): the fourteen abstract digests and the fifteen binary-v1 digests in
/// the order of the F1 runner.
pub fn connector_output(
    path: &Path,
    abstract_digests: &[crate::ConnectorVectorDigest],
    replays: &BinaryReplays,
) -> Result<String, String> {
    let (_, mut root) = reads_file(path)?;
    let mut digests = Vec::new();
    for digest in abstract_digests {
        digests.push(serde_json::json!({"id": digest.id, "kind": digest.kind, "visibleText": digest.visible_text, "stateHashHex": digest.state_hash_hex}));
    }
    for digest in &replays.digests {
        digests.push(serde_json::json!({"id": digest.id, "kind": digest.kind, "visibleText": digest.visible_text, "stateHashHex": digest.state_hash_hex}));
    }
    if digests.len() != 29 {
        return Err(format!(
            "connector pin must hold 29 digests, found {}",
            digests.len()
        ));
    }
    for (index, digest) in digests.iter().enumerate() {
        let old = root["digests"]
            .as_array()
            .and_then(|items| items.get(index))
            .map(|item| item["stateHashHex"].clone());
        if old.as_ref() != Some(&digest["stateHashHex"]) {
            println!(
                "connector {} {}: {:?} -> {}",
                index, digest["id"], old, digest["stateHashHex"]
            );
        }
    }
    root["digests"] = Value::Array(digests);
    pretty(&root)
}

/// One entry of `connector-digest-states-v1.json`: the post-state of a digest, checked against the
/// digest before it is written. The blob must report the state hash of the digest, and the text that
/// the digest names must show the visible text of the digest in that same state.
fn digest_state_entry(
    id: &str,
    kind: &str,
    visible_text: &str,
    state_hash_hex: &str,
    blob: &[u8],
    text_id: Option<collab_types::TextId>,
) -> Result<Value, String> {
    let restored = |bytes: &[u8]| -> Result<collab_runtime::DocumentRuntime, String> {
        let snapshot = Snapshot::decode_canonical(bytes)
            .map_err(|error| format!("{id}: blob admission: {error:?}"))?;
        collab_runtime::DocumentRuntime::from_snapshot(snapshot, ActorId::from_bytes(OBSERVER))
            .map_err(|error| format!("{id}: blob restore: {error:?}"))
    };
    let hash = restored(blob)?
        .state_hash()
        .map_err(|error| format!("{id}: {error:?}"))?
        .to_hex();
    if hash != state_hash_hex {
        return Err(format!(
            "{id}: the recorded state has hash {hash}, the digest pins {state_hash_hex}"
        ));
    }
    let shown = match text_id {
        Some(text) => restored(blob)?.visible_text(text),
        None => String::new(),
    };
    if shown != visible_text {
        return Err(format!(
            "{id}: the state shows {shown:?}, the digest pins {visible_text:?}"
        ));
    }
    let mut entry = serde_json::Map::new();
    entry.insert("id".into(), Value::String(id.into()));
    entry.insert("kind".into(), Value::String(kind.into()));
    entry.insert("snapshot_blob_hex".into(), Value::String(hex_string(blob)));
    entry.insert(
        "visible_text_id".into(),
        text_id.map_or(Value::Null, |text| Value::String(text.to_hex())),
    );
    entry.insert("text_projections".into(), blob_text_projections(blob)?);
    Ok(Value::Object(entry))
}

/// `connector-digest-states-v1.json` (RM4.7 T3b): the post-state behind each of the 29 connector
/// digests, in the order of connector-digests-v1.json, taken by the runner that computes the digests
/// (the fourteen abstract ones, then the fifteen binary-v1 ones). Nothing here reads a pin.
pub fn connector_states_output(
    abstract_runs: &[(crate::ConnectorVectorDigest, crate::ConnectorState)],
    replays: &BinaryReplays,
) -> Result<String, String> {
    let mut states = Vec::new();
    for (digest, state) in abstract_runs {
        states.push(digest_state_entry(
            &digest.id,
            &digest.kind,
            &digest.visible_text,
            &digest.state_hash_hex,
            &state.snapshot_blob,
            state.visible_text_id,
        )?);
    }
    for digest in &replays.digests {
        states.push(digest_state_entry(
            &digest.id,
            digest.kind,
            &digest.visible_text,
            &digest.state_hash_hex,
            &digest.snapshot_blob,
            digest.visible_text_id,
        )?);
    }
    if states.len() != 29 {
        return Err(format!(
            "connector states must hold 29 entries, found {}",
            states.len()
        ));
    }
    pretty(&serde_json::json!({
        "format_version": 1,
        "kind": "connector-digest-state-vectors",
        "note": "The post-state behind each of the 29 connector digests of connector-digests-v1.json, in the same order (RM4.7 T3b): the snapshot blob of the state whose hash the digest pins, the text whose visible text it pins (null when the state holds no text), and the text projections that the Rust reference gives for that state. The oracle admits each blob, recomputes the kernel state hash and the visible text, and compares both with the digest. Every digest pins one state, so the visible text is the one of the recorded state (RM4.7 review fix, X7: the digest of the undo vector is the state after the later delete). Tests never write this file; only the regenerator does.",
        "states": states,
    }))
}

fn frame_payload_replaced(frame: &[u8], index: usize, value: CborValue) -> Result<Vec<u8>, String> {
    let mut decoded = decode_canonical(frame).map_err(|error| format!("frame: {error:?}"))?;
    let CborValue::Map(envelope) = &mut decoded else {
        return Err("frame must be a map".into());
    };
    let CborValue::Array(fields) =
        map_entry_mut(envelope, "payload").ok_or("frame lacks payload")?
    else {
        return Err("payload must be an array".into());
    };
    fields[index] = value;
    encode(&decoded).map_err(|error| format!("frame encode: {error:?}"))
}

/// The payload shapes that the retired reader of each removed operation accepted (ADR-0022
/// decision 1): operation 96 (text block), 112 (dataset), 113 (dataset cell), 114 (table view),
/// and 115 (chart view).
fn removed_operation_payloads() -> Vec<(i128, CborValue)> {
    let id16 = |byte: u8| CborValue::Bytes(vec![byte; 16]);
    let int = CborValue::Int;
    let text = |value: &str| CborValue::Text(value.into());
    vec![
        (
            96,
            CborValue::Array(vec![
                id16(5),
                id16(4),
                CborValue::Array(vec![int(0)]),
                CborValue::Array(vec![int(0)]),
                CborValue::Array(vec![int(1)]),
            ]),
        ),
        (
            112,
            CborValue::Array(vec![
                id16(6),
                CborValue::Array(vec![CborValue::Array(vec![
                    text("name"),
                    CborValue::Array(vec![int(0)]),
                ])]),
            ]),
        ),
        (
            113,
            CborValue::Array(vec![
                id16(6),
                text("row-1"),
                text("name"),
                CborValue::Array(vec![int(0), text("Ada")]),
            ]),
        ),
        (114, CborValue::Array(vec![id16(5), id16(6)])),
        (
            115,
            CborValue::Array(vec![id16(5), id16(6), text("name"), text("value")]),
        ),
    ]
}

/// A rejection of the contract-rejections file: identifier, rule, artifact version, layer,
/// expected error class, stage, and bytes.
type ContractRejection = (
    &'static str,
    &'static str,
    i128,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    Vec<u8>,
);

/// One contract rejection for each removed operation tag. Each is checked against the reference
/// decoder, which must refuse it as an unknown operation tag (a structural refusal).
fn removed_operation_rejections() -> Result<Vec<ContractRejection>, String> {
    let ids = [
        (96, "change-removed-operation-tag-96"),
        (112, "change-removed-operation-tag-112"),
        (113, "change-removed-operation-tag-113"),
        (114, "change-removed-operation-tag-114"),
        (115, "change-removed-operation-tag-115"),
    ];
    let mut cases = Vec::new();
    for (tag, payload) in removed_operation_payloads() {
        let id = ids
            .iter()
            .find(|(candidate, _)| *candidate == tag)
            .map(|(_, id)| *id)
            .ok_or_else(|| format!("no rejection identifier for tag {tag}"))?;
        let bytes = encode(&CborValue::Array(vec![
            CborValue::Int(2),
            CborValue::Bytes(vec![1; 16]),
            CborValue::Bytes(vec![2; 16]),
            CborValue::Bytes(vec![3; 16]),
            CborValue::Int(1),
            CborValue::Array(Vec::new()),
            CborValue::Bytes(vec![8; 16]),
            CborValue::Map(Vec::new()),
            CborValue::Array(vec![CborValue::Array(vec![CborValue::Int(tag), payload])]),
        ]))
        .map_err(|error| format!("{id}: {error:?}"))?;
        match collab_history::ChangeBody::decode_canonical(&bytes) {
            Err(collab_types::CollabError::Structural(message))
                if message == "unknown operation opcode" => {}
            other => {
                return Err(format!(
                    "{id}: the reference must refuse the removed tag as an unknown operation \
                     opcode, got {other:?}"
                ))
            }
        }
        cases.push((id, "change-body", 2, "schema", None, None, bytes));
    }
    Ok(cases)
}

/// A canonical change of `actor` (sequence 1, no dependencies) that holds `operations`. Nothing
/// here is admitted.
fn operations_change(
    actor: [u8; 16],
    operations: Vec<collab_types::Operation>,
) -> Result<Vec<u8>, String> {
    use collab_history::{ChangeBody, ChangeBodyInit};
    use collab_types::{ChangeMetadata, TransactionId};
    ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: ActorId::from_bytes(actor),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::from_bytes([0xb3; 16]),
        metadata: ChangeMetadata::default(),
        operations,
    })
    .map_err(|error| format!("operations body: {error:?}"))?
    .canonical_bytes()
    .map_err(|error| format!("operations encode: {error:?}"))
}

/// The G3 literal negative vectors of the generic operations (ADR-0022 decision 12, RM4.5 review
/// fix F1): a 129 whose definition is not in the causal past, a 129 that carries an identity field,
/// a 130 with Clear on a required field, and a 130 whose key does not match its field kind (a key
/// on a state field, and no key on a map field). Each is one change of one actor with no
/// dependencies, so its causal past is empty and the oracle decides it from the bytes. The
/// reference must refuse each, at the layer and with the class that the case records; a vector
/// that the reference admits is an error.
fn generic_operation_rejections() -> Result<Vec<ContractRejection>, String> {
    use collab_types::{
        ComponentCreate, ComponentSetField, MarkValue, Operation, PinnedDefinitionKey,
    };
    let actor = [0xc1; 16];
    let created_at = collab_types::OperationId::new(ActorId::from_bytes(actor), 1, 0)
        .map_err(|error| format!("{error:?}"))?;
    let component = collab_history::component_id_for_create(created_at)
        .map_err(|error| format!("{error:?}"))?;
    let heading = official_pinned_key("core.heading")?;
    let dataset = official_pinned_key("core.dataset")?;
    let heading_creation = Operation::ComponentCreate(ComponentCreate {
        definition: heading.clone(),
        initial_fields: BTreeMap::from([("level".to_owned(), CanonicalValue::Int(1))]),
        references: BTreeMap::new(),
    });
    let write = |field: &str, key: Option<&str>, value: MarkValue| {
        Operation::ComponentSetField(ComponentSetField {
            component_id: component,
            field: field.to_owned(),
            key: key.map(str::to_owned),
            value,
        })
    };
    // A definition that is not in the official set: it would have to arrive by an operation 131
    // that is in the causal past of the 129, and this change has no dependencies.
    let alias = alias_definition("example.chart-view", 1)?;
    let alias_key = PinnedDefinitionKey {
        type_id: "example.chart-view".into(),
        schema_version: 1,
        definition_hash: collab_snapshot::kernel::ComponentDefinition::from_manifest(alias)
            .map_err(|error| format!("{error:?}"))?
            .hash(),
    };
    let outside_past = operations_change(
        actor,
        vec![Operation::ComponentCreate(ComponentCreate {
            definition: alias_key,
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })],
    )?;
    // Operation 129 with a fourth element, an identity (ADR-0022 rule I1: no creating operation
    // carries an identity). The grammar is closed at three elements.
    let identity = encode(&CborValue::Array(vec![
        CborValue::Int(2),
        CborValue::Bytes(vec![0; 16]),
        CborValue::Bytes(vec![0; 16]),
        CborValue::Bytes(actor.to_vec()),
        CborValue::Int(1),
        CborValue::Array(Vec::new()),
        CborValue::Bytes(vec![0xb3; 16]),
        CborValue::Map(Vec::new()),
        CborValue::Array(vec![CborValue::Array(vec![
            CborValue::Int(129),
            CborValue::Array(vec![
                CborValue::Array(vec![
                    CborValue::Text(heading.type_id.clone()),
                    CborValue::Int(i128::from(heading.schema_version)),
                    CborValue::Bytes(heading.definition_hash.to_vec()),
                ]),
                CborValue::Map(vec![(CborValue::Text("level".into()), CborValue::Int(1))]),
                CborValue::Map(Vec::new()),
                CborValue::Bytes(vec![0x5a; 16]),
            ]),
        ])]),
    ]))
    .map_err(|error| format!("identity change: {error:?}"))?;
    match collab_history::ChangeBody::decode_canonical(&identity) {
        Err(_) => {}
        Ok(_) => return Err("the reference must refuse a 129 that carries an identity".into()),
    }
    let clear_required = operations_change(
        actor,
        vec![
            heading_creation.clone(),
            write("level", None, MarkValue::Clear),
        ],
    )?;
    let key_on_state_field = operations_change(
        actor,
        vec![
            heading_creation.clone(),
            write("level", Some("x"), MarkValue::Set(CanonicalValue::Int(2))),
        ],
    )?;
    let no_key_on_map_field = operations_change(
        actor,
        vec![
            Operation::ComponentCreate(ComponentCreate {
                definition: dataset,
                initial_fields: BTreeMap::from([(
                    "columns".to_owned(),
                    CanonicalValue::Array(Vec::new()),
                )]),
                references: BTreeMap::new(),
            }),
            write("cells", None, MarkValue::Set(CanonicalValue::Int(2))),
        ],
    )?;
    // ADR-0022 decision 2.3 (RT1). A text operation names a text that no operation 36 or 129 of an
    // empty causal past created: the text is unknown, or the 36 that derives it sits at a higher
    // operation index of the same change. A 36 carries an empty payload and nothing else.
    let unknown_text = collab_types::TextId::from_bytes([0x77; 16]);
    let insert_into = |text_id: collab_types::TextId| {
        collab_types::TextInsertRun::new(
            text_id,
            collab_types::AtomRef::Start,
            collab_types::AtomRef::End,
            "x",
        )
        .map(Operation::TextInsertRun)
        .map_err(|error| format!("{error:?}"))
    };
    let on_unknown_text = operations_change(actor, vec![insert_into(unknown_text)?])?;
    let later_creation = collab_history::root_text_id_for_create(
        collab_types::OperationId::new(ActorId::from_bytes(actor), 1, 1)
            .map_err(|error| format!("{error:?}"))?,
    )
    .map_err(|error| format!("{error:?}"))?;
    let before_creation = operations_change(
        actor,
        vec![insert_into(later_creation)?, Operation::RootTextCreate],
    )?;
    let mut payload_not_empty = encode(&CborValue::Array(vec![
        CborValue::Int(2),
        CborValue::Bytes(vec![0; 16]),
        CborValue::Bytes(vec![0; 16]),
        CborValue::Bytes(actor.to_vec()),
        CborValue::Int(1),
        CborValue::Array(Vec::new()),
        CborValue::Bytes(vec![0xb3; 16]),
        CborValue::Map(Vec::new()),
        CborValue::Array(vec![CborValue::Array(vec![
            CborValue::Int(36),
            CborValue::Array(vec![CborValue::Int(1)]),
        ])]),
    ]))
    .map_err(|error| format!("payload change: {error:?}"))?;
    match collab_history::ChangeBody::decode_canonical(&payload_not_empty) {
        Err(_) => {}
        Ok(_) => return Err("the reference must refuse a 36 that carries a payload".into()),
    }
    payload_not_empty.shrink_to_fit();
    let cases: Vec<ContractRejection> = vec![
        (
            "text-operation-on-unknown-text",
            "change-body",
            2,
            "semantic",
            Some("Structural"),
            Some("apply"),
            on_unknown_text,
        ),
        (
            "text-operation-before-its-root-text-creation",
            "change-body",
            2,
            "semantic",
            Some("Structural"),
            Some("apply"),
            before_creation,
        ),
        (
            "root-text-create-with-a-payload",
            "change-body",
            2,
            "schema",
            None,
            None,
            payload_not_empty,
        ),
        (
            "component-create-definition-not-in-causal-past",
            "change-body",
            2,
            "semantic",
            Some("UnsupportedComponentVersion"),
            Some("apply"),
            outside_past,
        ),
        (
            "component-create-identity-field",
            "change-body",
            2,
            "schema",
            None,
            None,
            identity,
        ),
        (
            "component-set-field-clear-required",
            "change-body",
            2,
            "semantic",
            Some("InvalidComponentEnvelope"),
            Some("apply"),
            clear_required,
        ),
        (
            "component-set-field-key-on-state-field",
            "change-body",
            2,
            "semantic",
            Some("InvalidComponentEnvelope"),
            Some("apply"),
            key_on_state_field,
        ),
        (
            "component-set-field-no-key-on-map-field",
            "change-body",
            2,
            "semantic",
            Some("InvalidComponentEnvelope"),
            Some("apply"),
            no_key_on_map_field,
        ),
    ];
    for (id, _, _, layer, error, _, bytes) in &cases {
        if *layer != "semantic" {
            continue;
        }
        let mut runtime = fresh_runtime([0xee; 16]);
        let refusal = runtime
            .apply_change(bytes)
            .err()
            .ok_or_else(|| format!("{id}: the reference admits the change"))?;
        if Some(refusal.code()) != *error {
            return Err(format!(
                "{id}: the reference refuses with {}, the case records {error:?}",
                refusal.code()
            ));
        }
    }
    Ok(cases)
}

/// The negative vectors of operation 35 (RM4.7 T2, ADR-0024 decision 1): a kind outside the closed
/// set of inline kinds, which the CDDL rule `inline-kind-id` refuses, and a value outside the schema
/// of its kind, which the grammar admits and the change admission refuses. The reference gives both
/// the one class of the text catalogs, `InvalidRange`, on decode.
fn inline_operation_rejections() -> Result<Vec<ContractRejection>, String> {
    let int = CborValue::Int;
    let array = CborValue::Array;
    let text = |value: &str| CborValue::Text(value.into());
    let change = |kind: &str, value: CborValue| -> Result<Vec<u8>, String> {
        encode(&array(vec![
            int(2),
            CborValue::Bytes(vec![1; 16]),
            CborValue::Bytes(vec![2; 16]),
            CborValue::Bytes(vec![3; 16]),
            int(1),
            array(Vec::new()),
            CborValue::Bytes(vec![8; 16]),
            CborValue::Map(Vec::new()),
            array(vec![array(vec![
                int(35),
                array(vec![
                    CborValue::Bytes(vec![4; 16]),
                    array(vec![int(0)]),
                    array(vec![int(1)]),
                    text(kind),
                    value,
                ]),
            ])]),
        ]))
        .map_err(|error| format!("inline change: {error:?}"))
    };
    let mention = |reference: &str| CborValue::Map(vec![(text("ref"), text(reference))]);
    let unknown_kind = change("core.link", mention("user:1"))?;
    let invalid_value = change("core.mention", mention(""))?;
    for (id, bytes) in [
        ("inline-insert-unknown-kind", &unknown_kind),
        ("inline-insert-invalid-value", &invalid_value),
    ] {
        match collab_history::ChangeBody::decode_canonical(bytes) {
            Err(collab_types::CollabError::InvalidRange) => {}
            other => {
                return Err(format!(
                    "{id}: the reference must refuse the change with InvalidRange, got {other:?}"
                ))
            }
        }
    }
    Ok(vec![
        (
            "inline-insert-unknown-kind",
            "change-body",
            2,
            "schema",
            None,
            None,
            unknown_kind,
        ),
        (
            "inline-insert-invalid-value",
            "change-body",
            2,
            "semantic",
            Some("InvalidRange"),
            None,
            invalid_value,
        ),
    ])
}

/// Contract rejections (RM4.4 run 6, re-derived by ruling K1). The semantic snapshot case is a
/// mutation of the rebuilt populated snapshot. The Hello, Nack, and envelope cases carry the
/// retired shapes (X3, X4) and are mutations of the rebuilt frames and of the rebuilt
/// populated-conflict case. The three operation 131 cases are refused at apply (stage apply), with
/// the class of the registry rules R-f and R-i.
pub fn contract_rejections_output(path: &Path, kernel: &KernelBuild) -> Result<String, String> {
    let (raw, mut root) = reads_file(path)?;
    if pretty(&root)? != raw {
        return Err(format!(
            "{}: unmodified render differs from the file",
            path.display()
        ));
    }
    // The semantic snapshot case: the populated document with one dataset cell value that
    // exceeds the 64-bit integer range. RM4.5 R2c: the cell is a register of the `cells` profile
    // map, and the value schema of the official dataset bounds its int to the signed 64-bit range,
    // so the generic admission refuses the envelope.
    let populated_blob = crate::build_populated_golden_document()
        .current_snapshot()
        .snapshot_blob_bytes()
        .map_err(|error| format!("populated blob: {error:?}"))?;
    let score_key = {
        let bytes = encode(&CborValue::Array(vec![
            CborValue::Text("row-1".into()),
            CborValue::Text("score".into()),
        ]))
        .map_err(|error| format!("{error:?}"))?;
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let oversized = edit_state(&populated_blob, |entries| {
        let CborValue::Array(components) =
            map_entry_mut(entries, "components").ok_or("components")?
        else {
            return Err("components must be an array".into());
        };
        let envelope = components
            .iter_mut()
            .find_map(|component| match component {
                CborValue::Array(envelope)
                    if envelope[2] == CborValue::Text("core.dataset".into()) =>
                {
                    Some(envelope)
                }
                _ => None,
            })
            .ok_or("no dataset envelope")?;
        let CborValue::Map(durable) = &mut envelope[7] else {
            return Err("durable state must be a map".into());
        };
        let CborValue::Map(cells) = map_entry_mut(durable, "cells").ok_or("dataset cells")? else {
            return Err("cells must be a map".into());
        };
        let CborValue::Array(candidates) = map_entry_mut(cells, &score_key).ok_or("score cell")?
        else {
            return Err("a register is an array of candidates".into());
        };
        let CborValue::Array(candidate) = &mut candidates[0] else {
            return Err("register candidate".into());
        };
        candidate[1] = CborValue::Array(vec![CborValue::Int(1), CborValue::Int(1 << 63)]);
        Ok(())
    })?;
    let unknown_nested_tag = edit_state(&populated_blob, |entries| {
        let CborValue::Array(comments) = map_entry_mut(entries, "comments").ok_or("comments")?
        else {
            return Err("comments must be an array".into());
        };
        let Some(CborValue::Array(comment)) = comments.first_mut() else {
            return Err("populated_blob must carry a comment".into());
        };
        let CborValue::Array(anchor_range) = &mut comment[1] else {
            return Err("comment anchor range must be an array".into());
        };
        let CborValue::Array(start_anchor) = &mut anchor_range[0] else {
            return Err("comment start anchor must be an array".into());
        };
        start_anchor[1] = CborValue::Array(vec![CborValue::Int(255)]);
        Ok(())
    })?;
    if refusal_code(&unknown_nested_tag).is_none() {
        return Err("snapshot-unknown-nested-tag must be refused by the reference".into());
    }
    for case in root["cases"]
        .as_array_mut()
        .ok_or("cases must be an array")?
        .iter_mut()
    {
        if case["rule"] == "snapshot"
            && case["expected_layer"] == "schema"
            && case["id"] == "snapshot-unknown-nested-tag"
        {
            case["cbor_hex"] = Value::String(hex_string(&unknown_nested_tag));
            continue;
        }
        if case["rule"] != "snapshot" || case["expected_layer"] != "semantic" {
            continue;
        }
        let id = text_of(&case["id"], "case id")?;
        if id != "snapshot-oversized-i64" {
            return Err(format!("semantic snapshot case {id} has no derivation"));
        }
        // The class is what the reference admission reports for these bytes (RM4.5 R3). It is
        // produced here, never edited by hand: a mutation that the reference admits is an error.
        let expected = text_of(&case["expected_error"], "expected error")?;
        let refusal = refusal_code(&oversized)
            .ok_or_else(|| format!("{id}: the reference admits the mutated snapshot"))?;
        if refusal != expected {
            println!("contract rejection {id}: class {expected} -> {refusal} (from the reference)");
        }
        println!("contract rejection {id}: refused with {refusal}");
        case["expected_error"] = Value::String(refusal);
        case["cbor_hex"] = Value::String(hex_string(&oversized));
    }

    // New cases (RM4.4 run 6). Each is appended once, and its bytes are derived from the reference.
    let room_state_hash: [u8; 32] = hex_to_bytes(
        &Snapshot::decode_canonical(&kernel.case("placed-hierarchy-and-lifecycle-v4")?.blob)
            .map_err(|error| format!("{error:?}"))?
            .state_hash()
            .map_err(|error| format!("{error:?}"))?
            .to_hex(),
    )
    .try_into()
    .map_err(|_| "kernel state hash must be 32 bytes".to_string())?;
    let frames = block_kernel_frames(room_state_hash)?;
    let frame_of = |id: &str| -> Result<Vec<u8>, String> {
        frames
            .iter()
            .find(|(name, _)| *name == id)
            .map(|(_, bytes)| bytes.clone())
            .ok_or_else(|| format!("no frame {id}"))
    };
    let official = collab_snapshot::kernel::official_registry_sha256().to_vec();
    let legacy_identity =
        CborValue::Array(vec![CborValue::Int(1), CborValue::Bytes(official.clone())]);
    let client_hello =
        frame_payload_replaced(&frame_of("client-hello-v4")?, 5, legacy_identity.clone())?;
    let nack = frame_payload_replaced(&frame_of("registry-mismatch-v4")?, 5, legacy_identity)?;
    let conflict = kernel.case("populated-conflict-v4")?;
    let pinless_blob = edit_state(&conflict.blob, |entries| {
        let CborValue::Array(components) =
            map_entry_mut(entries, "components").ok_or("components")?
        else {
            return Err("components must be an array".into());
        };
        let CborValue::Array(envelope) = &mut components[0] else {
            return Err("envelope must be an array".into());
        };
        envelope.remove(DEFINITION_HASH_INDEX);
        Ok(())
    })?;
    if refusal_code(&pinless_blob).is_none() {
        return Err("a component envelope without its pin must be refused".into());
    }
    let repeated = carrier_change(
        [0xb6; 16],
        &[
            alias_definition("example.chart-view", 1)?,
            alias_definition("example.chart-view", 1)?,
        ],
    )?
    .0;
    let core_outside = carrier_change(
        [0xb8; 16],
        &[derived_definition(
            ("core.paragraph", 1),
            "core.example",
            1,
            None,
        )?],
    )?
    .0;
    // A 131 that names a profile the runtime does not execute (RM4.4 run 7, planner ruling): the
    // wire grammar admits the identifier, the change decodes, and admission refuses it (rule R-f
    // step 2) with UnsupportedStateProfile.
    let unexecuted_profile = carrier_change([0xba; 16], &[unsupported_definition()?])?.0;
    // RM4.5 R3: one rejection for each removed operation tag (ADR-0022 decision 1). The payloads
    // are the shapes that the retired reader accepted; the reference decoder must refuse each as
    // an unknown operation tag, which is a schema-layer refusal like change-unknown-operation-tag.
    let removed_tag_cases = removed_operation_rejections()?;
    // RM4.5 review fix F1 (G3): the generic operations, each derived from the reference.
    let generic_cases = generic_operation_rejections()?;
    // RM4.7 T2: the two negative vectors of operation 35.
    let inline_cases = inline_operation_rejections()?;
    let new_cases = [
        (
            "unsupported-profile-131",
            "change-body",
            2,
            "semantic",
            Some("UnsupportedStateProfile"),
            Some("apply"),
            unexecuted_profile,
        ),
        (
            "client-hello-old-registry-shape",
            "frame",
            4,
            "schema",
            None,
            None,
            client_hello,
        ),
        (
            "nack-old-registry-shape",
            "frame",
            4,
            "schema",
            None,
            None,
            nack,
        ),
        (
            "component-envelope-without-pin",
            "snapshot",
            4,
            "schema",
            None,
            None,
            pinless_blob,
        ),
        (
            "repeated-hash-131",
            "change-body",
            2,
            "semantic",
            Some("InvalidComponentDefinition"),
            Some("apply"),
            repeated,
        ),
        (
            "core-type-outside-official-131",
            "change-body",
            2,
            "semantic",
            Some("InvalidComponentDefinition"),
            Some("apply"),
            core_outside,
        ),
    ];
    let cases = root["cases"]
        .as_array_mut()
        .ok_or("cases must be an array")?;
    let new_cases: Vec<_> = new_cases
        .into_iter()
        .chain(removed_tag_cases)
        .chain(generic_cases)
        .chain(inline_cases)
        .collect();
    for (id, rule, version, layer, error, stage, bytes) in new_cases {
        let mut case = serde_json::json!({
            "id": id,
            "rule": rule,
            "artifact_version": version,
            "cbor_hex": hex_string(&bytes),
            "expected_layer": layer,
        });
        if let Some(error) = error {
            case["expected_error"] = Value::String(error.into());
        }
        if let Some(stage) = stage {
            case["stage"] = Value::String(stage.into());
        }
        println!("contract rejection {id}: {layer} ({} bytes)", bytes.len());
        match cases.iter().position(|item| item["id"] == id) {
            Some(index) => cases[index] = case,
            None => cases.push(case),
        }
    }
    pretty(&root)
}

// ---------------------------------------------------------------------------------------------
// Host commands (RM4.5 R4)

/// The pinned key of the official definition `type_id@1`, read from the reference registry
/// (ADR-0022 rule R-c). A host cannot read it through a binding yet (the R4 evidence names the
/// gap), so the vectors, the generic conformance driver, and the tests take it from here.
pub fn official_pinned_key(type_id: &str) -> Result<collab_types::PinnedDefinitionKey, String> {
    let registry = ComponentRegistry::official();
    let key = collab_snapshot::kernel::ComponentDefinitionKey {
        type_id: type_id.to_owned(),
        schema_version: 1,
    };
    let definition = registry
        .definition(&key)
        .map_err(|error| format!("official definition {type_id}: {error:?}"))?;
    Ok(collab_types::PinnedDefinitionKey {
        type_id: key.type_id,
        schema_version: key.schema_version,
        definition_hash: definition.hash(),
    })
}

/// One step command of the host-command goldens: identifier, command name, tag, and command.
type HostCommandCase = (&'static str, &'static str, u64, collab_types::Command);
/// One created-identities case: identifier and the identities of a real commit.
type HostCreatedCase = (&'static str, Vec<collab_types::CreatedIdentity>);
/// One rejection case: identifier, rule, oracle layer, expected error class, and bytes.
type HostRejectionCase = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    Vec<u8>,
);

/// The step commands of the host-command goldens, in tag order: one for each of the seventeen
/// commands (tags 1 to 13 and 15 to 18), with the variants that exercise another branch of the
/// grammar (a reference, a Clear of a map key, a mention and an equation). The identifiers are fixed bytes: a host command names
/// existing identities only, and CreateRootText names none.
fn host_command_cases() -> Result<Vec<HostCommandCase>, String> {
    use collab_types::{
        BlockRef, Command, ComponentId, ComponentReference, MarkBoundaryMode, MarkValue,
        MetadataValue, PlacementTarget, ScopeId, TextId,
    };
    let text = TextId::from_bytes([0x11; 16]);
    let component = |byte: u8| ComponentId::from_bytes([byte; 16]);
    Ok(vec![
        (
            "insert-text",
            "insert-text",
            1,
            Command::InsertText {
                text_id: text,
                scalar_index: 6,
                text: "\u{2728}".into(),
            },
        ),
        (
            "delete-text",
            "delete-text",
            2,
            Command::DeleteText {
                text_id: text,
                start_scalar: 5,
                end_scalar: 7,
            },
        ),
        (
            "set-mark",
            "set-mark",
            3,
            Command::SetMark {
                text_id: text,
                start_scalar: 6,
                end_scalar: 10,
                key: "core.italic".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Expanding,
            },
        ),
        (
            "clear-mark",
            "clear-mark",
            4,
            Command::ClearMark {
                text_id: text,
                start_scalar: 0,
                end_scalar: 5,
                key: "core.bold".into(),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        ),
        (
            "create-comment",
            "create-comment",
            5,
            Command::CreateTextComment {
                text_id: text,
                start_scalar: 6,
                end_scalar: 10,
                body: "check suffix".into(),
                created_by: MetadataValue::Text("reviewer".into()),
                quoted_context: Some("beta".into()),
            },
        ),
        (
            "create-component",
            "create-component",
            6,
            Command::CreateComponent {
                definition: official_pinned_key("core.heading")?,
                initial_fields: BTreeMap::from([("level".to_owned(), CanonicalValue::Int(2))]),
                references: BTreeMap::new(),
            },
        ),
        (
            "create-component-with-reference",
            "create-component",
            6,
            Command::CreateComponent {
                definition: official_pinned_key("core.table-view")?,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::from([(
                    "source".to_owned(),
                    ComponentReference {
                        target_scope: ScopeId::from_bytes([0; 16]),
                        target_component: component(0x31),
                    },
                )]),
            },
        ),
        (
            "set-field",
            "set-field",
            7,
            Command::SetField {
                component_id: component(0x32),
                field: "level".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Int(3)),
            },
        ),
        (
            "set-field-clear-map-key",
            "set-field",
            7,
            Command::SetField {
                component_id: component(0x33),
                field: "cells".into(),
                key: Some("row-1:name".into()),
                value: MarkValue::Clear,
            },
        ),
        (
            "append-registry-definitions",
            "append-registry-definitions",
            8,
            Command::AppendRegistryDefinitions {
                definitions: vec![alias_definition("example.chart-view", 1)?],
            },
        ),
        (
            "attach-component",
            "attach-component",
            9,
            Command::AttachComponent {
                component_id: component(0x34),
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::Component(component(0x35)),
            },
        ),
        (
            "move-component",
            "move-component",
            10,
            Command::MoveComponent {
                component_id: component(0x34),
                target: PlacementTarget::ComponentSlot {
                    parent: component(0x36),
                    slot: "children".into(),
                },
                before: BlockRef::Component(component(0x37)),
                after: BlockRef::End,
            },
        ),
        (
            "detach-component",
            "detach-component",
            11,
            Command::DetachComponent {
                component_id: component(0x38),
            },
        ),
        (
            "tombstone-component",
            "tombstone-component",
            12,
            Command::TombstoneComponent {
                component_id: component(0x39),
            },
        ),
        (
            "restore-component",
            "restore-component",
            13,
            Command::RestoreComponent {
                component_id: component(0x38),
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        ),
        // Tag 15 (ADR-0022 decision 2.3, RT1): tag 14 stays the transaction tag.
        (
            "create-root-text",
            "create-root-text",
            15,
            Command::CreateRootText,
        ),
        // Tag 16 (ADR-0024 decision 1, operation 35): one inline atom at a visible gap, with the
        // position fields of InsertText. A mention with a label, and an equation.
        (
            "insert-inline",
            "insert-inline",
            16,
            Command::InsertInline {
                text_id: text,
                scalar_index: 6,
                kind: collab_types::inline_catalog::InlineKind::Mention,
                value: CanonicalValue::Map(vec![
                    (
                        CanonicalValue::Text("ref".into()),
                        CanonicalValue::Text("user:1".into()),
                    ),
                    (
                        CanonicalValue::Text("label".into()),
                        CanonicalValue::Text("Ada".into()),
                    ),
                ]),
            },
        ),
        (
            "insert-inline-equation",
            "insert-inline",
            16,
            Command::InsertInline {
                text_id: text,
                scalar_index: 0,
                kind: collab_types::inline_catalog::InlineKind::InlineEquation,
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("tex".into()),
                    CanonicalValue::Text("E = mc^2".into()),
                )]),
            },
        ),
        // ADR-0024 decision 5 (rules K2 and K3): a reply to a comment thread and a status write.
        (
            "append-comment",
            "append-comment",
            17,
            Command::AppendComment {
                comment_id: collab_types::CommentId::from_bytes([7; 16]),
                body: "agreed".into(),
                author: MetadataValue::Text("reviewer".into()),
            },
        ),
        (
            "set-comment-status",
            "set-comment-status",
            18,
            Command::SetCommentStatus {
                comment_id: collab_types::CommentId::from_bytes([7; 16]),
                status: collab_types::CommentStatus::Resolved,
            },
        ),
        // Wave 1 (ADR-0027): operation 132 host command (tag 19).
        (
            "set-scope-policy",
            "set-scope-policy",
            19,
            Command::SetScopePolicy(sample_scope_policy()),
        ),
    ])
}

/// Canonical sample `ScopePolicyV1` shared by the operation 132 contract golden and the
/// host-command tag 19 golden (ADR-0027).
pub fn sample_scope_policy() -> collab_types::ScopePolicyV1 {
    use collab_types::{
        DefinitionKey, ProtectedAction, ProtectedDefinitionRule, ScopePolicyV1, ScopeRootLeading,
        ScopeRootLeadingEntry, ScopeRootPolicy, TextPolicyOverride,
    };
    use std::collections::BTreeSet;
    ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![DefinitionKey {
                type_id: "com.example.section".into(),
                schema_version: 1,
            }],
            allowed_capabilities: vec!["core.flow-block".into()],
            max: Some(32),
            leading: Some(ScopeRootLeading {
                entries: vec![
                    ScopeRootLeadingEntry {
                        definition: DefinitionKey {
                            type_id: "core.heading".into(),
                            schema_version: 1,
                        },
                        field_equals: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                        empty_texts: BTreeSet::new(),
                    },
                    ScopeRootLeadingEntry {
                        definition: DefinitionKey {
                            type_id: "core.paragraph".into(),
                            schema_version: 1,
                        },
                        field_equals: BTreeMap::new(),
                        empty_texts: BTreeSet::from(["text".into()]),
                    },
                ],
                max: 2,
            }),
        }),
        protected_definitions: vec![ProtectedDefinitionRule {
            definition: DefinitionKey {
                type_id: "com.example.section".into(),
                schema_version: 1,
            },
            protected_actions: BTreeSet::from([
                ProtectedAction::Create,
                ProtectedAction::Attach,
                ProtectedAction::Move,
                ProtectedAction::Detach,
                ProtectedAction::Tombstone,
                ProtectedAction::Restore,
            ]),
            protected_fields: BTreeSet::from(["section_key".into()]),
        }],
        text_policy_overrides: vec![TextPolicyOverride {
            definition: DefinitionKey {
                type_id: "core.heading".into(),
                schema_version: 1,
            },
            field: "text".into(),
            allowed_marks: Some(BTreeSet::from(["core.bold".into(), "core.italic".into()])),
            allowed_inlines: Some(BTreeSet::new()),
        }],
    }
}

/// Created-identities lists taken from the reference runtime: what the commit of each command
/// reports (ADR-0022 decision 2.1), never a hand-written list.
fn host_created_identity_cases() -> Result<Vec<HostCreatedCase>, String> {
    use collab_types::{Command, MetadataValue, TransactionMetadata};
    let mut runtime = crate::runtime_for_actor(crate::actor("00000000000000000000000000000001"));
    let commit = |runtime: &mut collab_runtime::DocumentRuntime,
                  commands: &[Command]|
     -> Result<Vec<collab_types::CreatedIdentity>, String> {
        runtime
            .transact(TransactionMetadata::default(), commands)
            .map(|result| result.created)
            .map_err(|error| format!("{error:?}"))
    };
    let heading = |level: i128| -> Result<Command, String> {
        Ok(Command::CreateComponent {
            definition: official_pinned_key("core.heading")?,
            initial_fields: BTreeMap::from([("level".to_owned(), CanonicalValue::Int(level))]),
            references: BTreeMap::new(),
        })
    };
    // The free text is a root text that the first commit creates (ADR-0022 decision 2.3): its
    // created list is the kind 3 case, and every later case names the identity that it reports.
    let root_text = commit(&mut runtime, &[Command::CreateRootText])?;
    let free_text = match root_text.as_slice() {
        [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
        other => {
            return Err(format!(
                "a root text creation reports one root text: {other:?}"
            ))
        }
    };
    let none = commit(
        &mut runtime,
        &[Command::InsertText {
            text_id: free_text,
            scalar_index: 0,
            text: "abcd".into(),
        }],
    )?;
    let component_and_text = commit(&mut runtime, &[heading(2)?])?;
    let comment = commit(
        &mut runtime,
        &[Command::CreateTextComment {
            text_id: free_text,
            start_scalar: 0,
            end_scalar: 2,
            body: "note".into(),
            created_by: MetadataValue::Text("tester".into()),
            quoted_context: None,
        }],
    )?;
    let batch = commit(
        &mut runtime,
        &[
            heading(3)?,
            Command::CreateTextComment {
                text_id: free_text,
                start_scalar: 2,
                end_scalar: 4,
                body: "again".into(),
                created_by: MetadataValue::Text("tester".into()),
                quoted_context: None,
            },
        ],
    )?;
    // A transaction that creates a root text, a component, and a comment reports them in
    // creation order: kind 3, then kinds 0 and 1, then kind 2.
    let mut mixed_runtime =
        crate::runtime_for_actor(crate::actor("00000000000000000000000000000002"));
    let mixed_handle = mixed_runtime
        .begin_transaction(TransactionMetadata::default())
        .map_err(|error| format!("{error:?}"))?;
    let mut mixed = Vec::new();
    let mixed_text = {
        let created = mixed_runtime
            .execute(mixed_handle, Command::CreateRootText)
            .map_err(|error| format!("{error:?}"))?;
        mixed.extend(created.created.clone());
        match created.created.as_slice() {
            [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
            other => {
                return Err(format!(
                    "a root text creation reports one root text: {other:?}"
                ))
            }
        }
    };
    mixed_runtime
        .execute(
            mixed_handle,
            Command::InsertText {
                text_id: mixed_text,
                scalar_index: 0,
                text: "abcd".into(),
            },
        )
        .map_err(|error| format!("{error:?}"))?;
    mixed.extend(
        mixed_runtime
            .execute(mixed_handle, heading(1)?)
            .map_err(|error| format!("{error:?}"))?
            .created,
    );
    mixed.extend(
        mixed_runtime
            .execute(
                mixed_handle,
                Command::CreateTextComment {
                    text_id: mixed_text,
                    start_scalar: 0,
                    end_scalar: 2,
                    body: "note".into(),
                    created_by: MetadataValue::Text("tester".into()),
                    quoted_context: None,
                },
            )
            .map_err(|error| format!("{error:?}"))?
            .created,
    );
    let committed = mixed_runtime
        .commit(mixed_handle)
        .map_err(|error| format!("{error:?}"))?;
    if committed.created != mixed {
        return Err("the commit reports what its steps reported".into());
    }
    Ok(vec![
        ("root-text", root_text),
        ("no-identities", none),
        ("component-with-owned-text", component_and_text),
        ("comment", comment),
        ("component-text-and-comment-in-one-transaction", batch),
        (
            "root-text-component-and-comment-in-one-transaction",
            committed.created,
        ),
    ])
}

/// The rejection cases of the host-command goldens: bytes, rule, the layer the oracle reports,
/// and the class family of the reference decoder. The reference must refuse each case with that
/// family (canonical and malformed layers are codec failures; the schema layer is a structural or
/// identifier failure; InvalidRange is the placement rule), so a case that the reference admits,
/// or refuses with another class, is an error here.
fn host_rejection_cases() -> Result<Vec<HostRejectionCase>, String> {
    let int = CborValue::Int;
    let array = CborValue::Array;
    let id16 = |byte: u8| CborValue::Bytes(vec![byte; 16]);
    let text = |value: &str| CborValue::Text(value.into());
    let enc = |value: CborValue| encode(&value).map_err(|error| format!("{error:?}"));
    let insert =
        |tag: i128, id: CborValue| array(vec![int(tag), array(vec![id, int(0), text("x")])]);
    let step = insert(1, id16(0x11));
    let inline_payload = |kind: &str, value: CborValue| {
        array(vec![
            int(16),
            array(vec![id16(0x11), int(0), text(kind), value]),
        ])
    };
    let mention = |reference: &str| CborValue::Map(vec![(text("ref"), text(reference))]);
    let attach = |before: CborValue, after: CborValue| {
        array(vec![
            int(9),
            array(vec![id16(0x34), array(vec![int(0)]), before, after]),
        ])
    };
    let good_step_bytes = enc(step.clone())?;
    let mut trailing = good_step_bytes.clone();
    trailing.push(0);
    // An indefinite-length outer array: 0x9f ... 0xff.
    let mut indefinite = vec![0x9f];
    indefinite.extend_from_slice(&enc(int(1))?);
    indefinite.extend_from_slice(&enc(array(vec![id16(0x11), int(0), text("x")]))?);
    indefinite.push(0xff);
    // A non-shortest tag: the tag 1 as 0x18 0x01.
    let mut long_tag = vec![0x82, 0x18, 0x01];
    long_tag.extend_from_slice(&enc(array(vec![id16(0x11), int(0), text("x")]))?);
    let short_hash = enc(array(vec![
        int(6),
        array(vec![
            array(vec![
                text("core.heading"),
                int(1),
                CborValue::Bytes(vec![7; 31]),
            ]),
            CborValue::Map(Vec::new()),
            CborValue::Map(Vec::new()),
        ]),
    ]))?;
    Ok(vec![
        (
            "host-command-unknown-tag-0",
            "host-command",
            "schema",
            None,
            enc(insert(0, id16(0x11)))?,
        ),
        (
            "host-command-unknown-tag-20",
            "host-command",
            "schema",
            None,
            enc(insert(20, id16(0x11)))?,
        ),
        // Tag 16 (ADR-0024 decision 1): the kind is a member of the closed set, which the CDDL
        // refuses, and the reference refuses with the class of the text catalogs; the value is
        // checked against the schema of its kind, which the CDDL cannot express; the grammar is
        // closed at four payload elements.
        (
            "host-command-insert-inline-unknown-kind",
            "host-command",
            "schema",
            Some("InvalidRange"),
            enc(inline_payload("core.link", mention("user:1")))?,
        ),
        (
            "host-command-insert-inline-invalid-value",
            "host-command",
            "semantic",
            Some("InvalidRange"),
            enc(inline_payload("core.mention", mention("")))?,
        ),
        (
            "host-command-insert-inline-extra-payload-element",
            "host-command",
            "schema",
            None,
            enc(array(vec![
                int(16),
                array(vec![
                    id16(0x11),
                    int(0),
                    text("core.mention"),
                    mention("user:1"),
                    int(0),
                ]),
            ]))?,
        ),
        (
            "host-command-create-root-text-payload-not-empty",
            "host-command",
            "schema",
            None,
            enc(array(vec![int(15), array(vec![int(0)])]))?,
        ),
        (
            "host-command-nested-transaction",
            "host-command",
            "schema",
            None,
            enc(array(vec![
                int(14),
                array(vec![array(vec![int(14), array(vec![step.clone()])])]),
            ]))?,
        ),
        (
            "host-command-empty-transaction",
            "host-command",
            "schema",
            None,
            enc(array(vec![int(14), array(Vec::new())]))?,
        ),
        (
            "host-command-trailing-bytes",
            "host-command",
            "malformed",
            Some("Codec"),
            trailing,
        ),
        (
            "host-command-indefinite-array",
            "host-command",
            "canonical",
            Some("Codec"),
            indefinite,
        ),
        (
            "host-command-non-shortest-tag",
            "host-command",
            "canonical",
            Some("Codec"),
            long_tag,
        ),
        (
            "host-command-extra-payload-element",
            "host-command",
            "schema",
            None,
            enc(array(vec![
                int(1),
                array(vec![id16(0x11), int(0), text("x"), int(0)]),
            ]))?,
        ),
        (
            "host-command-boundary-mode-3",
            "host-command",
            "schema",
            None,
            enc(array(vec![
                int(3),
                array(vec![
                    id16(0x11),
                    int(0),
                    int(2),
                    text("em"),
                    CborValue::Bool(true),
                    int(3),
                ]),
            ]))?,
        ),
        (
            "host-command-short-text-id",
            "host-command",
            "schema",
            None,
            enc(insert(1, CborValue::Bytes(vec![0x11; 15])))?,
        ),
        (
            "host-command-short-definition-hash",
            "host-command",
            "schema",
            None,
            short_hash,
        ),
        (
            "host-command-same-block-on-both-sides",
            "host-command",
            "semantic",
            Some("InvalidRange"),
            enc(attach(array(vec![int(0)]), array(vec![int(0)])))?,
        ),
        (
            "created-identities-unknown-kind",
            "created-identities",
            "schema",
            None,
            enc(array(vec![array(vec![int(4), id16(1)])]))?,
        ),
        (
            "created-identities-short-id",
            "created-identities",
            "schema",
            None,
            enc(array(vec![array(vec![
                int(0),
                CborValue::Bytes(vec![1; 15]),
            ])]))?,
        ),
        (
            "created-identities-flat-pair",
            "created-identities",
            "schema",
            None,
            enc(array(vec![int(0), id16(1)]))?,
        ),
        (
            "created-identities-not-an-array",
            "created-identities",
            "schema",
            None,
            enc(int(0))?,
        ),
    ])
}

/// The definition of the host scenario: a block type that no official definition provides, written
/// as a host writes it (ADR-0022 decision 6: a host extends the registry with operation 131). It
/// has a rich text, two registers, and a slot that admits official paragraphs.
pub fn host_block_definition() -> Result<CanonicalValue, String> {
    let command = |name: &str, runtime: &str| serde_json::json!({"name": name, "runtime_command": runtime, "atomic": true});
    let manifest = serde_json::json!({
        "manifest_format": 1,
        "type_id": "example.kanban-card",
        "schema_version": 1,
        "state_profile": "core.generic.v1",
        "fields": {
            "title": {
                "kind": "owned_resource", "state_class": "replicated", "required": true,
                "primitive": "RText", "text_policy": "rich"
            },
            "status": {
                "kind": "profile_state", "state_class": "replicated", "required": false,
                "immutable": false,
                "value_schema": {"type": "text", "enum": ["todo", "doing", "done"]}
            },
            "points": {
                "kind": "profile_state", "state_class": "replicated", "required": false,
                "immutable": false,
                "value_schema": {"type": "int", "min": 0, "max": 100}
            }
        },
        "slots": {
            "notes": {
                "allowed_definitions": [{"type_id": "core.paragraph", "schema_version": 1}],
                "min": 0,
                "max": null
            }
        },
        "commands": [
            command("create", "CreateComponent"),
            command("insert_text", "InsertText"),
            command("delete_text", "DeleteText"),
            command("set_mark", "SetMark"),
            command("clear_mark", "ClearMark"),
            command("insert_inline", "InsertInline"),
            command("attach", "AttachComponent"),
            command("move", "MoveComponent"),
            command("detach", "DetachComponent"),
            command("tombstone", "TombstoneComponent"),
            command("restore", "RestoreComponent"),
            command("set_field", "SetField")
        ],
        "anchors": ["text_point", "text_range"],
        "capabilities": ["core.text-input", "core.text-marks", "core.comments", "core.container"],
        "migration_policy": "explicit_only"
    });
    collab_snapshot::kernel::ComponentDefinition::manifest_from_json(&manifest)
        .map_err(|error| format!("host block definition: {error:?}"))
}

/// One commit of a host scenario: the host command bytes and what the reference reported.
pub struct HostScenarioStep {
    pub id: &'static str,
    pub host_command: Vec<u8>,
    pub created: Vec<u8>,
    pub outbound_change: Vec<u8>,
    pub state_hash_hex: String,
}

/// A scenario that every surface replays from bytes (C3).
pub struct HostScenario {
    pub id: &'static str,
    pub actor: [u8; 16],
    pub replica_actor: [u8; 16],
    pub definition_type_id: &'static str,
    pub definition_hash: [u8; 32],
    pub steps: Vec<HostScenarioStep>,
    pub texts: Vec<(collab_types::TextId, String)>,
    /// Read queries with the view that the reference returns at the final state: identifier,
    /// query bytes, view bytes.
    pub reads: Vec<(&'static str, Vec<u8>, Vec<u8>)>,
    pub registry_keys: Vec<u8>,
    pub snapshot_blob: Vec<u8>,
    pub state_hash_hex: String,
}

/// The host-defined block scenario: a host appends `example.kanban-card@1`, creates a card, places
/// it at the root, writes its title and its status, creates an official paragraph, places it in the
/// `notes` slot of the card, sets two block styles of it, and marks and comments the title. The scenario records the reads of its final state. Every step is one real commit of the reference runtime.
pub fn host_block_scenario() -> Result<HostScenario, String> {
    use collab_history::{
        decode_host_command, encode_created_identities, encode_host_step, encode_host_transaction,
        HostCommand,
    };
    use collab_types::{
        BlockRef, Command, CreatedIdentity, MarkValue, PinnedDefinitionKey, PlacementTarget,
        TransactionMetadata,
    };
    const AUTHOR: [u8; 16] = [0x0a; 16];
    const REPLICA: [u8; 16] = [0x0b; 16];
    const TYPE_ID: &str = "example.kanban-card";
    let mut runtime = fresh_runtime(AUTHOR);
    let mut steps: Vec<HostScenarioStep> = Vec::new();
    let mut run = |runtime: &mut collab_runtime::DocumentRuntime,
                   id: &'static str,
                   commands: Vec<Command>|
     -> Result<Vec<CreatedIdentity>, String> {
        let host_command = if commands.len() == 1 {
            encode_host_step(&commands[0])
        } else {
            encode_host_transaction(&commands)
        }
        .map_err(|error| format!("{id}: {error:?}"))?;
        let decoded =
            decode_host_command(&host_command).map_err(|error| format!("{id}: {error:?}"))?;
        let round_trip = match decoded {
            HostCommand::Step(command) => vec![command],
            HostCommand::Transaction(commands)
            | HostCommand::ConditionalTransaction { commands, .. } => commands,
        };
        if round_trip != commands {
            return Err(format!("{id}: the host command does not round trip"));
        }
        let metadata = TransactionMetadata {
            undoable: true,
            ..TransactionMetadata::default()
        };
        let result = runtime
            .transact(metadata, &commands)
            .map_err(|error| format!("{id}: {error:?}"))?;
        steps.push(HostScenarioStep {
            id,
            host_command,
            created: encode_created_identities(&result.created)
                .map_err(|error| format!("{id}: {error:?}"))?,
            outbound_change: result.outbound_change.clone(),
            state_hash_hex: result.state_hash.to_hex(),
        });
        Ok(result.created)
    };
    let component_and_text =
        |created: &[CreatedIdentity],
         what: &str|
         -> Result<(collab_types::ComponentId, collab_types::TextId), String> {
            match created {
                [CreatedIdentity::Component(component), CreatedIdentity::Text(text)] => {
                    Ok((*component, *text))
                }
                other => Err(format!(
                    "{what} reports a component and its text: {other:?}"
                )),
            }
        };

    run(
        &mut runtime,
        "append-definition",
        vec![Command::AppendRegistryDefinitions {
            definitions: vec![host_block_definition()?],
        }],
    )?;
    let key = collab_snapshot::kernel::ComponentDefinitionKey {
        type_id: TYPE_ID.to_owned(),
        schema_version: 1,
    };
    let definition_hash = runtime
        .component_registry()
        .definition(&key)
        .map_err(|error| format!("the appended definition resolves: {error:?}"))?
        .hash();
    let created = run(
        &mut runtime,
        "create-card",
        vec![Command::CreateComponent {
            definition: PinnedDefinitionKey {
                type_id: TYPE_ID.to_owned(),
                schema_version: 1,
                definition_hash,
            },
            initial_fields: BTreeMap::from([(
                "status".to_owned(),
                CanonicalValue::Text("todo".into()),
            )]),
            references: BTreeMap::new(),
        }],
    )?;
    let (card, title) = component_and_text(&created, "the card creation")?;
    run(
        &mut runtime,
        "place-card-and-write",
        vec![
            Command::AttachComponent {
                component_id: card,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
            Command::InsertText {
                text_id: title,
                scalar_index: 0,
                text: "Ship the editor".into(),
            },
            Command::SetField {
                component_id: card,
                field: "status".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("doing".into())),
            },
        ],
    )?;
    let created = run(
        &mut runtime,
        "create-note",
        vec![Command::CreateComponent {
            definition: official_pinned_key("core.paragraph")?,
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        }],
    )?;
    let (note, note_text) = component_and_text(&created, "the note creation")?;
    run(
        &mut runtime,
        "place-note-and-write",
        vec![
            Command::AttachComponent {
                component_id: note,
                target: PlacementTarget::ComponentSlot {
                    parent: card,
                    slot: "notes".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
            Command::InsertText {
                text_id: note_text,
                scalar_index: 0,
                text: "First note".into(),
            },
        ],
    )?;
    // The note takes two block styles: a value of a closed text format and a value of an enum
    // (ADR-0023 decision 4), so a recorded state holds a format value.
    run(
        &mut runtime,
        "style-note",
        vec![
            Command::SetField {
                component_id: note,
                field: "line_height".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("1.5".into())),
            },
            Command::SetField {
                component_id: note,
                field: "text_align".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("center".into())),
            },
        ],
    )?;
    // The title takes a mark and a comment, so the recorded reads hold a mark range and a thread.
    let created = run(
        &mut runtime,
        "mark-and-comment",
        vec![
            Command::SetMark {
                text_id: title,
                start_scalar: 0,
                end_scalar: 4,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: collab_types::MarkBoundaryMode::Expanding,
            },
            Command::CreateTextComment {
                text_id: title,
                start_scalar: 5,
                end_scalar: 8,
                body: "check the scope".into(),
                created_by: collab_types::MetadataValue::Text("ana".into()),
                quoted_context: None,
            },
        ],
    )?;
    let comment = match created.as_slice() {
        [CreatedIdentity::Comment(comment)] => *comment,
        other => {
            return Err(format!(
                "the comment creation reports its thread: {other:?}"
            ))
        }
    };

    let state_hash_hex = runtime
        .state_hash()
        .map_err(|error| format!("state hash: {error:?}"))?
        .to_hex();
    // The reference checks its own convergence before the scenario is written.
    let mut replica = fresh_runtime(REPLICA);
    for step in &steps {
        replica
            .apply_change(&step.outbound_change)
            .map_err(|error| format!("{}: replica apply: {error:?}", step.id))?;
    }
    let replica_hash = replica
        .state_hash()
        .map_err(|error| format!("replica state hash: {error:?}"))?
        .to_hex();
    if replica_hash != state_hash_hex {
        return Err("the replica of the host scenario does not converge".into());
    }
    let texts = vec![
        (title, runtime.visible_text(title)),
        (note_text, runtime.visible_text(note_text)),
    ];
    // The reads of the final state: the reference answers each query, and every surface must
    // return the same bytes.
    use collab_history::{encode_read_query, ReadQuery};
    let mut reads = Vec::new();
    for (id, query) in [
        (
            "root-children",
            ReadQuery::Children(PlacementTarget::ScopeRoot),
        ),
        ("card", ReadQuery::Component(card)),
        (
            "card-notes",
            ReadQuery::Children(PlacementTarget::ComponentSlot {
                parent: card,
                slot: "notes".into(),
            }),
        ),
        ("note", ReadQuery::Component(note)),
        (
            "note-content",
            ReadQuery::Children(PlacementTarget::ComponentSlot {
                parent: note,
                slot: "content".into(),
            }),
        ),
        ("title-text", ReadQuery::Text(title)),
        ("note-text", ReadQuery::Text(note_text)),
        ("comment-ids", ReadQuery::CommentIds),
        ("comment", ReadQuery::Comment(comment)),
        ("root-texts", ReadQuery::RootTexts),
    ] {
        let query_bytes = encode_read_query(&query).map_err(|error| format!("{id}: {error:?}"))?;
        let view = runtime
            .read(&query_bytes)
            .map_err(|error| format!("read {id}: {error:?}"))?;
        if replica
            .read(&query_bytes)
            .map_err(|error| format!("replica read {id}: {error:?}"))?
            != view
        {
            return Err(format!("read {id}: the replica returns another view"));
        }
        reads.push((id, query_bytes, view));
    }
    Ok(HostScenario {
        id: "host-defined-block",
        actor: AUTHOR,
        replica_actor: REPLICA,
        definition_type_id: TYPE_ID,
        definition_hash,
        registry_keys: runtime
            .component_registry()
            .keys_cbor()
            .map_err(|error| format!("registry keys: {error:?}"))?,
        snapshot_blob: runtime
            .current_snapshot()
            .snapshot_blob_bytes()
            .map_err(|error| format!("snapshot: {error:?}"))?,
        steps,
        texts,
        reads,
        state_hash_hex,
    })
}

/// A scenario that every surface replays for its reads only (step 2, coverage finding C1).
pub struct ReadScenario {
    pub id: &'static str,
    pub actor: [u8; 16],
    pub replica_actor: [u8; 16],
    pub steps: Vec<HostScenarioStep>,
    pub reads: Vec<(&'static str, Vec<u8>, Vec<u8>)>,
    pub snapshot_blob: Vec<u8>,
    pub state_hash_hex: String,
}

/// The read coverage scenario: a root text with an inline mention, a dataset with two cells, a
/// table view that references it, a paragraph that is attached and then tombstoned, a paragraph
/// that stays detached, and a comment with a reply that is then resolved. Its reads hold the field
/// kinds and the lifecycles that the host-defined block scenario does not reach.
pub fn read_coverage_scenario() -> Result<ReadScenario, String> {
    use collab_history::{
        encode_created_identities, encode_host_step, encode_host_transaction, encode_read_query,
        ReadQuery,
    };
    use collab_runtime::sugar::{
        create_dataset_command, create_table_view_command, set_dataset_cell_command,
    };
    use collab_types::{
        BlockRef, Command, CommentStatus, CreatedIdentity, DatasetCellValue, DatasetField,
        DatasetFieldType, MetadataValue, PlacementTarget, TransactionMetadata,
    };
    const AUTHOR: [u8; 16] = [0x0c; 16];
    const REPLICA: [u8; 16] = [0x0d; 16];
    let mut runtime = fresh_runtime(AUTHOR);
    let mut steps: Vec<HostScenarioStep> = Vec::new();
    let mut run = |runtime: &mut collab_runtime::DocumentRuntime,
                   id: &'static str,
                   commands: Vec<Command>|
     -> Result<Vec<CreatedIdentity>, String> {
        let host_command = if commands.len() == 1 {
            encode_host_step(&commands[0])
        } else {
            encode_host_transaction(&commands)
        }
        .map_err(|error| format!("{id}: {error:?}"))?;
        let metadata = TransactionMetadata {
            undoable: true,
            ..TransactionMetadata::default()
        };
        let result = runtime
            .transact(metadata, &commands)
            .map_err(|error| format!("{id}: {error:?}"))?;
        steps.push(HostScenarioStep {
            id,
            host_command,
            created: encode_created_identities(&result.created)
                .map_err(|error| format!("{id}: {error:?}"))?,
            outbound_change: result.outbound_change.clone(),
            state_hash_hex: result.state_hash.to_hex(),
        });
        Ok(result.created)
    };
    let first_component =
        |created: &[CreatedIdentity], what: &str| -> Result<collab_types::ComponentId, String> {
            match created.first() {
                Some(CreatedIdentity::Component(component)) => Ok(*component),
                other => Err(format!("{what} reports its component first: {other:?}")),
            }
        };
    let paragraph = || -> Result<Command, String> {
        Ok(Command::CreateComponent {
            definition: official_pinned_key("core.paragraph")?,
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
    };

    let created = run(&mut runtime, "root-text", vec![Command::CreateRootText])?;
    let text = match created.as_slice() {
        [CreatedIdentity::RootText(text)] => *text,
        other => {
            return Err(format!(
                "the root text creation reports its text: {other:?}"
            ))
        }
    };
    run(
        &mut runtime,
        "write-and-mention",
        vec![
            Command::InsertText {
                text_id: text,
                scalar_index: 0,
                text: "Hello world".into(),
            },
            Command::InsertInline {
                text_id: text,
                scalar_index: 5,
                kind: collab_types::inline_catalog::InlineKind::Mention,
                value: CanonicalValue::Map(vec![
                    (
                        CanonicalValue::Text("ref".into()),
                        CanonicalValue::Text("user:1".into()),
                    ),
                    (
                        CanonicalValue::Text("label".into()),
                        CanonicalValue::Text("Ada".into()),
                    ),
                ]),
            },
        ],
    )?;
    let dataset_command = create_dataset_command(
        &runtime,
        &[
            DatasetField {
                field_id: "label".into(),
                field_type: DatasetFieldType::Text,
            },
            DatasetField {
                field_id: "score".into(),
                field_type: DatasetFieldType::Int,
            },
        ],
    )
    .map_err(|error| format!("dataset command: {error:?}"))?;
    let created = run(&mut runtime, "dataset", vec![dataset_command])?;
    let dataset = first_component(&created, "the dataset creation")?;
    run(
        &mut runtime,
        "cells",
        vec![
            set_dataset_cell_command(
                dataset,
                "r1",
                "label",
                &DatasetCellValue::Text("alpha".into()),
            )
            .map_err(|error| format!("cell command: {error:?}"))?,
            set_dataset_cell_command(dataset, "r1", "score", &DatasetCellValue::Int(7))
                .map_err(|error| format!("cell command: {error:?}"))?,
        ],
    )?;
    let view_command = create_table_view_command(&runtime, dataset)
        .map_err(|error| format!("table view command: {error:?}"))?;
    let created = run(&mut runtime, "table-view", vec![view_command])?;
    let table_view = first_component(&created, "the table view creation")?;
    let created = run(&mut runtime, "paragraph", vec![paragraph()?])?;
    let tombstoned = first_component(&created, "the paragraph creation")?;
    run(
        &mut runtime,
        "attach-paragraph",
        vec![Command::AttachComponent {
            component_id: tombstoned,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        }],
    )?;
    run(
        &mut runtime,
        "tombstone-paragraph",
        vec![Command::TombstoneComponent {
            component_id: tombstoned,
        }],
    )?;
    let created = run(&mut runtime, "loose-paragraph", vec![paragraph()?])?;
    let detached = first_component(&created, "the loose paragraph creation")?;
    let created = run(
        &mut runtime,
        "comment",
        vec![Command::CreateTextComment {
            text_id: text,
            start_scalar: 0,
            end_scalar: 5,
            body: "first".into(),
            created_by: MetadataValue::Text("ana".into()),
            quoted_context: Some("Hello".into()),
        }],
    )?;
    let comment = match created.as_slice() {
        [CreatedIdentity::Comment(comment)] => *comment,
        other => {
            return Err(format!(
                "the comment creation reports its thread: {other:?}"
            ))
        }
    };
    run(
        &mut runtime,
        "reply",
        vec![Command::AppendComment {
            comment_id: comment,
            body: "second".into(),
            author: MetadataValue::Bytes(vec![0x01, 0x02]),
        }],
    )?;
    run(
        &mut runtime,
        "resolve",
        vec![Command::SetCommentStatus {
            comment_id: comment,
            status: CommentStatus::Resolved,
        }],
    )?;

    let state_hash_hex = runtime
        .state_hash()
        .map_err(|error| format!("state hash: {error:?}"))?
        .to_hex();
    let mut replica = fresh_runtime(REPLICA);
    for step in &steps {
        replica
            .apply_change(&step.outbound_change)
            .map_err(|error| format!("{}: replica apply: {error:?}", step.id))?;
    }
    let replica_hash = replica
        .state_hash()
        .map_err(|error| format!("replica state hash: {error:?}"))?
        .to_hex();
    if replica_hash != state_hash_hex {
        return Err("the replica of the read coverage scenario does not converge".into());
    }
    let mut reads = Vec::new();
    for (id, query) in [
        ("root-texts", ReadQuery::RootTexts),
        ("text", ReadQuery::Text(text)),
        ("dataset", ReadQuery::Component(dataset)),
        ("table-view", ReadQuery::Component(table_view)),
        (
            "root-children",
            ReadQuery::Children(PlacementTarget::ScopeRoot),
        ),
        ("tombstoned", ReadQuery::Component(tombstoned)),
        ("detached", ReadQuery::Component(detached)),
        ("comment-ids", ReadQuery::CommentIds),
        ("comment", ReadQuery::Comment(comment)),
        ("scope-policy", ReadQuery::ScopePolicy),
    ] {
        let query_bytes = encode_read_query(&query).map_err(|error| format!("{id}: {error:?}"))?;
        let view = runtime
            .read(&query_bytes)
            .map_err(|error| format!("read {id}: {error:?}"))?;
        if replica
            .read(&query_bytes)
            .map_err(|error| format!("replica read {id}: {error:?}"))?
            != view
        {
            return Err(format!("read {id}: the replica returns another view"));
        }
        reads.push((id, query_bytes, view));
    }
    Ok(ReadScenario {
        id: "read-coverage",
        actor: AUTHOR,
        replica_actor: REPLICA,
        steps,
        reads,
        snapshot_blob: runtime
            .current_snapshot()
            .snapshot_blob_bytes()
            .map_err(|error| format!("snapshot: {error:?}"))?,
        state_hash_hex,
    })
}

/// One step of a read scenario with a remote actor: a host command of the author, or a change of
/// the remote actor that the author applies.
pub enum ConcurrentStep {
    Host(HostScenarioStep),
    Remote {
        id: &'static str,
        change: Vec<u8>,
        state_hash_hex: String,
    },
}

/// A read scenario built from two actors (step 2 review, finding R3).
pub struct ConcurrentReadScenario {
    pub id: &'static str,
    pub actor: [u8; 16],
    pub remote_actor: [u8; 16],
    pub replica_actor: [u8; 16],
    pub steps: Vec<ConcurrentStep>,
    pub reads: Vec<(&'static str, Vec<u8>, Vec<u8>)>,
    pub snapshot_blob: Vec<u8>,
    pub state_hash_hex: String,
}

/// The read concurrency scenario. Its reads hold what one actor alone cannot produce and what the
/// two other scenarios do not reach: a register with two concurrent candidates, a register whose
/// winning candidate is a Clear, a thread whose display order is not the order of its operation
/// identities, a status with two concurrent candidates, a slot with three children whose index
/// order is not their identity order, a deleted inline atom, a cleared map key, map keys of
/// different byte lengths, two mark keys, three root texts, two comments, a comment on an empty
/// range with text inserted at it, a text that starts with U+FEFF, an integer below -2^63, and a
/// value nested 40 arrays deep. The remote actor identity is less than the author identity, so a
/// remote operation that causally follows an author operation has the lesser OperationId.
pub fn read_concurrency_scenario() -> Result<ConcurrentReadScenario, String> {
    use collab_history::{
        encode_created_identities, encode_host_step, encode_host_transaction, encode_read_query,
        FieldView, ReadQuery,
    };
    use collab_runtime::DocumentRuntime;
    use collab_types::inline_catalog::InlineKind;
    use collab_types::{
        BlockRef, Command, CommentId, CommentStatus, ComponentId, CreatedIdentity,
        MarkBoundaryMode, MarkValue, MetadataValue, PlacementTarget, TextId, TransactionMetadata,
    };
    const AUTHOR: [u8; 16] = [0x1e; 16];
    const REMOTE: [u8; 16] = [0x1a; 16];
    const REPLICA: [u8; 16] = [0x1f; 16];

    // The author commits one host command. Returns what it created and its outbound change.
    fn host(
        author: &mut DocumentRuntime,
        steps: &mut Vec<ConcurrentStep>,
        id: &'static str,
        commands: Vec<Command>,
    ) -> Result<(Vec<CreatedIdentity>, Vec<u8>), String> {
        let host_command = if commands.len() == 1 {
            encode_host_step(&commands[0])
        } else {
            encode_host_transaction(&commands)
        }
        .map_err(|error| format!("{id}: {error:?}"))?;
        let metadata = TransactionMetadata {
            undoable: true,
            ..TransactionMetadata::default()
        };
        let result = author
            .transact(metadata, &commands)
            .map_err(|error| format!("{id}: {error:?}"))?;
        steps.push(ConcurrentStep::Host(HostScenarioStep {
            id,
            host_command,
            created: encode_created_identities(&result.created)
                .map_err(|error| format!("{id}: {error:?}"))?,
            outbound_change: result.outbound_change.clone(),
            state_hash_hex: result.state_hash.to_hex(),
        }));
        Ok((result.created, result.outbound_change))
    }
    // The remote actor receives a change of the author.
    fn give(remote: &mut DocumentRuntime, what: &str, change: &[u8]) -> Result<(), String> {
        let applied = remote
            .apply_change(change)
            .map_err(|error| format!("{what}: remote apply: {error:?}"))?;
        if applied.pending_changes != 0 {
            return Err(format!("{what}: the remote actor holds the change pending"));
        }
        Ok(())
    }
    // The author commits one host command and the remote actor receives it at once.
    fn shared(
        author: &mut DocumentRuntime,
        remote: &mut DocumentRuntime,
        steps: &mut Vec<ConcurrentStep>,
        id: &'static str,
        commands: Vec<Command>,
    ) -> Result<Vec<CreatedIdentity>, String> {
        let (created, change) = host(author, steps, id, commands)?;
        give(remote, id, &change)?;
        Ok(created)
    }
    // The remote actor commits. The author has not seen the change that this returns.
    fn remote_commit(
        remote: &mut DocumentRuntime,
        what: &str,
        commands: Vec<Command>,
    ) -> Result<Vec<u8>, String> {
        let metadata = TransactionMetadata {
            undoable: true,
            ..TransactionMetadata::default()
        };
        remote
            .transact(metadata, &commands)
            .map(|result| result.outbound_change)
            .map_err(|error| format!("{what}: {error:?}"))
    }
    // The author applies a change of the remote actor: one recorded step.
    fn deliver(
        author: &mut DocumentRuntime,
        steps: &mut Vec<ConcurrentStep>,
        id: &'static str,
        change: &[u8],
    ) -> Result<(), String> {
        let applied = author
            .apply_change(change)
            .map_err(|error| format!("{id}: author apply: {error:?}"))?;
        if applied.pending_changes != 0 {
            return Err(format!("{id}: the author holds the change pending"));
        }
        steps.push(ConcurrentStep::Remote {
            id,
            change: change.to_vec(),
            state_hash_hex: applied.state_hash.to_hex(),
        });
        Ok(())
    }
    fn component_of(created: &[CreatedIdentity], what: &str) -> Result<ComponentId, String> {
        match created.first() {
            Some(CreatedIdentity::Component(component)) => Ok(*component),
            other => Err(format!("{what} reports its component first: {other:?}")),
        }
    }
    fn root_text_of(created: &[CreatedIdentity], what: &str) -> Result<TextId, String> {
        match created {
            [CreatedIdentity::RootText(text)] => Ok(*text),
            other => Err(format!("{what} reports its root text: {other:?}")),
        }
    }
    fn comment_of(created: &[CreatedIdentity], what: &str) -> Result<CommentId, String> {
        match created {
            [CreatedIdentity::Comment(comment)] => Ok(*comment),
            other => Err(format!("{what} reports its thread: {other:?}")),
        }
    }
    fn create(type_id: &str) -> Result<Command, String> {
        Ok(Command::CreateComponent {
            definition: official_pinned_key(type_id)?,
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
    }
    fn set(component_id: ComponentId, field: &str, key: Option<&str>, value: MarkValue) -> Command {
        Command::SetField {
            component_id,
            field: field.into(),
            key: key.map(str::to_owned),
            value,
        }
    }
    fn text(value: &str) -> CanonicalValue {
        CanonicalValue::Text(value.into())
    }
    // A map with text keys. The callers list the keys in canonical order (shorter first).
    fn record(entries: &[(&str, CanonicalValue)]) -> CanonicalValue {
        CanonicalValue::Map(
            entries
                .iter()
                .map(|(key, value)| (text(key), value.clone()))
                .collect(),
        )
    }
    // An Excalidraw element: its map key is its `id` (ADR-0023 decision 4).
    fn element(id: &str) -> CanonicalValue {
        record(&[
            ("id", text(id)),
            ("type", text("rectangle")),
            ("index", text("a0")),
        ])
    }
    fn attach(component_id: ComponentId, target: &PlacementTarget, before: BlockRef) -> Command {
        Command::AttachComponent {
            component_id,
            target: target.clone(),
            before,
            after: BlockRef::End,
        }
    }
    fn mark(text_id: TextId, start_scalar: usize, end_scalar: usize, key: &str) -> Command {
        Command::SetMark {
            text_id,
            start_scalar,
            end_scalar,
            key: key.into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        }
    }

    let mut author = fresh_runtime(AUTHOR);
    let mut remote = fresh_runtime(REMOTE);
    let mut steps: Vec<ConcurrentStep> = Vec::new();

    // Three root texts: one that starts with U+FEFF, one for the comment on an empty range, and
    // one that stays empty.
    let created = shared(
        &mut author,
        &mut remote,
        &mut steps,
        "root-text-1",
        vec![Command::CreateRootText],
    )?;
    let bom_text = root_text_of(&created, "root-text-1")?;
    let created = shared(
        &mut author,
        &mut remote,
        &mut steps,
        "root-text-2",
        vec![Command::CreateRootText],
    )?;
    let gap_text = root_text_of(&created, "root-text-2")?;
    let created = shared(
        &mut author,
        &mut remote,
        &mut steps,
        "root-text-3",
        vec![Command::CreateRootText],
    )?;
    let empty_text = root_text_of(&created, "root-text-3")?;

    // U+FEFF, "Hello", an inline atom, " brave", an inline atom, " new world": 24 scalars.
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "write",
        vec![
            Command::InsertText {
                text_id: bom_text,
                scalar_index: 0,
                text: "\u{feff}Hello brave new world".into(),
            },
            Command::InsertInline {
                text_id: bom_text,
                scalar_index: 6,
                kind: InlineKind::Mention,
                value: record(&[("ref", text("user:1")), ("label", text("Ada"))]),
            },
            Command::InsertInline {
                text_id: bom_text,
                scalar_index: 13,
                kind: InlineKind::Mention,
                value: record(&[("ref", text("user:2")), ("label", text("Bo"))]),
            },
        ],
    )?;
    // Two mark keys; the ranges of the bold key are created from right to left.
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "marks",
        vec![
            mark(bom_text, 19, 24, "core.italic"),
            mark(bom_text, 15, 18, "core.bold"),
            mark(bom_text, 1, 6, "core.bold"),
        ],
    )?;
    // The second inline atom is deleted: a text view lists visible atoms only.
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "delete-inline",
        vec![Command::DeleteText {
            text_id: bom_text,
            start_scalar: 13,
            end_scalar: 14,
        }],
    )?;
    // A comment on an empty range, then text inserted at its position (SPEC-010: the thread
    // resolves as collapsed).
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "second-text",
        vec![Command::InsertText {
            text_id: gap_text,
            scalar_index: 0,
            text: "abcdefg".into(),
        }],
    )?;
    let created = shared(
        &mut author,
        &mut remote,
        &mut steps,
        "empty-range-comment",
        vec![Command::CreateTextComment {
            text_id: gap_text,
            start_scalar: 3,
            end_scalar: 3,
            body: "gap".into(),
            created_by: MetadataValue::Text("ana".into()),
            quoted_context: None,
        }],
    )?;
    let collapsed = comment_of(&created, "empty-range-comment")?;
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "fill-gap",
        vec![Command::InsertText {
            text_id: gap_text,
            scalar_index: 3,
            text: "XY".into(),
        }],
    )?;

    // A quote at the root with three paragraphs in its slot, attached in descending identity
    // order, so the index order of the slot is not the identity order. A fourth paragraph is
    // attached and detached, and a fifth is attached and tombstoned.
    let created = shared(
        &mut author,
        &mut remote,
        &mut steps,
        "quote",
        vec![create("core.blockquote")?],
    )?;
    let quote = component_of(&created, "quote")?;
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "attach-quote",
        vec![attach(quote, &PlacementTarget::ScopeRoot, BlockRef::Start)],
    )?;
    let mut paragraphs = Vec::new();
    for id in [
        "paragraph-1",
        "paragraph-2",
        "paragraph-3",
        "paragraph-4",
        "paragraph-5",
    ] {
        let created = shared(
            &mut author,
            &mut remote,
            &mut steps,
            id,
            vec![create("core.paragraph")?],
        )?;
        paragraphs.push(component_of(&created, id)?);
    }
    let (extra, doomed) = (paragraphs[3], paragraphs[4]);
    let mut kids = paragraphs[..3].to_vec();
    kids.sort();
    kids.reverse();
    let slot = PlacementTarget::ComponentSlot {
        parent: quote,
        slot: "content".into(),
    };
    let mut previous = BlockRef::Start;
    for (id, child) in ["attach-child-1", "attach-child-2", "attach-child-3"]
        .into_iter()
        .zip(kids.iter().copied())
    {
        shared(
            &mut author,
            &mut remote,
            &mut steps,
            id,
            vec![attach(child, &slot, previous)],
        )?;
        previous = BlockRef::Component(child);
    }
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "attach-extra",
        vec![attach(extra, &slot, previous)],
    )?;
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "detach-extra",
        vec![Command::DetachComponent {
            component_id: extra,
        }],
    )?;
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "attach-doomed",
        vec![attach(doomed, &slot, previous)],
    )?;
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "tombstone-doomed",
        vec![Command::TombstoneComponent {
            component_id: doomed,
        }],
    )?;
    if author
        .children_view(&slot)
        .map_err(|error| format!("children of the quote: {error:?}"))?
        != kids
    {
        return Err("the children of the quote are not in the order of their attachment".into());
    }

    // A drawing: a map with keys of different byte lengths, one cleared key, and a register with
    // an integer below -2^63, a text that starts with U+FEFF, and a value nested 40 arrays deep.
    let created = shared(
        &mut author,
        &mut remote,
        &mut steps,
        "drawing",
        vec![create("core.excalidraw")?],
    )?;
    let drawing = component_of(&created, "drawing")?;
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "elements",
        vec![
            set(drawing, "elements", Some("b"), MarkValue::Set(element("b"))),
            set(
                drawing,
                "elements",
                Some("aa"),
                MarkValue::Set(element("aa")),
            ),
            set(
                drawing,
                "elements",
                Some("\u{e9}"),
                MarkValue::Set(element("\u{e9}")),
            ),
            set(
                drawing,
                "elements",
                Some("gone"),
                MarkValue::Set(element("gone")),
            ),
        ],
    )?;
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "clear-element",
        vec![set(drawing, "elements", Some("gone"), MarkValue::Clear)],
    )?;
    let mut deep = CanonicalValue::Int(0);
    for _ in 0..40 {
        deep = CanonicalValue::Array(vec![deep]);
    }
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "app-state",
        vec![set(
            drawing,
            "app_state",
            None,
            MarkValue::Set(record(&[
                ("n", CanonicalValue::Int(-(1i128 << 63) - 1)),
                ("bom", text("\u{feff}x")),
                ("deep", deep),
            ])),
        )],
    )?;

    // Concurrent register writes on the first child. Both actors hold `text_align = left`; then
    // the author sets `indent` and clears `text_align` while the remote actor, which has seen
    // neither, sets both. The author identity is the greater, so its candidates win: `indent`
    // reads 3 and `text_align` reads unset.
    let contested = kids[0];
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "align-left",
        vec![set(
            contested,
            "text_align",
            None,
            MarkValue::Set(text("left")),
        )],
    )?;
    let (_, author_indent) = host(
        &mut author,
        &mut steps,
        "indent-author",
        vec![set(
            contested,
            "indent",
            None,
            MarkValue::Set(CanonicalValue::Int(3)),
        )],
    )?;
    let (_, author_clear) = host(
        &mut author,
        &mut steps,
        "align-clear",
        vec![set(contested, "text_align", None, MarkValue::Clear)],
    )?;
    let remote_indent = remote_commit(
        &mut remote,
        "remote indent",
        vec![set(
            contested,
            "indent",
            None,
            MarkValue::Set(CanonicalValue::Int(5)),
        )],
    )?;
    let remote_align = remote_commit(
        &mut remote,
        "remote align",
        vec![set(
            contested,
            "text_align",
            None,
            MarkValue::Set(text("center")),
        )],
    )?;
    deliver(&mut author, &mut steps, "remote-indent", &remote_indent)?;
    deliver(&mut author, &mut steps, "remote-align", &remote_align)?;
    give(&mut remote, "indent-author", &author_indent)?;
    give(&mut remote, "align-clear", &author_clear)?;
    let view = author
        .component_view(contested)
        .map_err(|error| format!("contested paragraph: {error:?}"))?;
    let indent_is_the_authors = matches!(
        view.fields.get("indent"),
        Some(FieldView::Value(Some(CanonicalValue::Int(3))))
    );
    let align_is_cleared = matches!(view.fields.get("text_align"), Some(FieldView::Value(None)));
    if !indent_is_the_authors || !align_is_cleared {
        return Err(format!(
            "the concurrent register writes do not read as the author's candidates: {:?}",
            view.fields
        ));
    }

    // A thread: the author opens it, the remote actor replies after it saw the thread, and the
    // author replies after it saw that reply. The display order is first, from remote, third; the
    // order of the operation identities is from remote, first, third.
    let created = shared(
        &mut author,
        &mut remote,
        &mut steps,
        "comment",
        vec![Command::CreateTextComment {
            text_id: bom_text,
            start_scalar: 1,
            end_scalar: 6,
            body: "first".into(),
            created_by: MetadataValue::Text("ana".into()),
            quoted_context: Some("Hello".into()),
        }],
    )?;
    let thread = comment_of(&created, "comment")?;
    let remote_reply = remote_commit(
        &mut remote,
        "remote reply",
        vec![Command::AppendComment {
            comment_id: thread,
            body: "from remote".into(),
            author: MetadataValue::Text("bo".into()),
        }],
    )?;
    deliver(&mut author, &mut steps, "remote-reply", &remote_reply)?;
    shared(
        &mut author,
        &mut remote,
        &mut steps,
        "reply",
        vec![Command::AppendComment {
            comment_id: thread,
            body: "third".into(),
            author: MetadataValue::Bytes(vec![0x01, 0x02]),
        }],
    )?;
    // Concurrent status writes: the remote actor resolves while the author, which has not seen
    // that, resolves and reopens. The candidates are the remote resolve and the author reopen; the
    // author identity is the greater, so the thread reads open.
    let remote_resolve = remote_commit(
        &mut remote,
        "remote resolve",
        vec![Command::SetCommentStatus {
            comment_id: thread,
            status: CommentStatus::Resolved,
        }],
    )?;
    let (_, author_resolve) = host(
        &mut author,
        &mut steps,
        "resolve",
        vec![Command::SetCommentStatus {
            comment_id: thread,
            status: CommentStatus::Resolved,
        }],
    )?;
    let (_, author_reopen) = host(
        &mut author,
        &mut steps,
        "reopen",
        vec![Command::SetCommentStatus {
            comment_id: thread,
            status: CommentStatus::Open,
        }],
    )?;
    deliver(&mut author, &mut steps, "remote-resolve", &remote_resolve)?;
    give(&mut remote, "resolve", &author_resolve)?;
    give(&mut remote, "reopen", &author_reopen)?;
    let view = author
        .comment_view(thread)
        .map_err(|error| format!("thread: {error:?}"))?;
    let bodies: Vec<&str> = view
        .messages
        .iter()
        .map(|(_, message)| message.body.as_str())
        .collect();
    if view.status != CommentStatus::Open || bodies != ["first", "from remote", "third"] {
        return Err(format!(
            "the thread does not read as open with its messages in causal order: {:?} {bodies:?}",
            view.status
        ));
    }

    let state_hash_hex = author
        .state_hash()
        .map_err(|error| format!("state hash: {error:?}"))?
        .to_hex();
    if remote
        .state_hash()
        .map_err(|error| format!("remote state hash: {error:?}"))?
        .to_hex()
        != state_hash_hex
    {
        return Err("the remote actor of the read concurrency scenario does not converge".into());
    }
    // A third replica receives every change in the order of the steps.
    let mut replica = fresh_runtime(REPLICA);
    for step in &steps {
        let (id, change) = match step {
            ConcurrentStep::Host(step) => (step.id, &step.outbound_change),
            ConcurrentStep::Remote { id, change, .. } => (*id, change),
        };
        replica
            .apply_change(change)
            .map_err(|error| format!("{id}: replica apply: {error:?}"))?;
    }
    if replica
        .state_hash()
        .map_err(|error| format!("replica state hash: {error:?}"))?
        .to_hex()
        != state_hash_hex
    {
        return Err("the replica of the read concurrency scenario does not converge".into());
    }
    let mut reads = Vec::new();
    for (id, query) in [
        ("root-texts", ReadQuery::RootTexts),
        ("bom-text", ReadQuery::Text(bom_text)),
        ("gap-text", ReadQuery::Text(gap_text)),
        ("empty-text", ReadQuery::Text(empty_text)),
        (
            "root-children",
            ReadQuery::Children(PlacementTarget::ScopeRoot),
        ),
        ("quote", ReadQuery::Component(quote)),
        ("quote-children", ReadQuery::Children(slot.clone())),
        ("contested-paragraph", ReadQuery::Component(contested)),
        ("last-child", ReadQuery::Component(kids[2])),
        ("detached-child", ReadQuery::Component(extra)),
        ("tombstoned-child", ReadQuery::Component(doomed)),
        ("drawing", ReadQuery::Component(drawing)),
        ("comment-ids", ReadQuery::CommentIds),
        ("thread", ReadQuery::Comment(thread)),
        ("collapsed", ReadQuery::Comment(collapsed)),
    ] {
        let query_bytes = encode_read_query(&query).map_err(|error| format!("{id}: {error:?}"))?;
        let view = author
            .read(&query_bytes)
            .map_err(|error| format!("read {id}: {error:?}"))?;
        for (who, other) in [("remote", &remote), ("replica", &replica)] {
            if other
                .read(&query_bytes)
                .map_err(|error| format!("{who} read {id}: {error:?}"))?
                != view
            {
                return Err(format!("read {id}: the {who} returns another view"));
            }
        }
        reads.push((id, query_bytes, view));
    }
    Ok(ConcurrentReadScenario {
        id: "read-concurrency",
        actor: AUTHOR,
        remote_actor: REMOTE,
        replica_actor: REPLICA,
        steps,
        reads,
        snapshot_blob: author
            .current_snapshot()
            .snapshot_blob_bytes()
            .map_err(|error| format!("snapshot: {error:?}"))?,
        state_hash_hex,
    })
}

/// The host-command goldens file (RM4.5 R4), built whole from the reference encoders and the
/// reference runtime. Nothing is read back from an existing file: the commands are encoded by
/// `collab_history::encode_host_step`, the transactions by `encode_host_transaction`, the created
/// lists come from real commits, and every rejection must be refused by the reference decoder.
pub fn host_command_goldens_output() -> Result<String, String> {
    use collab_history::{
        decode_created_identities, decode_host_command, encode_created_identities,
        encode_host_conditional_transaction, encode_host_step, encode_host_transaction,
        HostCommand, HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG,
    };
    use collab_types::{
        CanonicalValue, ChangeId, ComponentId, ComponentLifecycleKind, KernelStateHash, MarkValue,
        PlacementTarget, TextId, TransactionPrecondition,
    };
    let cases = host_command_cases()?;
    let mut commands = Vec::new();
    for (id, name, tag, command) in &cases {
        let bytes = encode_host_step(command).map_err(|error| format!("{id}: {error:?}"))?;
        if decode_host_command(&bytes).map_err(|error| format!("{id}: {error:?}"))?
            != HostCommand::Step(command.clone())
        {
            return Err(format!("{id}: the reference does not round trip"));
        }
        commands.push(serde_json::json!({
            "id": id,
            "tag": tag,
            "command": name,
            "canonical_cbor_hex": hex_string(&bytes),
        }));
    }
    let command_named = |id: &str| -> Result<collab_types::Command, String> {
        cases
            .iter()
            .find(|(candidate, ..)| *candidate == id)
            .map(|(.., command)| command.clone())
            .ok_or_else(|| format!("no host command {id}"))
    };
    let mut transactions = Vec::new();
    for (id, members) in [
        ("text-edit-batch", vec!["insert-text", "set-mark"]),
        (
            "text-and-inline-batch",
            vec!["insert-text", "insert-inline"],
        ),
        ("single-command-batch", vec!["delete-text"]),
        (
            "component-and-comment-batch",
            vec!["create-component", "create-comment"],
        ),
        (
            "root-text-and-insert-batch",
            vec!["create-root-text", "insert-text"],
        ),
    ] {
        let batch = members
            .iter()
            .map(|member| command_named(member))
            .collect::<Result<Vec<_>, _>>()?;
        let bytes = encode_host_transaction(&batch).map_err(|error| format!("{id}: {error:?}"))?;
        if decode_host_command(&bytes).map_err(|error| format!("{id}: {error:?}"))?
            != HostCommand::Transaction(batch)
        {
            return Err(format!("{id}: the reference does not round trip"));
        }
        transactions.push(serde_json::json!({
            "id": id,
            "tag": 14,
            "members": members,
            "canonical_cbor_hex": hex_string(&bytes),
        }));
    }
    let mut conditional_transactions = Vec::new();
    for (id, precondition_tags, preconditions, members) in [
        (
            "frontier-and-state-hash-guard",
            vec![0_u64, 1],
            vec![
                TransactionPrecondition::FrontierEquals(std::collections::BTreeSet::from([
                    ChangeId::from_bytes([0x11; 32]),
                    ChangeId::from_bytes([0x22; 32]),
                ])),
                TransactionPrecondition::StateHashEquals(KernelStateHash::from_bytes([0x33; 32])),
            ],
            vec!["insert-text", "set-mark"],
        ),
        (
            "text-and-text-hash-guard",
            vec![2_u64, 3],
            vec![
                TransactionPrecondition::TextEquals {
                    text_id: TextId::from_bytes([0x04; 16]),
                    expected: "hello".into(),
                },
                TransactionPrecondition::TextHashEquals {
                    text_id: TextId::from_bytes([0x04; 16]),
                    expected_sha256: [0x44; 32],
                },
            ],
            vec!["insert-text"],
        ),
        (
            "component-lifecycle-field-and-slot-guard",
            vec![4_u64, 5, 5, 6],
            vec![
                TransactionPrecondition::ComponentLifecycleKind {
                    component_id: ComponentId::from_bytes([0x05; 16]),
                    expected: ComponentLifecycleKind::Attached,
                },
                TransactionPrecondition::FieldValueEquals {
                    component_id: ComponentId::from_bytes([0x05; 16]),
                    field: "level".into(),
                    key: None,
                    expected: MarkValue::Set(CanonicalValue::Int(2)),
                },
                TransactionPrecondition::FieldValueEquals {
                    component_id: ComponentId::from_bytes([0x05; 16]),
                    field: "attrs".into(),
                    key: Some("k".into()),
                    expected: MarkValue::Clear,
                },
                TransactionPrecondition::SlotChildrenEquals {
                    target: PlacementTarget::ComponentSlot {
                        parent: ComponentId::from_bytes([0x05; 16]),
                        slot: "content".into(),
                    },
                    expected_children: vec![ComponentId::from_bytes([0x06; 16])],
                },
            ],
            vec!["create-component", "create-comment"],
        ),
        (
            "subtree-hash-guard",
            vec![7_u64, 7],
            vec![
                TransactionPrecondition::SubtreeHashEquals {
                    component_id: ComponentId::from_bytes([0x05; 16]),
                    include_texts: true,
                    include_comments: false,
                    max_depth: Some(3),
                    expected_subtree_sha256: [0x55; 32],
                },
                TransactionPrecondition::SubtreeHashEquals {
                    component_id: ComponentId::from_bytes([0x05; 16]),
                    include_texts: true,
                    include_comments: true,
                    max_depth: None,
                    expected_subtree_sha256: [0x66; 32],
                },
            ],
            vec!["delete-text"],
        ),
    ] {
        let batch = members
            .iter()
            .map(|member| command_named(member))
            .collect::<Result<Vec<_>, _>>()?;
        let bytes = encode_host_conditional_transaction(&preconditions, &batch)
            .map_err(|error| format!("{id}: {error:?}"))?;
        if decode_host_command(&bytes).map_err(|error| format!("{id}: {error:?}"))?
            != (HostCommand::ConditionalTransaction {
                preconditions,
                commands: batch,
            })
        {
            return Err(format!("{id}: the reference does not round trip"));
        }
        conditional_transactions.push(serde_json::json!({
            "id": id,
            "tag": HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG,
            "precondition_tags": precondition_tags,
            "members": members,
            "canonical_cbor_hex": hex_string(&bytes),
        }));
    }
    let mut created = Vec::new();
    for (id, identities) in host_created_identity_cases()? {
        let bytes =
            encode_created_identities(&identities).map_err(|error| format!("{id}: {error:?}"))?;
        if decode_created_identities(&bytes).map_err(|error| format!("{id}: {error:?}"))?
            != identities
        {
            return Err(format!("{id}: the reference does not round trip"));
        }
        let kinds: Vec<u64> = identities
            .iter()
            .map(|identity| match identity {
                collab_types::CreatedIdentity::Component(_) => 0,
                collab_types::CreatedIdentity::Text(_) => 1,
                collab_types::CreatedIdentity::Comment(_) => 2,
                collab_types::CreatedIdentity::RootText(_) => 3,
            })
            .collect();
        created.push(serde_json::json!({
            "id": id,
            "kinds": kinds,
            "canonical_cbor_hex": hex_string(&bytes),
        }));
    }
    let mut rejections = Vec::new();
    for (id, rule, layer, error, bytes) in host_rejection_cases()? {
        let reference = match rule {
            "host-command" => decode_host_command(&bytes).map(|_| ()),
            _ => decode_created_identities(&bytes).map(|_| ()),
        };
        let family_matches = match (layer, &reference) {
            ("canonical" | "malformed", Err(collab_types::CollabError::Codec(_))) => true,
            (
                "schema",
                Err(
                    collab_types::CollabError::Structural(_)
                    | collab_types::CollabError::InvalidIdLength { .. },
                ),
            ) => true,
            // A kind outside the closed set is refused by the CDDL rule, and the reference gives it
            // the class of the text catalogs (ADR-0024 decision 1, rule I5).
            ("schema", Err(collab_types::CollabError::InvalidRange)) => {
                error == Some("InvalidRange")
            }
            ("semantic", Err(collab_types::CollabError::InvalidRange)) => {
                error == Some("InvalidRange")
            }
            _ => false,
        };
        if !family_matches {
            return Err(format!(
                "{id}: the reference must refuse this case in the {layer} layer, got {reference:?}"
            ));
        }
        let mut case = serde_json::json!({
            "id": id,
            "rule": rule,
            "cbor_hex": hex_string(&bytes),
            "expected_layer": layer,
        });
        if let Some(error) = error {
            case["expected_error"] = Value::String(error.into());
        }
        rejections.push(case);
    }
    // The registry-keys list of a fresh runtime (RM4.5 R5): the keys of the official registry,
    // read by arca_runtime_registry_keys and ArcaRuntime.registryKeys, sorted by definition hash.
    let official = collab_snapshot::kernel::ComponentRegistry::official();
    let registry_keys_bytes = official
        .keys_cbor()
        .map_err(|error| format!("registry keys: {error:?}"))?;
    let registry_keys = vec![serde_json::json!({
        "id": "official-registry",
        "entries": official.definitions().count(),
        "canonical_cbor_hex": hex_string(&registry_keys_bytes),
    })];
    // C3: the host-defined block scenario, every step a real commit of the reference runtime.
    let scenario = host_block_scenario()?;
    let scenarios = vec![serde_json::json!({
        "id": scenario.id,
        "actor_id_hex": hex_string(&scenario.actor),
        "replica_actor_id_hex": hex_string(&scenario.replica_actor),
        "definition_type_id": scenario.definition_type_id,
        "definition_hash_hex": hex_string(&scenario.definition_hash),
        "steps": scenario.steps.iter().map(|step| serde_json::json!({
            "id": step.id,
            "host_command_cbor_hex": hex_string(&step.host_command),
            "created_identities_cbor_hex": hex_string(&step.created),
            "outbound_change_cbor_hex": hex_string(&step.outbound_change),
            "kernel_state_hash": step.state_hash_hex,
        })).collect::<Vec<_>>(),
        "texts": scenario.texts.iter().map(|(text_id, visible)| serde_json::json!({
            "text_id_hex": text_id.to_hex(),
            "visible_text": visible,
        })).collect::<Vec<_>>(),
        "reads": scenario.reads.iter().map(|(id, query, view)| serde_json::json!({
            "id": id,
            "query_cbor_hex": hex_string(query),
            "view_cbor_hex": hex_string(view),
        })).collect::<Vec<_>>(),
        "registry_keys_cbor_hex": hex_string(&scenario.registry_keys),
        "snapshot_blob_hex": hex_string(&scenario.snapshot_blob),
        "kernel_state_hash": scenario.state_hash_hex,
    })];
    // Step 2: the read coverage scenario, commands and reads only.
    let coverage = read_coverage_scenario()?;
    let mut read_scenarios = vec![serde_json::json!({
        "id": coverage.id,
        "actor_id_hex": hex_string(&coverage.actor),
        "replica_actor_id_hex": hex_string(&coverage.replica_actor),
        "steps": coverage.steps.iter().map(|step| serde_json::json!({
            "id": step.id,
            "host_command_cbor_hex": hex_string(&step.host_command),
            "created_identities_cbor_hex": hex_string(&step.created),
            "outbound_change_cbor_hex": hex_string(&step.outbound_change),
            "kernel_state_hash": step.state_hash_hex,
        })).collect::<Vec<_>>(),
        "reads": coverage.reads.iter().map(|(id, query, view)| serde_json::json!({
            "id": id,
            "query_cbor_hex": hex_string(query),
            "view_cbor_hex": hex_string(view),
        })).collect::<Vec<_>>(),
        "snapshot_blob_hex": hex_string(&coverage.snapshot_blob),
        "kernel_state_hash": coverage.state_hash_hex,
    })];
    // Step 2 review, finding R3: the read scenario with a remote actor.
    let concurrency = read_concurrency_scenario()?;
    read_scenarios.push(serde_json::json!({
        "id": concurrency.id,
        "actor_id_hex": hex_string(&concurrency.actor),
        "remote_actor_id_hex": hex_string(&concurrency.remote_actor),
        "replica_actor_id_hex": hex_string(&concurrency.replica_actor),
        "steps": concurrency.steps.iter().map(|step| match step {
            ConcurrentStep::Host(step) => serde_json::json!({
                "id": step.id,
                "host_command_cbor_hex": hex_string(&step.host_command),
                "created_identities_cbor_hex": hex_string(&step.created),
                "outbound_change_cbor_hex": hex_string(&step.outbound_change),
                "kernel_state_hash": step.state_hash_hex,
            }),
            ConcurrentStep::Remote { id, change, state_hash_hex } => serde_json::json!({
                "id": id,
                "remote_change_cbor_hex": hex_string(change),
                "kernel_state_hash": state_hash_hex,
            }),
        }).collect::<Vec<_>>(),
        "reads": concurrency.reads.iter().map(|(id, query, view)| serde_json::json!({
            "id": id,
            "query_cbor_hex": hex_string(query),
            "view_cbor_hex": hex_string(view),
        })).collect::<Vec<_>>(),
        "snapshot_blob_hex": hex_string(&concurrency.snapshot_blob),
        "kernel_state_hash": concurrency.state_hash_hex,
    }));
    pretty(&serde_json::json!({
        "format_version": 1,
        "description": "Host commands of the native C ABI and the WASM binding (native-abi 1.2, ADR-0022 decision 5, ADR-0027): the eighteen step commands (tags 1 to 13 and 15 to 19), atomic transactions, the created-identities lists of real commits, the registry-keys list of the official registry, rejections, one scenario of a host-defined block that every surface replays from its bytes, the reads of its final state, and the read scenarios. Produced only by the regeneration command from the reference encoders and the reference runtime; verified by tools/oracle with its own grammar.",
        "grammar": "schemas/wire-protocol.cddl#host-command",
        "commands": commands,
        "transactions": transactions,
        "conditional_transactions": conditional_transactions,
        "created_identities": created,
        "registry_keys": registry_keys,
        "scenarios": scenarios,
        "read_scenarios": read_scenarios,
        "rejections": rejections,
    }))
}

// ---------------------------------------------------------------------------------------------
// Snapshot rejections (RM4.5 R3)

/// The candidates of the first cell register of the first dataset of a canonical state.
fn first_cell_candidates(state: &mut CborValue) -> Result<&mut Vec<CborValue>, String> {
    let CborValue::Map(entries) = state else {
        return Err("the canonical state is a map".into());
    };
    let CborValue::Array(components) = map_entry_mut(entries, "components").ok_or("components")?
    else {
        return Err("components must be an array".into());
    };
    let envelope = components
        .iter_mut()
        .find_map(|component| match component {
            CborValue::Array(envelope) if envelope[2] == CborValue::Text("core.dataset".into()) => {
                Some(envelope)
            }
            _ => None,
        })
        .ok_or("no dataset envelope")?;
    let CborValue::Map(durable) = &mut envelope[7] else {
        return Err("durable state must be a map".into());
    };
    let CborValue::Map(cells) = map_entry_mut(durable, "cells").ok_or("dataset cells")? else {
        return Err("cells must be a map".into());
    };
    let (_, CborValue::Array(candidates)) = cells.first_mut().ok_or("the dataset holds no cell")?
    else {
        return Err("a register is an array of candidates".into());
    };
    Ok(candidates)
}

/// The bytes of a snapshot-rejection case: `mutation` applied to the blob `base`. The mutations
/// are the ones that snapshot-rejections.json names. Shared by the regeneration command and by the
/// test that reads the file, so the file and its test cannot disagree on what a mutation does.
pub fn snapshot_rejection_bytes(base: &[u8], mutation: &str) -> Result<Vec<u8>, String> {
    if mutation == "remove-last-byte" {
        return Ok(base[..base.len() - 1].to_vec());
    }
    let CborValue::Map(mut fields) = decode_canonical(base).map_err(|e| format!("{e:?}"))? else {
        return Err("a snapshot blob is a map".into());
    };
    match mutation {
        "snapshot_format_version=3" => {
            *map_entry_mut(&mut fields, "snapshot_format_version").ok_or("version")? =
                CborValue::Int(3);
        }
        "canonical_state_epoch=1" => {
            *map_entry_mut(&mut fields, "canonical_state_epoch").ok_or("epoch")? =
                CborValue::Int(1);
        }
        "reverse-actor-clock" => {
            let CborValue::Array(entries) =
                map_entry_mut(&mut fields, "actor_clock").ok_or("actor_clock")?
            else {
                return Err("the actor clock is an array".into());
            };
            entries.reverse();
        }
        "duplicate-last-dependency" | "replace-last-dependency-with-uncovered-id" => {
            let clock_slot = map_entry_mut(&mut fields, "actor_clock").ok_or("actor_clock")?;
            let mut flat = unpack_actor_clock(clock_slot)?;
            let last = flat.last_mut().ok_or("the actor clock holds an entry")?;
            if last.3.is_empty() {
                return Err("the last actor-clock entry has no dependency".into());
            }
            if mutation.starts_with("duplicate") {
                let first = last.3[0].clone();
                last.3.push(first);
            } else {
                last.3[0] = vec![0x99; 32];
            }
            *clock_slot = pack_actor_clock(&flat);
        }
        "clear-last-dependencies" => {
            // Rule O1 at admission (ADR-0022 decision 1): the last actor-clock entry loses every
            // direct dependency, so its change no longer observes the changes that created the
            // components that it writes or places. The snapshot stays well formed (the heads and
            // the frontier are unchanged), and the writer is concurrent with the creation.
            let clock_slot = map_entry_mut(&mut fields, "actor_clock").ok_or("actor_clock")?;
            let mut flat = unpack_actor_clock(clock_slot)?;
            let last = flat.last_mut().ok_or("the actor clock holds an entry")?;
            if last.3.is_empty() {
                return Err("the last actor-clock entry has no dependency to clear".into());
            }
            last.3.clear();
            *clock_slot = pack_actor_clock(&flat);
        }
        "second-candidate-same-actor-as-first" => {
            // Rule R1: the second candidate of the first cell register is renamed to the next
            // operation of the first candidate's change, so the register holds two candidates of
            // one actor, which are comparable. The clock still covers them, and they stay sorted.
            let CborValue::Bytes(state_bytes) =
                map_entry_mut(&mut fields, "canonical_state").ok_or("canonical_state")?
            else {
                return Err("canonical_state is a byte string".into());
            };
            let mut state = decode_canonical(state_bytes).map_err(|e| format!("{e:?}"))?;
            let candidates = first_cell_candidates(&mut state)?;
            let CborValue::Array(first) = &candidates[0] else {
                return Err("a candidate is an array".into());
            };
            let CborValue::Array(first_operation) = &first[0] else {
                return Err("an operation identity is an array".into());
            };
            let [actor, sequence, CborValue::Int(index)] = first_operation.as_slice() else {
                return Err("an operation identity has three elements".into());
            };
            let renamed = CborValue::Array(vec![
                actor.clone(),
                sequence.clone(),
                CborValue::Int(index + 1),
            ]);
            let CborValue::Array(second) = &mut candidates[1] else {
                return Err("a candidate is an array".into());
            };
            second[0] = renamed;
            *state_bytes = encode(&state).map_err(|e| format!("{e:?}"))?;
        }
        "first-candidate-int-to-text"
        | "first-candidate-sequence-uncovered"
        | "first-candidate-sequence-uncovered-and-last-dependency-uncovered" => {
            if mutation.ends_with("and-last-dependency-uncovered") {
                let clock_slot = map_entry_mut(&mut fields, "actor_clock").ok_or("actor_clock")?;
                let mut flat = unpack_actor_clock(clock_slot)?;
                let last = flat.last_mut().ok_or("the actor clock holds an entry")?;
                if last.3.is_empty() {
                    return Err("the last actor-clock entry has no dependency".into());
                }
                last.3[0] = vec![0x99; 32];
                *clock_slot = pack_actor_clock(&flat);
            }
            let CborValue::Bytes(state_bytes) =
                map_entry_mut(&mut fields, "canonical_state").ok_or("canonical_state")?
            else {
                return Err("canonical_state is a byte string".into());
            };
            let mut state = decode_canonical(state_bytes).map_err(|e| format!("{e:?}"))?;
            let candidates = first_cell_candidates(&mut state)?;
            let CborValue::Array(candidate) = &mut candidates[0] else {
                return Err("a candidate is an array".into());
            };
            if mutation == "first-candidate-int-to-text" {
                // A Set of text in an int column (mark-value `[1, value]`).
                candidate[1] = CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Text("wrong-type".into()),
                ]);
            } else {
                let CborValue::Array(operation_id) = &mut candidate[0] else {
                    return Err("an operation identity is an array".into());
                };
                operation_id[1] = CborValue::Int(99);
            }
            *state_bytes = encode(&state).map_err(|e| format!("{e:?}"))?;
        }
        other => return Err(format!("unknown snapshot mutation {other}")),
    }
    encode(&CborValue::Map(fields)).map_err(|e| format!("{e:?}"))
}

/// What the reference admission does with a snapshot blob: its error code and, for an
/// `InvalidSnapshot`, its invariant. `None` when the reference admits the blob.
pub fn reference_snapshot_rejection(bytes: &[u8]) -> Option<(String, Option<String>)> {
    let error = Snapshot::decode_canonical(bytes).err()?;
    let invariant = match &error {
        collab_types::CollabError::InvalidSnapshot { invariant } => {
            Some(invariant.registry_name().to_string())
        }
        _ => None,
    };
    Some((error.code().to_string(), invariant))
}

/// The snapshot-rejections file (RM4.5 R3). Each case names a base case and a mutation. The
/// expected class and invariant are what the reference admission reports for the mutated bytes:
/// they are produced here from the reference behavior and never edited by hand, and a mutation
/// that the reference admits is an error.
pub fn snapshot_rejections_output(path: &Path, kernel: &KernelBuild) -> Result<String, String> {
    let (raw, mut root) = reads_file(path)?;
    if pretty(&root)? != raw {
        return Err(format!(
            "{}: unmodified render differs from the file",
            path.display()
        ));
    }
    let default_base = text_of(&root["base_case"], "base_case")?;
    // RM4.5 review fix F1: the register checks run after the wrapper validates the actor clock, so
    // the case that pins the order is named for the new precedence (the class is still derived
    // below), and the register that is not an antichain (ADR-0022 decision 12, G3) is a case.
    let cases = root["cases"]
        .as_array_mut()
        .ok_or("cases must be an array")?;
    for case in cases.iter_mut() {
        if case["id"] == "uncovered-candidate-precedes-later-actor-clock-failure" {
            case["id"] = Value::String(
                "actor-clock-failure-precedes-later-register-candidate-failure".into(),
            );
        }
    }
    if !cases
        .iter()
        .any(|case| case["id"] == "register-not-an-antichain")
    {
        cases.push(serde_json::json!({
            "id": "register-not-an-antichain",
            "base_case": "populated-conflict-v4",
            "mutation": "second-candidate-same-actor-as-first",
        }));
    }
    // RM4.5 review fix F2 (rule O1 at snapshot admission): a register candidate and a placement
    // entry that are concurrent with the creation of their component.
    for (id, base_case) in [
        (
            "register-candidate-concurrent-with-component-creation",
            "populated-conflict-v4",
        ),
        (
            "placement-entry-concurrent-with-component-creation",
            "placed-hierarchy-and-lifecycle-v4",
        ),
    ] {
        if !cases.iter().any(|case| case["id"] == id) {
            cases.push(serde_json::json!({
                "id": id,
                "base_case": base_case,
                "mutation": "clear-last-dependencies",
            }));
        }
    }
    for case in root["cases"]
        .as_array_mut()
        .ok_or("cases must be an array")?
        .iter_mut()
    {
        let id = text_of(&case["id"], "case id")?;
        let base_id = match case.get("base_case") {
            Some(base) => text_of(base, "base_case")?,
            None => default_base.clone(),
        };
        let mutation = text_of(&case["mutation"], "mutation")?;
        let bytes = snapshot_rejection_bytes(&kernel.case(&base_id)?.blob, &mutation)
            .map_err(|error| format!("{id}: {error}"))?;
        let (code, invariant) = reference_snapshot_rejection(&bytes)
            .ok_or_else(|| format!("{id}: the reference admits the mutated snapshot"))?;
        let old = case["expected_error"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if old != code {
            println!("snapshot rejection {id}: class {old} -> {code} (from the reference)");
        }
        case["expected_error"] = Value::String(code);
        match invariant {
            Some(invariant) => case["expected_invariant"] = Value::String(invariant),
            None => {
                case.as_object_mut()
                    .ok_or("a case is an object")?
                    .remove("expected_invariant");
            }
        }
    }
    pretty(&root)
}

#[cfg(test)]
fn sha256_of(text: &str) -> String {
    use sha2::{Digest, Sha256};
    hex_string(&Sha256::digest(text.as_bytes()))
}

#[cfg(test)]
fn current_text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The deliberate regeneration command (RM4.4 run 6, rebuilt by ruling K1). Without
/// ARCANINE_REGENERATE_VECTORS=write it prints the old and new SHA-256 of every file it would
/// change and writes nothing. With the flag it writes those files, then runs
/// `python3 tools/oracle/verify.py`. A failing oracle fails this test and is reported; the written
/// files are not rolled back.
#[test]
#[ignore = "deliberate regeneration; run with ARCANINE_REGENERATE_VECTORS=write"]
fn regenerate_vectors_from_reference() {
    let write = std::env::var("ARCANINE_REGENERATE_VECTORS").as_deref() == Ok("write");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let vectors = repo.join("tests/conformance/vectors");
    let kernel = vectors.join("block-kernel-v4-goldens.json");
    let contract = vectors.join("contract-goldens.json");
    let binary = vectors.join("binary-v1-goldens.json");
    let pin = vectors.join("connector-digests-v1.json");
    let rejections = vectors.join("contract-rejections.json");
    let snapshot_rejections = vectors.join("snapshot-rejections.json");
    let host_commands = vectors.join("host-command-goldens.json");
    let digest_states = vectors.join("connector-digest-states-v1.json");
    let differential = vectors.join("rtext-differential-v1.json");
    let catalog_parity = vectors.join("catalog-parity-v1-goldens.json");

    let (kernel_text, rebuilt) = block_kernel_output(&kernel).unwrap();
    let contract_text = contract_goldens_output(&contract).unwrap();
    let (binary_text, replays) = binary_output(&binary).unwrap();
    let abstract_runs = crate::abstract_connector_runs();
    let abstract_digests: Vec<crate::ConnectorVectorDigest> = abstract_runs
        .iter()
        .map(|(digest, _)| digest.clone())
        .collect();
    let pin_text = connector_output(&pin, &abstract_digests, &replays).unwrap();
    let digest_states_text = connector_states_output(&abstract_runs, &replays).unwrap();
    let (differential_text, differential_report) = differential::differential_output().unwrap();
    println!("rtext differential: {differential_report:?}");
    let rejections_text = contract_rejections_output(&rejections, &rebuilt).unwrap();
    let snapshot_rejections_text =
        snapshot_rejections_output(&snapshot_rejections, &rebuilt).unwrap();
    let host_commands_text = host_command_goldens_output().unwrap();
    let catalog_parity_text = catalog_parity::catalog_parity_output().unwrap();

    let outputs = [
        (kernel, kernel_text),
        (contract, contract_text),
        (binary, binary_text),
        (pin, pin_text),
        (rejections, rejections_text),
        (snapshot_rejections, snapshot_rejections_text),
        (host_commands, host_commands_text),
        (digest_states, digest_states_text),
        (differential, differential_text),
        (catalog_parity, catalog_parity_text),
    ];
    let mut changed: Vec<(std::path::PathBuf, String)> = Vec::new();
    for (path, text) in outputs {
        let current = current_text(&path);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if current == text {
            println!("unchanged: {name} sha256 {}", sha256_of(&text));
        } else {
            println!(
                "changed: {name} sha256 {} -> {}",
                sha256_of(&current),
                sha256_of(&text)
            );
            changed.push((path, text));
        }
    }
    if !write {
        println!(
            "dry run: {} file(s) would change; nothing written",
            changed.len()
        );
        return;
    }
    for (path, text) in &changed {
        std::fs::write(path, text).unwrap();
        println!("wrote {}", path.display());
    }
    let status = std::process::Command::new("python3")
        .arg("tools/oracle/verify.py")
        .current_dir(&repo)
        .status()
        .expect("python3 must run the oracle");
    println!("oracle after write: exit {}", status.code().unwrap_or(-1));
    assert!(
        status.success(),
        "the oracle failed after the write; the written files are kept and must be reported"
    );
}

#[cfg(test)]
mod alias_command {
    use super::*;

    #[test]
    #[ignore = "deliberate regeneration; run with ARCANINE_REGENERATE_VECTORS=write"]
    fn alias_state_dry_run() {
        let (state, blob) = build_alias_state().unwrap();
        let snapshot = Snapshot::decode_canonical(&blob).unwrap();
        assert_eq!(snapshot.canonical_state_bytes().unwrap(), state);
        let registry = snapshot.component_kernel().registry();
        println!(
            "alias: state {} bytes, blob {} bytes, entries {}, kernel_state_hash {}, snapshot_blob_hash {}",
            state.len(),
            blob.len(),
            registry.entries().count(),
            snapshot.state_hash().unwrap().to_hex(),
            snapshot.snapshot_blob_hash().unwrap().to_hex(),
        );
    }
}

#[cfg(test)]
mod command {
    use super::*;
    use collab_snapshot::Snapshot;
    use serde_json::Value;

    const KERNEL_V4_PATH: &str = "tests/conformance/vectors/block-kernel-v4-goldens.json";

    fn vectors_path(relative: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join(relative)
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn hex_to_bytes(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    /// A copy of `relative` under the system temporary directory, with `edit` applied to its JSON.
    fn corrupted_copy(
        relative: &str,
        name: &str,
        edit: impl FnOnce(&mut Value),
    ) -> std::path::PathBuf {
        let mut root: Value =
            serde_json::from_str(&std::fs::read_to_string(vectors_path(relative)).unwrap())
                .unwrap();
        edit(&mut root);
        let directory = std::env::temp_dir().join("arcanine-r3-regeneration-tests");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(name);
        // The regenerator reads the file and requires its render to be its own text.
        std::fs::write(&path, super::pretty(&root).unwrap()).unwrap();
        path
    }

    fn case_mut<'a>(root: &'a mut Value, id: &str) -> &'a mut Value {
        root["cases"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|case| case["id"] == id)
            .unwrap_or_else(|| panic!("no case {id}"))
    }

    /// RM4.5 R3 (Q23): the expected class of a contract rejection is produced from the reference
    /// behavior. A copy of the file whose class of `snapshot-oversized-i64` was edited by hand is
    /// regenerated into the text of the real file, which also confirms that the class in the file
    /// is the one the reference gives.
    #[test]
    fn contract_rejection_classes_are_derived_from_the_reference() {
        let real = std::fs::read_to_string(vectors_path(
            "tests/conformance/vectors/contract-rejections.json",
        ))
        .unwrap();
        let kernel = build_kernel().unwrap();
        let copy = corrupted_copy(
            "tests/conformance/vectors/contract-rejections.json",
            "contract-rejections.json",
            |root| {
                let case = case_mut(root, "snapshot-oversized-i64");
                case["expected_error"] = Value::String("Structural".into());
            },
        );
        let regenerated = contract_rejections_output(&copy, &kernel).unwrap();
        let _ = std::fs::remove_file(&copy);
        assert_eq!(
            regenerated, real,
            "the regenerator restores the derived class"
        );
        // The removed tags are rejections too, produced from the reference decoder.
        let root: Value = serde_json::from_str(&regenerated).unwrap();
        for tag in [96, 112, 113, 114, 115] {
            let id = format!("change-removed-operation-tag-{tag}");
            let case = root["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["id"] == id.as_str())
                .unwrap_or_else(|| panic!("no rejection {id}"));
            assert_eq!(case["rule"], "change-body");
            assert_eq!(case["expected_layer"], "schema");
        }
    }

    /// RM4.5 R3 (Q23): the same for the snapshot-rejections file. Every expected class and
    /// invariant that a copy loses or changes by hand is restored from the reference, so the three
    /// dataset classes that R2c edited by hand are confirmed against it.
    #[test]
    fn snapshot_rejection_classes_are_derived_from_the_reference() {
        let real = std::fs::read_to_string(vectors_path(
            "tests/conformance/vectors/snapshot-rejections.json",
        ))
        .unwrap();
        let kernel = build_kernel().unwrap();
        let copy = corrupted_copy(
            "tests/conformance/vectors/snapshot-rejections.json",
            "snapshot-rejections.json",
            |root| {
                for case in root["cases"].as_array_mut().unwrap() {
                    case["expected_error"] = Value::String("InvalidSnapshot".into());
                    case.as_object_mut().unwrap().remove("expected_invariant");
                }
                case_mut(root, "wrapper-epoch-mismatch")["expected_invariant"] =
                    Value::String("actor_clock".into());
            },
        );
        let regenerated = snapshot_rejections_output(&copy, &kernel).unwrap();
        let _ = std::fs::remove_file(&copy);
        assert_eq!(
            regenerated, real,
            "the regenerator restores every derived class"
        );
    }

    /// RM4.7 review fix, X2: the history H1 of the review, built from its description, restored from
    /// its blob, and read from the golden file, reads the text that SPEC-005 gives.
    ///
    /// The text is derived by hand (see `histories::rtext_order_h1`): `Z0YXPQWE`. Z and W are left
    /// children of E, so the text starts Z, W, E; Q, P0, and P are right children of Z with the right
    /// origins W, E, and E, so the later origin E comes first (P0, P by AtomId) and then Q; X and Y
    /// are right children of P0 with the right origins P and Q, so Q is later and Y comes first. An
    /// order that ranked the right origins by AtomId would give `Z0XYPQWE`. The constant is not read
    /// from the code under test.
    const H1_TEXT: &str = "Z0YXPQWE";

    #[test]
    fn rtext_order_h1_reads_the_hand_derived_text_built_restored_and_in_the_file() {
        use collab_runtime::DocumentRuntime;
        use collab_types::ActorId;
        let built = build_rtext_order_h1_case().unwrap();
        let projection = &built.text_projections[0];
        assert_eq!(projection["visible_text"], H1_TEXT, "the built case");
        // A replica restored from the blob reads the same text: the decode that gave `Z0XYPQWE`
        // before the fix.
        let snapshot = Snapshot::decode_canonical(&built.blob).unwrap();
        let restored = DocumentRuntime::from_snapshot(snapshot, ActorId::from_bytes([0x44; 16]))
            .expect("the blob restores");
        let text_id =
            collab_types::TextId::from_hex(projection["text_id"].as_str().unwrap()).unwrap();
        assert_eq!(restored.visible_text(text_id), H1_TEXT, "the restored case");
        // The golden file holds the case with the same text and the same blob.
        let root: Value =
            serde_json::from_str(&std::fs::read_to_string(vectors_path(KERNEL_V4_PATH)).unwrap())
                .unwrap();
        let case = root["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "rtext-order-h1-v4")
            .expect("the block-kernel goldens hold rtext-order-h1-v4");
        assert_eq!(case["text_projections"][0]["visible_text"], H1_TEXT);
        assert_eq!(
            case["snapshot_blob_hex"].as_str().unwrap(),
            hex(&built.blob),
            "the file holds the blob that the history builds"
        );
    }

    /// RM4.7 review fix, X2 (planner addition): the history H0, the smallest honest history that an
    /// AtomId-ranked rebuild orders differently from a live replica, built from its description,
    /// restored from its blob, and read from the golden file, reads the text that SPEC-005 gives.
    ///
    /// The text is derived by hand (see `histories::rtext_order_h0`): `vuyxpqw`. v and w are right
    /// children of START with the right origin END (v before w by AtomId); u, p, and q are right
    /// children of v with the right origins END, END, and w, so the later origin END comes first (u, p
    /// by AtomId) and then q; x and y are right children of u with the right origins p and q, so q is
    /// later and y comes first. An order that ranked the right origins by AtomId would give
    /// `vuxypqw`. The constant is not read from the code under test.
    const H0_TEXT: &str = "vuyxpqw";

    #[test]
    fn rtext_order_h0_reads_the_hand_derived_text_built_restored_and_in_the_file() {
        use collab_runtime::DocumentRuntime;
        use collab_types::ActorId;
        let built = build_rtext_order_h0_case().unwrap();
        let projection = &built.text_projections[0];
        assert_eq!(projection["visible_text"], H0_TEXT, "the built case");
        let snapshot = Snapshot::decode_canonical(&built.blob).unwrap();
        let restored = DocumentRuntime::from_snapshot(snapshot, ActorId::from_bytes([0x44; 16]))
            .expect("the blob restores");
        let text_id =
            collab_types::TextId::from_hex(projection["text_id"].as_str().unwrap()).unwrap();
        assert_eq!(restored.visible_text(text_id), H0_TEXT, "the restored case");
        let root: Value =
            serde_json::from_str(&std::fs::read_to_string(vectors_path(KERNEL_V4_PATH)).unwrap())
                .unwrap();
        let case = root["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "rtext-order-h0-v4")
            .expect("the block-kernel goldens hold rtext-order-h0-v4");
        assert_eq!(case["text_projections"][0]["visible_text"], H0_TEXT);
        assert_eq!(
            case["snapshot_blob_hex"].as_str().unwrap(),
            hex(&built.blob),
            "the file holds the blob that the history builds"
        );
    }

    /// RM4.7 review fix, X3 (SPEC-005 section 5.1): the block-kernel goldens hold a snapshot whose text
    /// has a run with its origins swapped (the left origin follows the right origin), and the
    /// snapshot decoder refuses it with the class that the file records.
    #[test]
    fn a_text_run_with_swapped_origins_is_a_recorded_refusal() {
        let root: Value =
            serde_json::from_str(&std::fs::read_to_string(vectors_path(KERNEL_V4_PATH)).unwrap())
                .unwrap();
        let entry = root["rejections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == "text-run-origins-swapped-v4")
            .expect("the block-kernel goldens hold text-run-origins-swapped-v4");
        assert_eq!(entry["error"], "Structural");
        let blob = hex_to_bytes(entry["snapshot_blob_hex"].as_str().unwrap());
        let Err(refusal) = Snapshot::decode_canonical(&blob) else {
            panic!("the decoder refuses a run whose left origin follows its right origin");
        };
        assert_eq!(refusal.code(), "Structural", "{refusal:?}");
    }

    /// RM4.4 run 8 (R8c): the migration is idempotent. A state already in the RM4.4 shape, which
    /// holds the appended definitions of the alias golden, is returned unchanged, so a second
    /// migration changes nothing.
    #[test]
    fn migrate_canonical_state_is_idempotent_and_keeps_appended_definitions() {
        let root: Value =
            serde_json::from_str(&std::fs::read_to_string(vectors_path(KERNEL_V4_PATH)).unwrap())
                .unwrap();
        let case = root["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "supported-profile-aliases-v4")
            .unwrap();
        let state = hex_to_bytes(case["canonical_state_hex"].as_str().unwrap());
        let once = migrate_canonical_state(&state).unwrap();
        let twice = migrate_canonical_state(&once).unwrap();
        assert_eq!(
            once, state,
            "a state already in the RM4.4 shape is unchanged"
        );
        assert_eq!(twice, once, "a second migration changes nothing");
    }

    /// Dry-run report of the block-kernel migration (no file is written in this step).
    #[test]
    #[ignore = "deliberate regeneration; run with ARCANINE_REGENERATE_VECTORS=write"]
    fn migrate_block_kernel_cases_dry_run() {
        let path = vectors_path(KERNEL_V4_PATH);
        let raw = std::fs::read_to_string(&path).unwrap();
        let root: Value = serde_json::from_str(&raw).unwrap();
        for case in root["cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let old_state = hex_to_bytes(case["canonical_state_hex"].as_str().unwrap());
            let new_state = match migrate_canonical_state(&old_state) {
                Ok(state) => state,
                Err(error) => {
                    println!("{id}: NOT MIGRATABLE: {error}");
                    continue;
                }
            };
            let old_blob = hex_to_bytes(case["snapshot_blob_hex"].as_str().unwrap());
            let new_blob = replace_snapshot_state(&old_blob, &new_state).unwrap();
            let snapshot = Snapshot::decode_canonical(&new_blob)
                .unwrap_or_else(|error| panic!("{id}: migrated blob refused: {error:?}"));
            assert_eq!(snapshot.canonical_state_bytes().unwrap(), new_state, "{id}");
            println!(
                "{id}: state {} -> {} bytes, kernel_state_hash {} -> {}, snapshot_blob_hash {} -> {}",
                old_state.len(),
                new_state.len(),
                case["kernel_state_hash"].as_str().unwrap(),
                snapshot.state_hash().unwrap().to_hex(),
                case["snapshot_blob_hash"].as_str().unwrap(),
                snapshot.snapshot_blob_hash().unwrap().to_hex(),
            );
            println!(
                "{id}: registry_hex {} bytes, official sha256 {}",
                snapshot
                    .component_kernel()
                    .registry()
                    .canonical_bytes()
                    .unwrap()
                    .len(),
                hex(&collab_snapshot::kernel::official_registry_sha256()),
            );
        }
    }
}
