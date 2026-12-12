pub mod host_surface;
pub mod regenerate;
pub mod vector_command;

pub use vector_command::{
    block_create_command, execute_vector, single_step_command, transact_vectors, VectorCommand,
};

use collab_runtime::sugar::TextBlockKind;
use collab_runtime::DocumentRuntime;
use collab_types::{
    ActorId, CanonicalValue, ComponentId, DocumentId, MarkBoundaryMode, ScopeId, TextId,
    TransactionMetadata,
};
use collab_types::{Command, DatasetCellValue, DatasetField, DatasetFieldType, MetadataValue};

const BINARY_GOLDENS: &str =
    include_str!("../../../../tests/conformance/vectors/binary-v1-goldens.json");

pub fn actor(hex: &str) -> ActorId {
    ActorId::from_hex(hex).expect("vector actor ids must be valid fixed-width hex")
}

/// Creates one root text through `runtime` and fills it with `initial` (nothing when `initial` is
/// empty), in ONE change, stepping the transaction the way every binding does: the operation 36 is
/// stepped first, its derived identity is read from the step result, and the insert names it
/// (ADR-0022 decision 2.3 and rule I4). Returns the identity and the commit. The metadata is the
/// default of every surface, so the change bytes are the same on every surface.
pub fn create_text_with(
    runtime: &mut DocumentRuntime,
    initial: &str,
) -> (TextId, collab_runtime::CommitResult) {
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .expect("the root text transaction opens");
    let created = runtime
        .execute(handle, Command::CreateRootText)
        .expect("the root text creation steps");
    let text_id = match created.created.as_slice() {
        [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text creation reports one root text, got {other:?}"),
    };
    if !initial.is_empty() {
        runtime
            .execute(
                handle,
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: initial.to_string(),
                },
            )
            .expect("the first text steps");
    }
    let commit = runtime
        .commit(handle)
        .expect("the root text transaction commits");
    (text_id, commit)
}

/// The only root text of the populated base document: the free text of the command vectors. Its
/// identity is derived from the creating operation 36 (ADR-0022 decision 2.3) and read from the
/// document, never chosen.
pub fn populated_text_id(base: &DocumentRuntime) -> TextId {
    let state = base
        .component_state()
        .expect("the populated base has a component state");
    let mut roots = state.root_owned_resources().iter();
    let collab_snapshot::kernel::ResourceIdentity::Text(text_id) = *roots
        .next()
        .expect("the populated base holds one root text");
    assert!(
        roots.next().is_none(),
        "the populated base holds exactly one root text"
    );
    text_id
}

pub fn runtime_for_actor(actor_id: ActorId) -> DocumentRuntime {
    DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id)
}

pub fn scalar_boundaries(text: &str) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut utf16 = 0usize;
    for (scalar_index, (utf8, scalar)) in text.char_indices().enumerate() {
        out.push((scalar_index, utf8, utf16));
        utf16 += scalar.len_utf16();
    }
    out.push((text.chars().count(), text.len(), utf16));
    out
}

pub fn hex_to_bytes(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0);
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

/// Computes the domain-separated SHA-256 `change_id` hex string (`collab-runtime/change/v2\0` +
/// canonical `ChangeBody` CBOR bytes) for cross-surface golden verification.
pub fn compute_change_id_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"collab-runtime/change/v2\0");
    hasher.update(bytes);
    collab_types::encode_hex(&hasher.finalize())
}

/// Decodes a canonical `WireFrame` v4 envelope + payload (`tags 1..=44`), re-encodes it
/// canonically, verifies exact byte-for-byte equality with `bytes`, and returns the frame tag.
pub fn verify_wire_frame_round_trip(bytes: &[u8]) -> std::result::Result<u64, String> {
    use collab_codec::{
        canonical_map, decode_canonical_with_limits, encode, expect_array, expect_bytes,
        expect_text, expect_u64, CborValue, DecodeLimits,
    };
    use collab_types::identifier_cbor::CborId;
    use collab_types::{
        ChangeId, ComponentRegistryHash, KernelStateHash, SnapshotBlobHash, TransactionId,
        SYNC_PROTOCOL_FRAME_VERSION,
    };
    use std::collections::BTreeMap;

    const MAX_FRAME_BYTES: usize = 1024 * 1024;
    const MAX_SNAPSHOT_CHUNK_DATA_BYTES: usize = 16 * 1024 * 1024;

    let expect_arr_any =
        |v: CborValue, shape: &'static str| -> std::result::Result<Vec<CborValue>, String> {
            match v {
                CborValue::Array(items) => Ok(items),
                _ => Err(format!("expected CBOR array for {shape}")),
            }
        };
    let expect_bool_val =
        |v: CborValue, shape: &'static str| -> std::result::Result<bool, String> {
            match v {
                CborValue::Bool(b) => Ok(b),
                _ => Err(format!("expected CBOR bool for {shape}")),
            }
        };
    let check_versions = |v: CborValue,
                          allow_empty: bool,
                          shape: &'static str|
     -> std::result::Result<CborValue, String> {
        let items = expect_arr_any(v, shape)?;
        let mut parsed = Vec::with_capacity(items.len());
        for item in items {
            let raw = expect_u64(item, shape).map_err(|e| e.to_string())?;
            let ver =
                u16::try_from(raw).map_err(|_| format!("{shape} version {raw} exceeds uint16"))?;
            parsed.push(ver);
        }
        if (!allow_empty && parsed.is_empty()) || parsed.windows(2).any(|w| w[0] >= w[1]) {
            return Err(format!("{shape} must be a canonical sorted set"));
        }
        Ok(CborValue::Array(
            parsed
                .into_iter()
                .map(|ver| CborValue::Int(i128::from(ver)))
                .collect(),
        ))
    };
    let check_profiles = |v: CborValue,
                          allow_empty: bool,
                          shape: &'static str|
     -> std::result::Result<(Vec<String>, CborValue), String> {
        let items = expect_arr_any(v, shape)?;
        let mut parsed = Vec::with_capacity(items.len());
        for item in items {
            let s = expect_text(item, shape).map_err(|e| e.to_string())?;
            if !collab_snapshot::kernel::is_state_profile_identifier(&s) {
                return Err(format!("{shape} invalid state-profile identifier {s}"));
            }
            parsed.push(s);
        }
        if (!allow_empty && parsed.is_empty()) || parsed.windows(2).any(|w| w[0] >= w[1]) {
            return Err(format!("{shape} must be a canonical sorted set"));
        }
        let encoded = CborValue::Array(parsed.iter().cloned().map(CborValue::Text).collect());
        Ok((parsed, encoded))
    };
    let check_change_ids = |v: CborValue,
                            shape: &'static str,
                            require_sorted: bool|
     -> std::result::Result<(Vec<ChangeId>, CborValue), String> {
        let items = expect_arr_any(v, shape)?;
        let mut ids = Vec::with_capacity(items.len());
        for item in items {
            ids.push(ChangeId::from_cbor_as(item, "change-id").map_err(|e| e.to_string())?);
        }
        if require_sorted && ids.windows(2).any(|w| w[0].as_bytes() >= w[1].as_bytes()) {
            return Err(format!("{shape} must be strictly ascending and unique"));
        }
        let encoded = CborValue::Array(ids.iter().map(ChangeId::to_cbor).collect());
        Ok((ids, encoded))
    };

    let root = decode_canonical_with_limits(bytes, DecodeLimits::frame(MAX_FRAME_BYTES))
        .map_err(|e| e.to_string())?;
    let CborValue::Map(entries) = root else {
        return Err("wire frame must be a CBOR map".into());
    };
    let mut fields = BTreeMap::new();
    for (k, v) in entries {
        let key = expect_text(k, "wire-field").map_err(|e| e.to_string())?;
        if fields.insert(key, v).is_some() {
            return Err("duplicate wire frame field".into());
        }
    }
    let take_field = |fields: &mut BTreeMap<String, CborValue>,
                      key: &str|
     -> std::result::Result<CborValue, String> {
        fields
            .remove(key)
            .ok_or_else(|| format!("missing wire frame field {key}"))
    };

    let protocol_version = expect_u64(take_field(&mut fields, "protocol_version")?, "version")
        .map_err(|e| e.to_string())?;
    if protocol_version != u64::from(SYNC_PROTOCOL_FRAME_VERSION) {
        return Err(format!(
            "unsupported wire protocol version {protocol_version}"
        ));
    }
    let frame_type = expect_u64(take_field(&mut fields, "frame_type")?, "frame-type")
        .map_err(|e| e.to_string())?;
    let session_id = ActorId::from_cbor_as(take_field(&mut fields, "session_id")?, "session-id")
        .map_err(|e| e.to_string())?;
    let document_id =
        DocumentId::from_cbor_as(take_field(&mut fields, "document_id")?, "document-id")
            .map_err(|e| e.to_string())?;
    let scope_id = match take_field(&mut fields, "scope_id")? {
        CborValue::Null => None,
        other => Some(ScopeId::from_cbor_as(other, "scope-id").map_err(|e| e.to_string())?),
    };
    let request_id = match take_field(&mut fields, "request_id")? {
        CborValue::Null => None,
        other => Some(expect_u64(other, "request-id").map_err(|e| e.to_string())?),
    };
    let raw_payload = take_field(&mut fields, "payload")?;
    let checksum = match take_field(&mut fields, "checksum")? {
        CborValue::Null => None,
        other => Some(expect_bytes(other, "checksum").map_err(|e| e.to_string())?),
    };
    if !fields.is_empty() {
        return Err("wire frame contains unknown fields".into());
    }

    let payload_cbor = match frame_type {
        1 => {
            let mut it = expect_array(raw_payload, 7, "client-hello")
                .map_err(|e| e.to_string())?
                .into_iter();
            let max_frame =
                expect_u64(it.next().unwrap(), "max-frame-bytes").map_err(|e| e.to_string())?;
            let presence = expect_bool_val(it.next().unwrap(), "presence")?;
            let cb_vers = check_versions(it.next().unwrap(), false, "change-body-versions")?;
            let cs_epochs = check_versions(it.next().unwrap(), false, "canonical-state-epochs")?;
            let sb_vers = check_versions(it.next().unwrap(), false, "snapshot-blob-versions")?;
            let reg = ComponentRegistryHash::from_cbor_as(it.next().unwrap(), "registry-hash")
                .map_err(|e| e.to_string())?;
            let (_, profiles) = check_profiles(it.next().unwrap(), false, "state-profiles")?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(max_frame)),
                CborValue::Bool(presence),
                cb_vers,
                cs_epochs,
                sb_vers,
                reg.to_cbor(),
                profiles,
            ])
        }
        2 => {
            let mut it = expect_array(raw_payload, 8, "server-hello")
                .map_err(|e| e.to_string())?
                .into_iter();
            let max_frame =
                expect_u64(it.next().unwrap(), "max-frame-bytes").map_err(|e| e.to_string())?;
            let presence = expect_bool_val(it.next().unwrap(), "presence")?;
            let cb_ver = u16::try_from(
                expect_u64(it.next().unwrap(), "change-body-version").map_err(|e| e.to_string())?,
            )
            .map_err(|_| "change-body-version exceeds uint16".to_string())?;
            let cs_epoch = u16::try_from(
                expect_u64(it.next().unwrap(), "canonical-state-epoch")
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|_| "canonical-state-epoch exceeds uint16".to_string())?;
            let sb_ver = u16::try_from(
                expect_u64(it.next().unwrap(), "snapshot-blob-version")
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|_| "snapshot-blob-version exceeds uint16".to_string())?;
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            let reg = ComponentRegistryHash::from_cbor_as(it.next().unwrap(), "registry-hash")
                .map_err(|e| e.to_string())?;
            let (_, profiles) = check_profiles(it.next().unwrap(), false, "state-profiles")?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(max_frame)),
                CborValue::Bool(presence),
                CborValue::Int(i128::from(cb_ver)),
                CborValue::Int(i128::from(cs_epoch)),
                CborValue::Int(i128::from(sb_ver)),
                state_hash.to_cbor(),
                reg.to_cbor(),
                profiles,
            ])
        }
        3 => {
            let mut it = expect_array(raw_payload, 3, "version-summary")
                .map_err(|e| e.to_string())?
                .into_iter();
            let mode =
                expect_u64(it.next().unwrap(), "catch-up-mode").map_err(|e| e.to_string())?;
            if mode > 1 {
                return Err(format!("invalid catch-up-mode {mode}"));
            }
            let raw_actor_max = expect_arr_any(it.next().unwrap(), "actor-max")?;
            let mut actor_max = Vec::with_capacity(raw_actor_max.len());
            for entry in raw_actor_max {
                let mut pair = expect_array(entry, 2, "actor-maximum")
                    .map_err(|e| e.to_string())?
                    .into_iter();
                let aid = ActorId::from_cbor_as(pair.next().unwrap(), "actor-id")
                    .map_err(|e| e.to_string())?;
                let seq = expect_u64(pair.next().unwrap(), "actor-sequence")
                    .map_err(|e| e.to_string())?;
                if seq == 0 {
                    return Err("version-summary actor_sequence must be at least 1".into());
                }
                actor_max.push((aid, seq));
            }
            if actor_max
                .windows(2)
                .any(|w| w[0].0.as_bytes() >= w[1].0.as_bytes())
            {
                return Err(
                    "version-summary actor_max must be strictly ascending and unique".into(),
                );
            }
            let (_, heads_cbor) = check_change_ids(it.next().unwrap(), "heads", true)?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(mode)),
                CborValue::Array(
                    actor_max
                        .into_iter()
                        .map(|(aid, seq)| {
                            CborValue::Array(vec![aid.to_cbor(), CborValue::Int(i128::from(seq))])
                        })
                        .collect(),
                ),
                heads_cbor,
            ])
        }
        4 => {
            let mut it = expect_array(raw_payload, 3, "catch-up-batch")
                .map_err(|e| e.to_string())?
                .into_iter();
            let changes = expect_arr_any(it.next().unwrap(), "catch-up-changes")?
                .into_iter()
                .map(|c| {
                    expect_bytes(c, "change-bytes")
                        .map(CborValue::Bytes)
                        .map_err(|e| e.to_string())
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let done = expect_bool_val(it.next().unwrap(), "catch-up-done")?;
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                CborValue::Array(changes),
                CborValue::Bool(done),
                state_hash.to_cbor(),
            ])
        }
        5 => CborValue::Array(
            expect_arr_any(raw_payload, "change-batch")?
                .into_iter()
                .map(|c| {
                    expect_bytes(c, "change-bytes")
                        .map(CborValue::Bytes)
                        .map_err(|e| e.to_string())
                })
                .collect::<std::result::Result<Vec<_>, _>>()?,
        ),
        6 => {
            let mut it = expect_array(raw_payload, 4, "snapshot-start")
                .map_err(|e| e.to_string())?
                .into_iter();
            let gen =
                expect_u64(it.next().unwrap(), "snapshot-generation").map_err(|e| e.to_string())?;
            let blob_hash =
                SnapshotBlobHash::from_cbor_as(it.next().unwrap(), "snapshot-blob-hash")
                    .map_err(|e| e.to_string())?;
            let total_bytes = expect_u64(it.next().unwrap(), "snapshot-total-bytes")
                .map_err(|e| e.to_string())?;
            if total_bytes == 0 {
                return Err("snapshot-start total_bytes must be at least 1".into());
            }
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(gen)),
                blob_hash.to_cbor(),
                CborValue::Int(i128::from(total_bytes)),
                state_hash.to_cbor(),
            ])
        }
        7 => {
            let mut it = expect_array(raw_payload, 3, "snapshot-chunk")
                .map_err(|e| e.to_string())?
                .into_iter();
            let offset = expect_u64(it.next().unwrap(), "snapshot-chunk-offset")
                .map_err(|e| e.to_string())?;
            let data = expect_bytes(it.next().unwrap(), "snapshot-chunk-data")
                .map_err(|e| e.to_string())?;
            if data.is_empty() || data.len() > MAX_SNAPSHOT_CHUNK_DATA_BYTES {
                return Err("snapshot-chunk data length out of bounds".into());
            }
            let done = expect_bool_val(it.next().unwrap(), "snapshot-chunk-done")?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(offset)),
                CborValue::Bytes(data),
                CborValue::Bool(done),
            ])
        }
        8 => {
            let mut it = expect_array(raw_payload, 2, "ack")
                .map_err(|e| e.to_string())?
                .into_iter();
            let (_, durable) = check_change_ids(it.next().unwrap(), "durable-ids", false)?;
            let (_, existing) = check_change_ids(it.next().unwrap(), "existing-ids", false)?;
            CborValue::Array(vec![durable, existing])
        }
        9 => {
            let mut it = expect_array(raw_payload, 7, "nack")
                .map_err(|e| e.to_string())?
                .into_iter();
            let code = expect_text(it.next().unwrap(), "nack-code").map_err(|e| e.to_string())?;
            let diagnostic =
                expect_text(it.next().unwrap(), "nack-diagnostic").map_err(|e| e.to_string())?;
            let artifact_cbor = match it.next().unwrap() {
                CborValue::Null => None,
                other => {
                    let kind = expect_u64(other, "artifact-kind").map_err(|e| e.to_string())?;
                    if !(1..=4).contains(&kind) {
                        return Err(format!("unknown negotiable artifact kind {kind}"));
                    }
                    Some(kind)
                }
            };
            let offered_raw = it.next().unwrap();
            let supported_raw = it.next().unwrap();
            let unsupported = code == "UnsupportedArtifactVersion";
            let offered_cbor = check_versions(offered_raw, !unsupported, "offered-versions")?;
            let supported_cbor = check_versions(supported_raw, !unsupported, "supported-versions")?;
            let CborValue::Array(ref offered_items) = offered_cbor else {
                unreachable!()
            };
            let CborValue::Array(ref supported_items) = supported_cbor else {
                unreachable!()
            };
            if unsupported != artifact_cbor.is_some()
                || unsupported == offered_items.is_empty()
                || unsupported == supported_items.is_empty()
            {
                return Err("Nack artifact fields do not match its code".into());
            }
            let (req_profiles, req_profiles_cbor) =
                check_profiles(it.next().unwrap(), true, "required-state-profiles")?;
            let req_reg = match it.next().unwrap() {
                CborValue::Null => None,
                other => Some(
                    ComponentRegistryHash::from_cbor_as(other, "registry-hash")
                        .map_err(|e| e.to_string())?,
                ),
            };
            let pairing_valid = match code.as_str() {
                "ComponentRegistryMismatch" => req_reg.is_some() && req_profiles.is_empty(),
                "UnsupportedStateProfile" => req_reg.is_none() && !req_profiles.is_empty(),
                _ => req_reg.is_none() && req_profiles.is_empty(),
            };
            if !pairing_valid {
                return Err("Nack registry and profile fields do not match its code".into());
            }
            CborValue::Array(vec![
                CborValue::Text(code),
                CborValue::Text(diagnostic),
                artifact_cbor
                    .map(|k| CborValue::Int(i128::from(k)))
                    .unwrap_or(CborValue::Null),
                offered_cbor,
                supported_cbor,
                req_profiles_cbor,
                req_reg.map(|r| r.to_cbor()).unwrap_or(CborValue::Null),
            ])
        }
        10 => {
            let mut it = expect_array(raw_payload, 2, "presence")
                .map_err(|e| e.to_string())?
                .into_iter();
            let seq =
                expect_u64(it.next().unwrap(), "presence-sequence").map_err(|e| e.to_string())?;
            let body =
                expect_bytes(it.next().unwrap(), "presence-body").map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(seq)),
                CborValue::Bytes(body),
            ])
        }
        11 | 12 | 13 | 22 | 30 | 43 => {
            if raw_payload != CborValue::Null {
                return Err(format!("frame tag {frame_type} payload must be null"));
            }
            CborValue::Null
        }
        14 => {
            let items = expect_arr_any(raw_payload, "client-open")?;
            if items.len() != 2 && items.len() != 3 {
                return Err(format!(
                    "invalid client-open payload length {}",
                    items.len()
                ));
            }
            let mut it = items.into_iter();
            let max_frame =
                expect_u64(it.next().unwrap(), "max-frame-bytes").map_err(|e| e.to_string())?;
            let presence = expect_bool_val(it.next().unwrap(), "presence")?;
            let mut out = vec![
                CborValue::Int(i128::from(max_frame)),
                CborValue::Bool(presence),
            ];
            if let Some(opts) = it.next() {
                let CborValue::Map(entries) = opts else {
                    return Err("client-open options must be a map".into());
                };
                let mut rebuilt = Vec::with_capacity(entries.len());
                let mut seen_device = false;
                let mut seen_mode = false;
                for (k, v) in entries {
                    let key = expect_u64(k, "client-open-option-key").map_err(|e| e.to_string())?;
                    match key {
                        0 => {
                            if seen_device {
                                return Err("duplicate client-open device_id".into());
                            }
                            seen_device = true;
                            let dev = expect_text(v, "client-open-device-id")
                                .map_err(|e| e.to_string())?;
                            if dev.is_empty() || dev.len() > 128 {
                                return Err("client-open device_id must be 1..=128 bytes".into());
                            }
                            rebuilt.push((CborValue::Int(0), CborValue::Text(dev)));
                        }
                        1 => {
                            if seen_mode {
                                return Err("duplicate client-open actor_mode".into());
                            }
                            seen_mode = true;
                            let mode = expect_u64(v, "client-open-actor-mode")
                                .map_err(|e| e.to_string())?;
                            if mode > 1 {
                                return Err("client-open actor_mode must be 0 or 1".into());
                            }
                            rebuilt.push((CborValue::Int(1), CborValue::Int(i128::from(mode))));
                        }
                        other => {
                            return Err(format!("unknown client-open option key {other}"));
                        }
                    }
                }
                out.push(canonical_map(rebuilt).map_err(|e| e.to_string())?);
            }
            CborValue::Array(out)
        }
        15 => {
            let mut it = expect_array(raw_payload, 4, "server-open")
                .map_err(|e| e.to_string())?
                .into_iter();
            let max_frame =
                expect_u64(it.next().unwrap(), "max-frame-bytes").map_err(|e| e.to_string())?;
            let presence = expect_bool_val(it.next().unwrap(), "presence")?;
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            let reg_keys =
                expect_bytes(it.next().unwrap(), "registry-keys").map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(max_frame)),
                CborValue::Bool(presence),
                state_hash.to_cbor(),
                CborValue::Bytes(reg_keys),
            ])
        }
        16 => {
            let items = expect_arr_any(raw_payload, "command-request")?;
            if items.is_empty() {
                return Err("command-request requires a discriminator".into());
            }
            let len = items.len();
            let mut it = items.into_iter();
            let kind = expect_u64(it.next().unwrap(), "command-request-kind")
                .map_err(|e| e.to_string())?;
            match (kind, len) {
                (0, 4) | (4, 4) => {
                    let bytes_val = expect_bytes(it.next().unwrap(), "command-or-plan-bytes")
                        .map_err(|e| e.to_string())?;
                    let undoable = expect_bool_val(it.next().unwrap(), "undoable")?;
                    let group = match it.next().unwrap() {
                        CborValue::Null => CborValue::Null,
                        other => CborValue::Text(
                            expect_text(other, "undo-group").map_err(|e| e.to_string())?,
                        ),
                    };
                    CborValue::Array(vec![
                        CborValue::Int(i128::from(kind)),
                        CborValue::Bytes(bytes_val),
                        CborValue::Bool(undoable),
                        group,
                    ])
                }
                (1, 1) | (2, 1) | (3, 1) | (5, 1) => {
                    CborValue::Array(vec![CborValue::Int(i128::from(kind))])
                }
                (6, 2) => {
                    let mark_id =
                        expect_u64(it.next().unwrap(), "mark-id").map_err(|e| e.to_string())?;
                    CborValue::Array(vec![CborValue::Int(6), CborValue::Int(i128::from(mark_id))])
                }
                _ => return Err(format!("invalid command-request ({kind}, len {len})")),
            }
        }
        17 => {
            let mut it = expect_array(raw_payload, 6, "command-response")
                .map_err(|e| e.to_string())?
                .into_iter();
            let cid = match it.next().unwrap() {
                CborValue::Null => CborValue::Null,
                other => ChangeId::from_cbor_as(other, "change-id")
                    .map_err(|e| e.to_string())?
                    .to_cbor(),
            };
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            let patches = expect_bytes(it.next().unwrap(), "patches").map_err(|e| e.to_string())?;
            let created = expect_bytes(it.next().unwrap(), "created").map_err(|e| e.to_string())?;
            let can_undo = expect_bool_val(it.next().unwrap(), "can-undo")?;
            let can_redo = expect_bool_val(it.next().unwrap(), "can-redo")?;
            CborValue::Array(vec![
                cid,
                state_hash.to_cbor(),
                CborValue::Bytes(patches),
                CborValue::Bytes(created),
                CborValue::Bool(can_undo),
                CborValue::Bool(can_redo),
            ])
        }
        18 => {
            let items = expect_arr_any(raw_payload, "read-request")?;
            if items.is_empty() {
                return Err("read-request requires a discriminator".into());
            }
            let len = items.len();
            let mut it = items.into_iter();
            let kind =
                expect_u64(it.next().unwrap(), "read-request-kind").map_err(|e| e.to_string())?;
            match (kind, len) {
                (0, 2) => {
                    let q = expect_bytes(it.next().unwrap(), "query-bytes")
                        .map_err(|e| e.to_string())?;
                    CborValue::Array(vec![CborValue::Int(0), CborValue::Bytes(q)])
                }
                (1, 1) => CborValue::Array(vec![CborValue::Int(1)]),
                (2, 1) => CborValue::Array(vec![CborValue::Int(2)]),
                (3, 3) => {
                    let ckpt_id = expect_bytes(it.next().unwrap(), "checkpoint-id")
                        .map_err(|e| e.to_string())?;
                    if ckpt_id.len() != 16 {
                        return Err("read-request checkpoint_id must be 16 bytes".into());
                    }
                    let q = expect_bytes(it.next().unwrap(), "query-bytes")
                        .map_err(|e| e.to_string())?;
                    CborValue::Array(vec![
                        CborValue::Int(3),
                        CborValue::Bytes(ckpt_id),
                        CborValue::Bytes(q),
                    ])
                }
                _ => return Err(format!("invalid read-request ({kind}, len {len})")),
            }
        }
        19 => {
            let mut it = expect_array(raw_payload, 2, "read-response")
                .map_err(|e| e.to_string())?
                .into_iter();
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            let view_bytes =
                expect_bytes(it.next().unwrap(), "view-bytes").map_err(|e| e.to_string())?;
            CborValue::Array(vec![state_hash.to_cbor(), CborValue::Bytes(view_bytes)])
        }
        20 => {
            let mut it = expect_array(raw_payload, 3, "patch-push")
                .map_err(|e| e.to_string())?
                .into_iter();
            let (cids, cids_cbor) = check_change_ids(it.next().unwrap(), "change-ids", false)?;
            if cids.is_empty() {
                return Err("patch-push change_ids must not be empty".into());
            }
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            let patches = expect_bytes(it.next().unwrap(), "patches").map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                cids_cbor,
                state_hash.to_cbor(),
                CborValue::Bytes(patches),
            ])
        }
        21 => {
            let mut it = expect_array(raw_payload, 2, "seal-request")
                .map_err(|e| e.to_string())?
                .into_iter();
            let succ_doc = DocumentId::from_cbor_as(it.next().unwrap(), "successor-document-id")
                .map_err(|e| e.to_string())?;
            let succ_scope = ScopeId::from_cbor_as(it.next().unwrap(), "successor-scope-id")
                .map_err(|e| e.to_string())?;
            CborValue::Array(vec![succ_doc.to_cbor(), succ_scope.to_cbor()])
        }
        23 => {
            let items = expect_arr_any(raw_payload, "scope-lineage")?;
            if items.len() != 2 && items.len() != 3 {
                return Err(format!(
                    "invalid scope-lineage payload length {}",
                    items.len()
                ));
            }
            let mut it = items.into_iter();
            let pred_cbor = match it.next().unwrap() {
                CborValue::Null => CborValue::Null,
                other => {
                    let mut fit = expect_array(other, 4, "predecessor-link")
                        .map_err(|e| e.to_string())?
                        .into_iter();
                    let doc =
                        DocumentId::from_cbor_as(fit.next().unwrap(), "predecessor-document-id")
                            .map_err(|e| e.to_string())?;
                    let scope = ScopeId::from_cbor_as(fit.next().unwrap(), "predecessor-scope-id")
                        .map_err(|e| e.to_string())?;
                    let hash = KernelStateHash::from_cbor_as(
                        fit.next().unwrap(),
                        "predecessor-state-hash",
                    )
                    .map_err(|e| e.to_string())?;
                    let (_, heads) =
                        check_change_ids(fit.next().unwrap(), "predecessor-heads", true)?;
                    CborValue::Array(vec![doc.to_cbor(), scope.to_cbor(), hash.to_cbor(), heads])
                }
            };
            let seal_cbor = match it.next().unwrap() {
                CborValue::Null => CborValue::Null,
                other => {
                    let mut fit = expect_array(other, 4, "seal-link")
                        .map_err(|e| e.to_string())?
                        .into_iter();
                    let doc =
                        DocumentId::from_cbor_as(fit.next().unwrap(), "successor-document-id")
                            .map_err(|e| e.to_string())?;
                    let scope = ScopeId::from_cbor_as(fit.next().unwrap(), "successor-scope-id")
                        .map_err(|e| e.to_string())?;
                    let hash =
                        KernelStateHash::from_cbor_as(fit.next().unwrap(), "sealed-state-hash")
                            .map_err(|e| e.to_string())?;
                    let (_, heads) = check_change_ids(fit.next().unwrap(), "sealed-heads", true)?;
                    CborValue::Array(vec![doc.to_cbor(), scope.to_cbor(), hash.to_cbor(), heads])
                }
            };
            let mut out = vec![pred_cbor, seal_cbor];
            if let Some(map_val) = it.next() {
                match map_val {
                    CborValue::Null => out.push(CborValue::Null),
                    other => out.push(CborValue::Bytes(
                        expect_bytes(other, "successor-id-map").map_err(|e| e.to_string())?,
                    )),
                }
            }
            CborValue::Array(out)
        }
        24 => {
            let items = expect_arr_any(raw_payload, "plan-reapply-request")?;
            if items.is_empty() {
                return Err("plan-reapply-request requires a discriminator".into());
            }
            let len = items.len();
            let mut it = items.into_iter();
            let kind = expect_u64(it.next().unwrap(), "plan-reapply-request-kind")
                .map_err(|e| e.to_string())?;
            if !matches!((kind, len), (0, 2) | (1, 2)) {
                return Err(format!("invalid plan-reapply-request ({kind}, len {len})"));
            }
            let list = expect_arr_any(it.next().unwrap(), "plan-reapply-items")?
                .into_iter()
                .map(|b| {
                    expect_bytes(b, "plan-reapply-item")
                        .map(CborValue::Bytes)
                        .map_err(|e| e.to_string())
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(kind)),
                CborValue::Array(list),
            ])
        }
        25 => {
            let mut it = expect_array(raw_payload, 1, "plan-reapply-response")
                .map_err(|e| e.to_string())?
                .into_iter();
            let plan_bytes =
                expect_bytes(it.next().unwrap(), "plan-bytes").map_err(|e| e.to_string())?;
            CborValue::Array(vec![CborValue::Bytes(plan_bytes)])
        }
        26 => {
            let mut it = expect_array(raw_payload, 2, "conditional-change-batch")
                .map_err(|e| e.to_string())?
                .into_iter();
            let raw_changes = expect_arr_any(it.next().unwrap(), "conditional-changes")?;
            if raw_changes.is_empty() {
                return Err("conditional-change-batch changes must not be empty".into());
            }
            let changes = raw_changes
                .into_iter()
                .map(|c| {
                    expect_bytes(c, "change-bytes")
                        .map(CborValue::Bytes)
                        .map_err(|e| e.to_string())
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let raw_preconditions =
                expect_arr_any(it.next().unwrap(), "conditional-preconditions")?;
            if raw_preconditions.is_empty()
                || raw_preconditions.len() > collab_history::MAX_HOST_PRECONDITIONS
            {
                return Err("conditional-change-batch precondition count out of bounds".into());
            }
            let mut preconditions = Vec::with_capacity(raw_preconditions.len());
            for raw_p in raw_preconditions {
                let p = collab_history::host_precondition_from_cbor(raw_p)
                    .map_err(|e| e.to_string())?;
                preconditions.push(
                    collab_history::host_precondition_to_cbor(&p).map_err(|e| e.to_string())?,
                );
            }
            CborValue::Array(vec![
                CborValue::Array(changes),
                CborValue::Array(preconditions),
            ])
        }
        27 => {
            let mut it = expect_array(raw_payload, 3, "feed-subscribe")
                .map_err(|e| e.to_string())?
                .into_iter();
            let after_cursor = match it.next().unwrap() {
                CborValue::Null => CborValue::Null,
                other => CborValue::Int(i128::from(
                    expect_u64(other, "after-cursor").map_err(|e| e.to_string())?,
                )),
            };
            let mode = expect_u64(it.next().unwrap(), "feed-mode").map_err(|e| e.to_string())?;
            if mode > 1 {
                return Err(format!("invalid feed-mode {mode}"));
            }
            let max_batch =
                expect_u64(it.next().unwrap(), "max-batch-changes").map_err(|e| e.to_string())?;
            if max_batch == 0 || max_batch > 1024 {
                return Err(format!(
                    "feed-subscribe max_batch_changes out of bounds: {max_batch}"
                ));
            }
            CborValue::Array(vec![
                after_cursor,
                CborValue::Int(i128::from(mode)),
                CborValue::Int(i128::from(max_batch)),
            ])
        }
        28 => {
            let mut it = expect_array(raw_payload, 4, "feed-batch")
                .map_err(|e| e.to_string())?
                .into_iter();
            let raw_entries = expect_arr_any(it.next().unwrap(), "feed-entries")?;
            let mut entries = Vec::with_capacity(raw_entries.len());
            for entry in raw_entries {
                let mut eit = expect_array(entry, 6, "feed-entry")
                    .map_err(|e| e.to_string())?
                    .into_iter();
                let cursor =
                    expect_u64(eit.next().unwrap(), "ingest-cursor").map_err(|e| e.to_string())?;
                let change_id = ChangeId::from_cbor_as(eit.next().unwrap(), "change-id")
                    .map_err(|e| e.to_string())?;
                let actor_id = ActorId::from_cbor_as(eit.next().unwrap(), "actor-id")
                    .map_err(|e| e.to_string())?;
                let seq =
                    expect_u64(eit.next().unwrap(), "actor-sequence").map_err(|e| e.to_string())?;
                if seq == 0 {
                    return Err("feed-entry actor_sequence must be at least 1".into());
                }
                let tx_id = TransactionId::from_cbor_as(eit.next().unwrap(), "transaction-id")
                    .map_err(|e| e.to_string())?;
                let canonical = match eit.next().unwrap() {
                    CborValue::Null => CborValue::Null,
                    other => CborValue::Bytes(
                        expect_bytes(other, "canonical-bytes").map_err(|e| e.to_string())?,
                    ),
                };
                entries.push(CborValue::Array(vec![
                    CborValue::Int(i128::from(cursor)),
                    change_id.to_cbor(),
                    actor_id.to_cbor(),
                    CborValue::Int(i128::from(seq)),
                    tx_id.to_cbor(),
                    canonical,
                ]));
            }
            let next_cursor =
                expect_u64(it.next().unwrap(), "next-cursor").map_err(|e| e.to_string())?;
            let caught_up = expect_bool_val(it.next().unwrap(), "caught-up")?;
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                CborValue::Array(entries),
                CborValue::Int(i128::from(next_cursor)),
                CborValue::Bool(caught_up),
                state_hash.to_cbor(),
            ])
        }
        29 => {
            let mut it = expect_array(raw_payload, 3, "feed-cursor-expired")
                .map_err(|e| e.to_string())?
                .into_iter();
            let pruned = expect_u64(it.next().unwrap(), "pruned-through-cursor")
                .map_err(|e| e.to_string())?;
            let latest =
                expect_u64(it.next().unwrap(), "latest-cursor").map_err(|e| e.to_string())?;
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(pruned)),
                CborValue::Int(i128::from(latest)),
                state_hash.to_cbor(),
            ])
        }
        31 => {
            let mut it = expect_array(raw_payload, 3, "read-stream-start")
                .map_err(|e| e.to_string())?
                .into_iter();
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            let total_bytes =
                expect_u64(it.next().unwrap(), "total-bytes").map_err(|e| e.to_string())?;
            if total_bytes == 0 {
                return Err("read-stream-start total_bytes must be at least 1".into());
            }
            let view_sha256 =
                expect_bytes(it.next().unwrap(), "view-sha256").map_err(|e| e.to_string())?;
            if view_sha256.len() != 32 {
                return Err("read-stream-start view_sha256 must be 32 bytes".into());
            }
            CborValue::Array(vec![
                state_hash.to_cbor(),
                CborValue::Int(i128::from(total_bytes)),
                CborValue::Bytes(view_sha256),
            ])
        }
        32 => {
            let mut it = expect_array(raw_payload, 3, "read-stream-chunk")
                .map_err(|e| e.to_string())?
                .into_iter();
            let offset = expect_u64(it.next().unwrap(), "offset").map_err(|e| e.to_string())?;
            let data = expect_bytes(it.next().unwrap(), "data").map_err(|e| e.to_string())?;
            if data.is_empty() || data.len() > MAX_SNAPSHOT_CHUNK_DATA_BYTES {
                return Err("read-stream-chunk data length out of bounds".into());
            }
            let done = expect_bool_val(it.next().unwrap(), "done")?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(offset)),
                CborValue::Bytes(data),
                CborValue::Bool(done),
            ])
        }
        33 => {
            let mut it = expect_array(raw_payload, 5, "bulk-command-start")
                .map_err(|e| e.to_string())?
                .into_iter();
            let upload_id =
                expect_u64(it.next().unwrap(), "upload-id").map_err(|e| e.to_string())?;
            let total_bytes =
                expect_u64(it.next().unwrap(), "total-bytes").map_err(|e| e.to_string())?;
            if total_bytes == 0 {
                return Err("bulk-command-start total_bytes must be at least 1".into());
            }
            let sha256 = expect_bytes(it.next().unwrap(), "sha256").map_err(|e| e.to_string())?;
            if sha256.len() != 32 {
                return Err("bulk-command-start sha256 must be 32 bytes".into());
            }
            let undoable = expect_bool_val(it.next().unwrap(), "undoable")?;
            let group = match it.next().unwrap() {
                CborValue::Null => CborValue::Null,
                other => {
                    CborValue::Text(expect_text(other, "undo-group").map_err(|e| e.to_string())?)
                }
            };
            CborValue::Array(vec![
                CborValue::Int(i128::from(upload_id)),
                CborValue::Int(i128::from(total_bytes)),
                CborValue::Bytes(sha256),
                CborValue::Bool(undoable),
                group,
            ])
        }
        34 => {
            let mut it = expect_array(raw_payload, 4, "bulk-command-chunk")
                .map_err(|e| e.to_string())?
                .into_iter();
            let upload_id =
                expect_u64(it.next().unwrap(), "upload-id").map_err(|e| e.to_string())?;
            let offset = expect_u64(it.next().unwrap(), "offset").map_err(|e| e.to_string())?;
            let data = expect_bytes(it.next().unwrap(), "data").map_err(|e| e.to_string())?;
            if data.is_empty() || data.len() > MAX_SNAPSHOT_CHUNK_DATA_BYTES {
                return Err("bulk-command-chunk data length out of bounds".into());
            }
            let done = expect_bool_val(it.next().unwrap(), "done")?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(upload_id)),
                CborValue::Int(i128::from(offset)),
                CborValue::Bytes(data),
                CborValue::Bool(done),
            ])
        }
        35 => {
            let mut it = expect_array(raw_payload, 1, "bulk-command-commit")
                .map_err(|e| e.to_string())?
                .into_iter();
            let upload_id =
                expect_u64(it.next().unwrap(), "upload-id").map_err(|e| e.to_string())?;
            CborValue::Array(vec![CborValue::Int(i128::from(upload_id))])
        }
        36 => {
            let mut it = expect_array(raw_payload, 3, "change-group-start")
                .map_err(|e| e.to_string())?
                .into_iter();
            let group_id =
                expect_bytes(it.next().unwrap(), "group-id").map_err(|e| e.to_string())?;
            if group_id.len() != 16 {
                return Err("change-group-start group_id must be 16 bytes".into());
            }
            let total_changes =
                expect_u64(it.next().unwrap(), "total-changes").map_err(|e| e.to_string())?;
            let total_bytes =
                expect_u64(it.next().unwrap(), "total-bytes").map_err(|e| e.to_string())?;
            if total_changes == 0 || total_bytes == 0 {
                return Err("change-group-start counts must be at least 1".into());
            }
            CborValue::Array(vec![
                CborValue::Bytes(group_id),
                CborValue::Int(i128::from(total_changes)),
                CborValue::Int(i128::from(total_bytes)),
            ])
        }
        37 => {
            let mut it = expect_array(raw_payload, 4, "change-group-chunk")
                .map_err(|e| e.to_string())?
                .into_iter();
            let group_id =
                expect_bytes(it.next().unwrap(), "group-id").map_err(|e| e.to_string())?;
            if group_id.len() != 16 {
                return Err("change-group-chunk group_id must be 16 bytes".into());
            }
            let index = expect_u64(it.next().unwrap(), "index").map_err(|e| e.to_string())?;
            let raw_changes = expect_arr_any(it.next().unwrap(), "changes")?;
            if raw_changes.is_empty() {
                return Err("change-group-chunk changes must not be empty".into());
            }
            let changes = raw_changes
                .into_iter()
                .map(|c| {
                    expect_bytes(c, "change-bytes")
                        .map(CborValue::Bytes)
                        .map_err(|e| e.to_string())
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let done = expect_bool_val(it.next().unwrap(), "done")?;
            CborValue::Array(vec![
                CborValue::Bytes(group_id),
                CborValue::Int(i128::from(index)),
                CborValue::Array(changes),
                CborValue::Bool(done),
            ])
        }
        38 => {
            let mut it = expect_array(raw_payload, 1, "change-group-commit")
                .map_err(|e| e.to_string())?
                .into_iter();
            let group_id =
                expect_bytes(it.next().unwrap(), "group-id").map_err(|e| e.to_string())?;
            if group_id.len() != 16 {
                return Err("change-group-commit group_id must be 16 bytes".into());
            }
            CborValue::Array(vec![CborValue::Bytes(group_id)])
        }
        39 => {
            let items = expect_arr_any(raw_payload, "checkpoint-request")?;
            if items.is_empty() {
                return Err("checkpoint-request requires a discriminator".into());
            }
            let len = items.len();
            let mut it = items.into_iter();
            let kind = expect_u64(it.next().unwrap(), "checkpoint-request-kind")
                .map_err(|e| e.to_string())?;
            match (kind, len) {
                (0, 2) => {
                    let label =
                        expect_text(it.next().unwrap(), "label").map_err(|e| e.to_string())?;
                    CborValue::Array(vec![CborValue::Int(0), CborValue::Text(label)])
                }
                (1, 1) => CborValue::Array(vec![CborValue::Int(1)]),
                (2, 2) => {
                    let ckpt_id = expect_bytes(it.next().unwrap(), "checkpoint-id")
                        .map_err(|e| e.to_string())?;
                    if ckpt_id.len() != 16 {
                        return Err("checkpoint-request checkpoint_id must be 16 bytes".into());
                    }
                    CborValue::Array(vec![CborValue::Int(2), CborValue::Bytes(ckpt_id)])
                }
                _ => return Err(format!("invalid checkpoint-request ({kind}, len {len})")),
            }
        }
        40 => {
            let check_meta = |val: CborValue| -> std::result::Result<CborValue, String> {
                let mut mit = expect_array(val, 7, "checkpoint-metadata")
                    .map_err(|e| e.to_string())?
                    .into_iter();
                let ckpt_id = expect_bytes(mit.next().unwrap(), "checkpoint-id")
                    .map_err(|e| e.to_string())?;
                if ckpt_id.len() != 16 {
                    return Err("checkpoint-metadata checkpoint_id must be 16 bytes".into());
                }
                let snap_gen = expect_u64(mit.next().unwrap(), "snapshot-generation")
                    .map_err(|e| e.to_string())?;
                let state_hash = KernelStateHash::from_cbor_as(mit.next().unwrap(), "state-hash")
                    .map_err(|e| e.to_string())?;
                let cursor =
                    expect_u64(mit.next().unwrap(), "ingest-cursor").map_err(|e| e.to_string())?;
                let label = expect_text(mit.next().unwrap(), "label").map_err(|e| e.to_string())?;
                let created_by = match mit.next().unwrap() {
                    CborValue::Null => CborValue::Null,
                    other => CborValue::Text(
                        expect_text(other, "created-by").map_err(|e| e.to_string())?,
                    ),
                };
                let created_at = expect_u64(mit.next().unwrap(), "created-at-unix-secs")
                    .map_err(|e| e.to_string())?;
                Ok(CborValue::Array(vec![
                    CborValue::Bytes(ckpt_id),
                    CborValue::Int(i128::from(snap_gen)),
                    state_hash.to_cbor(),
                    CborValue::Int(i128::from(cursor)),
                    CborValue::Text(label),
                    created_by,
                    CborValue::Int(i128::from(created_at)),
                ]))
            };
            let items = expect_arr_any(raw_payload, "checkpoint-response")?;
            if items.is_empty() {
                return Err("checkpoint-response requires a discriminator".into());
            }
            let len = items.len();
            let mut it = items.into_iter();
            let kind = expect_u64(it.next().unwrap(), "checkpoint-response-kind")
                .map_err(|e| e.to_string())?;
            match (kind, len) {
                (0, 2) => {
                    let meta = check_meta(it.next().unwrap())?;
                    CborValue::Array(vec![CborValue::Int(0), meta])
                }
                (1, 2) => {
                    let raw_list = expect_arr_any(it.next().unwrap(), "checkpoint-list")?;
                    let mut out = Vec::with_capacity(raw_list.len());
                    for item in raw_list {
                        out.push(check_meta(item)?);
                    }
                    CborValue::Array(vec![CborValue::Int(1), CborValue::Array(out)])
                }
                (2, 3) => {
                    let ckpt_id = expect_bytes(it.next().unwrap(), "checkpoint-id")
                        .map_err(|e| e.to_string())?;
                    if ckpt_id.len() != 16 {
                        return Err("checkpoint-response checkpoint_id must be 16 bytes".into());
                    }
                    let deleted = expect_bool_val(it.next().unwrap(), "deleted")?;
                    CborValue::Array(vec![
                        CborValue::Int(2),
                        CborValue::Bytes(ckpt_id),
                        CborValue::Bool(deleted),
                    ])
                }
                _ => return Err(format!("invalid checkpoint-response ({kind}, len {len})")),
            }
        }
        41 => {
            let mut it = expect_array(raw_payload, 3, "seal-from-checkpoint-request")
                .map_err(|e| e.to_string())?
                .into_iter();
            let ckpt_id =
                expect_bytes(it.next().unwrap(), "checkpoint-id").map_err(|e| e.to_string())?;
            if ckpt_id.len() != 16 {
                return Err("seal-from-checkpoint-request checkpoint_id must be 16 bytes".into());
            }
            let succ_doc = DocumentId::from_cbor_as(it.next().unwrap(), "successor-document-id")
                .map_err(|e| e.to_string())?;
            let succ_scope = ScopeId::from_cbor_as(it.next().unwrap(), "successor-scope-id")
                .map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                CborValue::Bytes(ckpt_id),
                succ_doc.to_cbor(),
                succ_scope.to_cbor(),
            ])
        }
        42 => {
            let mut it = expect_array(raw_payload, 8, "undo-mark-response")
                .map_err(|e| e.to_string())?
                .into_iter();
            let mark_id = expect_u64(it.next().unwrap(), "mark-id").map_err(|e| e.to_string())?;
            let undo_depth =
                expect_u64(it.next().unwrap(), "undo-depth").map_err(|e| e.to_string())?;
            let redo_depth =
                expect_u64(it.next().unwrap(), "redo-depth").map_err(|e| e.to_string())?;
            let (_, change_ids) = check_change_ids(it.next().unwrap(), "change-ids", false)?;
            let state_hash = KernelStateHash::from_cbor_as(it.next().unwrap(), "state-hash")
                .map_err(|e| e.to_string())?;
            let patches = expect_bytes(it.next().unwrap(), "patches").map_err(|e| e.to_string())?;
            let can_undo = expect_bool_val(it.next().unwrap(), "can-undo")?;
            let can_redo = expect_bool_val(it.next().unwrap(), "can-redo")?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(mark_id)),
                CborValue::Int(i128::from(undo_depth)),
                CborValue::Int(i128::from(redo_depth)),
                change_ids,
                state_hash.to_cbor(),
                CborValue::Bytes(patches),
                CborValue::Bool(can_undo),
                CborValue::Bool(can_redo),
            ])
        }
        44 => {
            let mut it = expect_array(raw_payload, 4, "successor-id-map-response")
                .map_err(|e| e.to_string())?
                .into_iter();
            let sealed_state_hash =
                KernelStateHash::from_cbor_as(it.next().unwrap(), "sealed-state-hash")
                    .map_err(|e| e.to_string())?;
            let succ_doc = DocumentId::from_cbor_as(it.next().unwrap(), "successor-document-id")
                .map_err(|e| e.to_string())?;
            let succ_scope = ScopeId::from_cbor_as(it.next().unwrap(), "successor-scope-id")
                .map_err(|e| e.to_string())?;
            let map_bytes =
                expect_bytes(it.next().unwrap(), "map-bytes").map_err(|e| e.to_string())?;
            CborValue::Array(vec![
                sealed_state_hash.to_cbor(),
                succ_doc.to_cbor(),
                succ_scope.to_cbor(),
                CborValue::Bytes(map_bytes),
            ])
        }
        45 => {
            let items = expect_arr_any(raw_payload, "multi-feed-subscribe")?;
            if !(3..=5).contains(&items.len()) {
                return Err(format!(
                    "invalid multi-feed-subscribe payload length {}",
                    items.len()
                ));
            }
            CborValue::Array(items)
        }
        46 => {
            let items =
                expect_array(raw_payload, 4, "multi-feed-batch").map_err(|e| e.to_string())?;
            CborValue::Array(items)
        }
        47 => {
            let items = expect_array(raw_payload, 3, "multi-feed-cursor-expired")
                .map_err(|e| e.to_string())?;
            CborValue::Array(items)
        }
        48 => {
            if raw_payload != CborValue::Null {
                return Err("multi-feed-unsubscribe payload must be null".into());
            }
            CborValue::Null
        }
        other => return Err(format!("unsupported wire frame type tag {other}")),
    };

    let assembled = canonical_map(vec![
        (
            CborValue::Text("protocol_version".into()),
            CborValue::Int(i128::from(protocol_version)),
        ),
        (
            CborValue::Text("frame_type".into()),
            CborValue::Int(i128::from(frame_type)),
        ),
        (CborValue::Text("session_id".into()), session_id.to_cbor()),
        (CborValue::Text("document_id".into()), document_id.to_cbor()),
        (
            CborValue::Text("scope_id".into()),
            scope_id.map(|s| s.to_cbor()).unwrap_or(CborValue::Null),
        ),
        (
            CborValue::Text("request_id".into()),
            request_id
                .map(|r| CborValue::Int(i128::from(r)))
                .unwrap_or(CborValue::Null),
        ),
        (CborValue::Text("payload".into()), payload_cbor),
        (
            CborValue::Text("checksum".into()),
            checksum.map(CborValue::Bytes).unwrap_or(CborValue::Null),
        ),
    ])
    .map_err(|e| e.to_string())?;
    let reencoded = encode(&assembled).map_err(|e| e.to_string())?;
    if reencoded != bytes {
        return Err("re-encoded wire frame bytes differ from input".into());
    }
    Ok(frame_type)
}

/// One change in a `catalog-parity-v1-goldens.json` family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogParityChange {
    pub id: String,
    pub change_id: String,
    pub canonical_cbor_bytes: Vec<u8>,
}

/// One read query/view pair in a `catalog-parity-v1-goldens.json` family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogParityRead {
    pub id: String,
    pub query_cbor_bytes: Vec<u8>,
    pub view_cbor_bytes: Vec<u8>,
}

/// One expected `TableProjection` v1 entry in a `catalog-parity-v1-goldens.json` family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogParityTableProjection {
    pub component_id: ComponentId,
    pub projection_cbor_bytes: Vec<u8>,
}

/// One expected `ChartProjection` v1 entry in a `catalog-parity-v1-goldens.json` family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogParityChartProjection {
    pub component_id: ComponentId,
    pub projection_cbor_bytes: Vec<u8>,
}

/// One expected chart projection failure (e.g., rule `V2` column type mismatch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogParityChartProjectionError {
    pub component_id: ComponentId,
    pub expected_error: String,
}

/// One conformance vector family from `catalog-parity-v1-goldens.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogParityFamily {
    pub id: String,
    pub category: String,
    pub subject: String,
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub changes: Vec<CatalogParityChange>,
    pub canonical_state_bytes: Vec<u8>,
    pub kernel_state_hash: String,
    pub snapshot_blob_bytes: Vec<u8>,
    pub snapshot_blob_hash: String,
    pub reads: Vec<CatalogParityRead>,
    pub table_projections: Vec<CatalogParityTableProjection>,
    pub chart_projections: Vec<CatalogParityChartProjection>,
    pub chart_projection_errors: Vec<CatalogParityChartProjectionError>,
}

/// Parsed top-level `catalog-parity-v1-goldens.json` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogParityVectorFile {
    pub format_version: u64,
    pub description: String,
    pub families: Vec<CatalogParityFamily>,
}

/// Generates all `n!` index permutations of `0..n` in lexicographic order.
pub fn permutations_of_indices(n: usize) -> Vec<Vec<usize>> {
    fn generate(prefix: &mut Vec<usize>, remaining: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if remaining.is_empty() {
            out.push(prefix.clone());
            return;
        }
        for i in 0..remaining.len() {
            let item = remaining.remove(i);
            prefix.push(item);
            generate(prefix, remaining, out);
            prefix.pop();
            remaining.insert(i, item);
        }
    }
    let mut out = Vec::new();
    let mut prefix = Vec::with_capacity(n);
    let mut remaining: Vec<usize> = (0..n).collect();
    generate(&mut prefix, &mut remaining, &mut out);
    out
}

/// Parses `catalog-parity-v1-goldens.json` from a JSON string.
pub fn parse_catalog_parity_v1_goldens(json: &str) -> CatalogParityVectorFile {
    let root: serde_json::Value =
        serde_json::from_str(json).expect("catalog-parity-v1-goldens.json must be valid JSON");
    let format_version = root["format_version"]
        .as_u64()
        .expect("format_version must be u64");
    let description = root["description"]
        .as_str()
        .expect("description must be string")
        .to_owned();
    let families = root["families"]
        .as_array()
        .expect("families must be an array")
        .iter()
        .map(|entry| {
            let id = entry["id"].as_str().expect("family id").to_owned();
            let category = entry["category"]
                .as_str()
                .expect("family category")
                .to_owned();
            let subject = entry["subject"]
                .as_str()
                .expect("family subject")
                .to_owned();
            let document_id = DocumentId::from_hex(
                entry["document_id_hex"]
                    .as_str()
                    .expect("family document_id_hex"),
            )
            .expect("valid document_id_hex");
            let scope_id =
                ScopeId::from_hex(entry["scope_id_hex"].as_str().expect("family scope_id_hex"))
                    .expect("valid scope_id_hex");
            let changes = entry["changes"]
                .as_array()
                .expect("family changes")
                .iter()
                .map(|ch| CatalogParityChange {
                    id: ch["id"].as_str().expect("change id").to_owned(),
                    change_id: ch["change_id"].as_str().expect("change_id").to_owned(),
                    canonical_cbor_bytes: hex_to_bytes(
                        ch["canonical_cbor_hex"]
                            .as_str()
                            .expect("change canonical_cbor_hex"),
                    ),
                })
                .collect();
            let canonical_state_bytes = hex_to_bytes(
                entry["canonical_state_hex"]
                    .as_str()
                    .expect("canonical_state_hex"),
            );
            let kernel_state_hash = entry["kernel_state_hash"]
                .as_str()
                .expect("kernel_state_hash")
                .to_owned();
            let snapshot_blob_bytes = hex_to_bytes(
                entry["snapshot_blob_hex"]
                    .as_str()
                    .expect("snapshot_blob_hex"),
            );
            let snapshot_blob_hash = entry["snapshot_blob_hash"]
                .as_str()
                .expect("snapshot_blob_hash")
                .to_owned();
            let reads = entry["reads"]
                .as_array()
                .expect("family reads")
                .iter()
                .map(|rd| CatalogParityRead {
                    id: rd["id"].as_str().expect("read id").to_owned(),
                    query_cbor_bytes: hex_to_bytes(
                        rd["query_cbor_hex"].as_str().expect("query_cbor_hex"),
                    ),
                    view_cbor_bytes: hex_to_bytes(
                        rd["view_cbor_hex"].as_str().expect("view_cbor_hex"),
                    ),
                })
                .collect();
            let table_projections = entry
                .get("table_projections")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|tp| CatalogParityTableProjection {
                            component_id: ComponentId::from_hex(
                                tp["component_id_hex"]
                                    .as_str()
                                    .expect("tp component_id_hex"),
                            )
                            .expect("valid tp component_id_hex"),
                            projection_cbor_bytes: hex_to_bytes(
                                tp["projection_cbor_hex"]
                                    .as_str()
                                    .expect("tp projection_cbor_hex"),
                            ),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let chart_projections = entry
                .get("chart_projections")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|cp| CatalogParityChartProjection {
                            component_id: ComponentId::from_hex(
                                cp["component_id_hex"]
                                    .as_str()
                                    .expect("cp component_id_hex"),
                            )
                            .expect("valid cp component_id_hex"),
                            projection_cbor_bytes: hex_to_bytes(
                                cp["projection_cbor_hex"]
                                    .as_str()
                                    .expect("cp projection_cbor_hex"),
                            ),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let chart_projection_errors = entry
                .get("chart_projection_errors")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|cpe| CatalogParityChartProjectionError {
                            component_id: ComponentId::from_hex(
                                cpe["component_id_hex"]
                                    .as_str()
                                    .expect("cpe component_id_hex"),
                            )
                            .expect("valid cpe component_id_hex"),
                            expected_error: cpe["expected_error"]
                                .as_str()
                                .expect("cpe expected_error")
                                .to_owned(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            CatalogParityFamily {
                id,
                category,
                subject,
                document_id,
                scope_id,
                changes,
                canonical_state_bytes,
                kernel_state_hash,
                snapshot_blob_bytes,
                snapshot_blob_hash,
                reads,
                table_projections,
                chart_projections,
                chart_projection_errors,
            }
        })
        .collect();
    CatalogParityVectorFile {
        format_version,
        description,
        families,
    }
}

/// Loads `tests/conformance/vectors/catalog-parity-v1-goldens.json` (embedded via `include_str!`
/// so both native and `wasm32-unknown-unknown` targets can reuse it).
pub fn catalog_parity_v1_goldens() -> CatalogParityVectorFile {
    const CATALOG_PARITY_GOLDENS: &str =
        include_str!("../../../../tests/conformance/vectors/catalog-parity-v1-goldens.json");
    parse_catalog_parity_v1_goldens(CATALOG_PARITY_GOLDENS)
}

/// One frozen snapshot golden from `binary-v1-goldens.json`, decoded so ABI
/// and binding consumers can assert their surface without parsing JSON.
pub struct SnapshotGolden {
    pub snapshot_blob_bytes: Vec<u8>,
    pub kernel_state_hash: String,
    pub view_hash: String,
    pub frontier_hash: String,
    pub snapshot_blob_hash: String,
}

/// Look up a snapshot golden by id (`empty`, `populated`).
/// Panics on an unknown id: goldens are frozen fixtures, so a missing id is a
/// test-authoring bug, never a runtime condition.
pub fn snapshot_golden(id: &str) -> SnapshotGolden {
    let root: serde_json::Value =
        serde_json::from_str(BINARY_GOLDENS).expect("golden vectors must be valid JSON");
    let item = root["snapshots"]
        .as_array()
        .expect("golden vectors must list snapshots")
        .iter()
        .find(|item| item["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("unknown snapshot golden id {id}"));
    SnapshotGolden {
        snapshot_blob_bytes: hex_to_bytes(item["snapshot_blob_hex"].as_str().unwrap()),
        kernel_state_hash: item["kernel_state_hash"].as_str().unwrap().to_string(),
        view_hash: item["view_hash"].as_str().unwrap().to_string(),
        frontier_hash: item["frontier_hash"].as_str().unwrap().to_string(),
        snapshot_blob_hash: item["snapshot_blob_hash"].as_str().unwrap().to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct CommandGoldenCase {
    pub id: String,
    pub change_id: String,
    pub outbound_change_bytes: Vec<u8>,
    pub post_kernel_state_hash: String,
    pub patches_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CommandGoldenSuite {
    pub actor_id: String,
    /// The root text of the base document (derived by its operation 36).
    pub text_id: String,
    pub base_kernel_state_hash: String,
    pub base_snapshot_blob_bytes: Vec<u8>,
    pub cases: Vec<CommandGoldenCase>,
}

pub fn command_vectors_golden() -> CommandGoldenSuite {
    let root: serde_json::Value =
        serde_json::from_str(BINARY_GOLDENS).expect("golden vectors must be valid JSON");
    let item = &root["command_vectors"];
    let cases = item["cases"]
        .as_array()
        .expect("command_vectors must list cases")
        .iter()
        .map(|case| CommandGoldenCase {
            id: case["id"].as_str().unwrap().to_string(),
            change_id: case["change_id"].as_str().unwrap().to_string(),
            outbound_change_bytes: hex_to_bytes(case["outbound_change_cbor_hex"].as_str().unwrap()),
            post_kernel_state_hash: case["post_kernel_state_hash"].as_str().unwrap().to_string(),
            patches_bytes: hex_to_bytes(case["patches_cbor_hex"].as_str().unwrap()),
        })
        .collect();
    CommandGoldenSuite {
        actor_id: item["actor_id"].as_str().unwrap().to_string(),
        text_id: item["text_id"].as_str().unwrap().to_string(),
        base_kernel_state_hash: item["base_kernel_state_hash"].as_str().unwrap().to_string(),
        base_snapshot_blob_bytes: hex_to_bytes(item["base_snapshot_blob_hex"].as_str().unwrap()),
        cases,
    }
}

/// The identity of the only component of type `type_id` in the populated base document. Generic
/// components are created by operation 129, so their identity is derived from the creating
/// operation (ADR-0022 decision 2.1) and is read from the document, never chosen.
fn populated_component_id(base: &DocumentRuntime, type_id: &str) -> ComponentId {
    let state = base
        .component_state()
        .expect("the populated base has a component state");
    let mut components = state
        .components()
        .values()
        .filter(|envelope| envelope.definition().type_id == type_id);
    let component = components
        .next()
        .unwrap_or_else(|| panic!("the populated base holds a {type_id} component"))
        .component_id();
    assert!(
        components.next().is_none(),
        "the populated base holds exactly one {type_id} component"
    );
    component
}

/// The identity of the dataset of the populated base document: the only `core.dataset@1`
/// component.
pub fn populated_dataset_id(base: &DocumentRuntime) -> ComponentId {
    populated_component_id(base, "core.dataset")
}

/// The identity of the table view of the populated base document: the only `core.table-view@1`
/// component.
pub fn populated_table_view_id(base: &DocumentRuntime) -> ComponentId {
    populated_component_id(base, "core.table-view")
}

/// The identity of the chart view of the populated base document: the only `core.chart-view@1`
/// component.
pub fn populated_chart_view_id(base: &DocumentRuntime) -> ComponentId {
    populated_component_id(base, "core.chart-view")
}

/// The command of a golden command vector, applied to the populated base `base` (RM4.5 R2c: the
/// dataset that the cell and view commands name is the one the base holds). A component command is
/// a [`VectorCommand`] that every surface expands into generic host commands (RM4.5 R5).
pub fn command_for_golden_id(id: &str, base: &DocumentRuntime) -> VectorCommand {
    let text_id = populated_text_id(base);

    match id {
        "insert-text" => VectorCommand::Host(Command::InsertText {
            text_id,
            scalar_index: 6,
            text: "✨".into(),
        }),
        "delete-text" => VectorCommand::Host(Command::DeleteText {
            text_id,
            start_scalar: 5,
            end_scalar: 7,
        }),
        "set-mark" => VectorCommand::Host(Command::SetMark {
            text_id,
            start_scalar: 6,
            end_scalar: 10,
            key: "core.italic".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Expanding,
        }),
        "clear-mark" => VectorCommand::Host(Command::ClearMark {
            text_id,
            start_scalar: 0,
            end_scalar: 5,
            key: "core.bold".into(),
            boundary_mode: MarkBoundaryMode::Fixed,
        }),
        "create-text-comment" => VectorCommand::Host(Command::CreateTextComment {
            text_id,
            start_scalar: 6,
            end_scalar: 10,
            body: "check suffix".into(),
            created_by: MetadataValue::Text("reviewer".into()),
            quoted_context: Some("beta".into()),
        }),
        "create-text-block" => VectorCommand::TextBlock {
            kind: TextBlockKind::Heading { level: 2 },
            block_index: 1,
        },
        "create-dataset" => VectorCommand::Dataset {
            fields: vec![
                DatasetField {
                    field_id: "label".into(),
                    field_type: DatasetFieldType::Text,
                },
                DatasetField {
                    field_id: "metric".into(),
                    field_type: DatasetFieldType::Int,
                },
            ],
        },
        "set-dataset-cell" => VectorCommand::DatasetCell {
            dataset_id: populated_dataset_id(base),
            row_id: "row-2".into(),
            field_id: "score".into(),
            value: DatasetCellValue::Int(42),
        },
        "create-table-view" => VectorCommand::TableView {
            dataset_id: populated_dataset_id(base),
        },
        "create-chart-view" => VectorCommand::ChartView {
            dataset_id: populated_dataset_id(base),
            label_field_id: "name".into(),
            value_field_id: "score".into(),
        },
        other => panic!("unknown command golden id {other}"),
    }
}

#[derive(Debug, Clone)]
pub struct TransactionLifecycleGolden {
    pub id: String,
    pub actor_id: String,
    /// The root text that the first step of the vector creates (derived by its operation 36).
    pub text_id: String,
    pub initial_kernel_state_hash: String,
    pub step_1_patches_bytes: Vec<u8>,
    pub step_2_patches_bytes: Vec<u8>,
    pub step_3_expected_error: String,
    pub step_4_patches_bytes: Vec<u8>,
    pub committed_change_id: String,
    pub committed_outbound_change_bytes: Vec<u8>,
    pub committed_patches_bytes: Vec<u8>,
    pub post_commit_kernel_state_hash: String,
    pub post_commit_visible_text: String,
    pub followup_change_id: String,
    pub followup_outbound_change_bytes: Vec<u8>,
    pub followup_patches_bytes: Vec<u8>,
    pub post_followup_kernel_state_hash: String,
    pub post_followup_visible_text: String,
}

pub fn transaction_lifecycle_golden(id: &str) -> TransactionLifecycleGolden {
    let root: serde_json::Value =
        serde_json::from_str(BINARY_GOLDENS).expect("golden vectors must be valid JSON");
    let item = root["transaction_lifecycle"]
        .as_array()
        .expect("golden vectors must list transaction_lifecycle")
        .iter()
        .find(|item| item["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("unknown transaction_lifecycle golden id {id}"));
    TransactionLifecycleGolden {
        id: item["id"].as_str().unwrap().to_string(),
        actor_id: item["actor_id"].as_str().unwrap().to_string(),
        text_id: item["text_id"].as_str().unwrap().to_string(),
        initial_kernel_state_hash: item["initial_kernel_state_hash"]
            .as_str()
            .unwrap()
            .to_string(),
        step_1_patches_bytes: hex_to_bytes(item["step_1_patches_cbor_hex"].as_str().unwrap()),
        step_2_patches_bytes: hex_to_bytes(item["step_2_patches_cbor_hex"].as_str().unwrap()),
        step_3_expected_error: item["step_3_expected_error"].as_str().unwrap().to_string(),
        step_4_patches_bytes: hex_to_bytes(item["step_4_patches_cbor_hex"].as_str().unwrap()),
        committed_change_id: item["committed_change_id"].as_str().unwrap().to_string(),
        committed_outbound_change_bytes: hex_to_bytes(
            item["committed_outbound_change_cbor_hex"].as_str().unwrap(),
        ),
        committed_patches_bytes: hex_to_bytes(item["committed_patches_cbor_hex"].as_str().unwrap()),
        post_commit_kernel_state_hash: item["post_commit_kernel_state_hash"]
            .as_str()
            .unwrap()
            .to_string(),
        post_commit_visible_text: item["post_commit_visible_text"]
            .as_str()
            .unwrap()
            .to_string(),
        followup_change_id: item["followup_change_id"].as_str().unwrap().to_string(),
        followup_outbound_change_bytes: hex_to_bytes(
            item["followup_outbound_change_cbor_hex"].as_str().unwrap(),
        ),
        followup_patches_bytes: hex_to_bytes(item["followup_patches_cbor_hex"].as_str().unwrap()),
        post_followup_kernel_state_hash: item["post_followup_kernel_state_hash"]
            .as_str()
            .unwrap()
            .to_string(),
        post_followup_visible_text: item["post_followup_visible_text"]
            .as_str()
            .unwrap()
            .to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct AnchorVectorGolden {
    pub id: String,
    pub text_id: String,
    pub actor_1_id: String,
    pub actor_2_id: String,
    pub base_change_id: String,
    pub base_change_bytes: Vec<u8>,
    pub base_patches_bytes: Vec<u8>,
    pub base_kernel_state_hash: String,
    pub start_anchor_bytes: Vec<u8>,
    pub gap_before_anchor_bytes: Vec<u8>,
    pub gap_after_anchor_bytes: Vec<u8>,
    pub end_anchor_bytes: Vec<u8>,
    pub initial_resolved: [usize; 4],
    pub concurrent_insert_change_id: String,
    pub concurrent_insert_change_bytes: Vec<u8>,
    pub concurrent_insert_apply_patches_bytes: Vec<u8>,
    pub post_insert_kernel_state_hash: String,
    pub post_insert_visible_text: String,
    pub post_insert_resolved: [usize; 4],
    pub concurrent_delete_change_id: String,
    pub concurrent_delete_change_bytes: Vec<u8>,
    pub concurrent_delete_apply_patches_bytes: Vec<u8>,
    pub post_delete_kernel_state_hash: String,
    pub post_delete_visible_text: String,
    pub post_delete_resolved: [usize; 4],
}

pub fn anchor_vector_golden(id: &str) -> AnchorVectorGolden {
    let root: serde_json::Value =
        serde_json::from_str(BINARY_GOLDENS).expect("golden vectors must be valid JSON");
    let item = root["anchor_vectors"]
        .as_array()
        .expect("golden vectors must list anchor_vectors")
        .iter()
        .find(|item| item["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("unknown anchor_vector golden id {id}"));
    let parse_resolved = |key: &str| -> [usize; 4] {
        let arr = item[key].as_array().unwrap();
        [
            arr[0].as_u64().unwrap() as usize,
            arr[1].as_u64().unwrap() as usize,
            arr[2].as_u64().unwrap() as usize,
            arr[3].as_u64().unwrap() as usize,
        ]
    };
    AnchorVectorGolden {
        id: item["id"].as_str().unwrap().to_string(),
        text_id: item["text_id"].as_str().unwrap().to_string(),
        actor_1_id: item["actor_1_id"].as_str().unwrap().to_string(),
        actor_2_id: item["actor_2_id"].as_str().unwrap().to_string(),
        base_change_id: item["base_change_id"].as_str().unwrap().to_string(),
        base_change_bytes: hex_to_bytes(item["base_change_cbor_hex"].as_str().unwrap()),
        base_patches_bytes: hex_to_bytes(item["base_patches_cbor_hex"].as_str().unwrap()),
        base_kernel_state_hash: item["base_kernel_state_hash"].as_str().unwrap().to_string(),
        start_anchor_bytes: hex_to_bytes(item["start_anchor_cbor_hex"].as_str().unwrap()),
        gap_before_anchor_bytes: hex_to_bytes(item["gap_before_anchor_cbor_hex"].as_str().unwrap()),
        gap_after_anchor_bytes: hex_to_bytes(item["gap_after_anchor_cbor_hex"].as_str().unwrap()),
        end_anchor_bytes: hex_to_bytes(item["end_anchor_cbor_hex"].as_str().unwrap()),
        initial_resolved: parse_resolved("initial_resolved"),
        concurrent_insert_change_id: item["concurrent_insert_change_id"]
            .as_str()
            .unwrap()
            .to_string(),
        concurrent_insert_change_bytes: hex_to_bytes(
            item["concurrent_insert_change_cbor_hex"].as_str().unwrap(),
        ),
        concurrent_insert_apply_patches_bytes: hex_to_bytes(
            item["concurrent_insert_apply_patches_cbor_hex"]
                .as_str()
                .unwrap(),
        ),
        post_insert_kernel_state_hash: item["post_insert_kernel_state_hash"]
            .as_str()
            .unwrap()
            .to_string(),
        post_insert_visible_text: item["post_insert_visible_text"]
            .as_str()
            .unwrap()
            .to_string(),
        post_insert_resolved: parse_resolved("post_insert_resolved"),
        concurrent_delete_change_id: item["concurrent_delete_change_id"]
            .as_str()
            .unwrap()
            .to_string(),
        concurrent_delete_change_bytes: hex_to_bytes(
            item["concurrent_delete_change_cbor_hex"].as_str().unwrap(),
        ),
        concurrent_delete_apply_patches_bytes: hex_to_bytes(
            item["concurrent_delete_apply_patches_cbor_hex"]
                .as_str()
                .unwrap(),
        ),
        post_delete_kernel_state_hash: item["post_delete_kernel_state_hash"]
            .as_str()
            .unwrap()
            .to_string(),
        post_delete_visible_text: item["post_delete_visible_text"]
            .as_str()
            .unwrap()
            .to_string(),
        post_delete_resolved: parse_resolved("post_delete_resolved"),
    }
}

#[derive(Debug, Clone)]
pub struct UndoStepGolden {
    pub change_id: String,
    pub outbound_change_bytes: Vec<u8>,
    pub patches_bytes: Vec<u8>,
    pub post_kernel_state_hash: String,
}

#[derive(Debug, Clone)]
pub struct UndoVectorGolden {
    pub id: String,
    pub text_id: String,
    pub actor_id: String,
    pub setup_insert: UndoStepGolden,
    pub target_insert: UndoStepGolden,
    pub later_insert: UndoStepGolden,
    pub undo_target_change_id: String,
    pub undo_change_id: String,
    pub undo_outbound_change_bytes: Vec<u8>,
    pub undo_patches_bytes: Vec<u8>,
    pub undo_post_kernel_state_hash: String,
    pub undo_post_visible_text: String,
    pub unsupported_delete_target: UndoStepGolden,
    pub unsupported_delete_expected_error: String,
}

pub fn undo_vector_golden(id: &str) -> UndoVectorGolden {
    let root: serde_json::Value =
        serde_json::from_str(BINARY_GOLDENS).expect("golden vectors must be valid JSON");
    let item = root["undo_vectors"]
        .as_array()
        .expect("golden vectors must list undo_vectors")
        .iter()
        .find(|item| item["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("unknown undo_vector golden id {id}"));
    let parse_step = |step: &serde_json::Value| UndoStepGolden {
        change_id: step["change_id"].as_str().unwrap().to_string(),
        outbound_change_bytes: hex_to_bytes(step["outbound_change_cbor_hex"].as_str().unwrap()),
        patches_bytes: hex_to_bytes(step["patches_cbor_hex"].as_str().unwrap()),
        post_kernel_state_hash: step["post_kernel_state_hash"].as_str().unwrap().to_string(),
    };
    let undo = &item["undo"];
    let unsupported = &item["unsupported_delete_target"];
    UndoVectorGolden {
        id: item["id"].as_str().unwrap().to_string(),
        text_id: item["text_id"].as_str().unwrap().to_string(),
        actor_id: item["actor_id"].as_str().unwrap().to_string(),
        setup_insert: parse_step(&item["setup_insert"]),
        target_insert: parse_step(&item["target_insert"]),
        later_insert: parse_step(&item["later_insert"]),
        undo_target_change_id: undo["target_change_id"].as_str().unwrap().to_string(),
        undo_change_id: undo["change_id"].as_str().unwrap().to_string(),
        undo_outbound_change_bytes: hex_to_bytes(
            undo["outbound_change_cbor_hex"].as_str().unwrap(),
        ),
        undo_patches_bytes: hex_to_bytes(undo["patches_cbor_hex"].as_str().unwrap()),
        undo_post_kernel_state_hash: undo["post_kernel_state_hash"].as_str().unwrap().to_string(),
        undo_post_visible_text: undo["post_visible_text"].as_str().unwrap().to_string(),
        unsupported_delete_target: parse_step(unsupported),
        unsupported_delete_expected_error: unsupported["expected_error"]
            .as_str()
            .unwrap()
            .to_string(),
    }
}

/// Populated document authored with the current producer profile: text,
/// comments and datasets for cross-surface self-consistency checks. Historical
/// canonical goldens are tested separately by literal decode/readback; this
/// builder must not be used to regenerate their frozen identities.
///
/// RM4.5 R2b: the paragraph is created by `CreateComponent` of `core.paragraph@1` and placed by
/// `AttachComponent`, and its component and owned text are derived by the runtime (ADR-0022
/// decision 2.1), so the paragraph stays empty here. The text lives in one root text that the
/// document creates by an explicit operation 36 (ADR-0022 decision 2.3), whose identity every
/// binding reads from the created list of that step; the document therefore has the same state on
/// every surface.
pub fn build_populated_golden_document() -> DocumentRuntime {
    let mut runtime = runtime_for_actor(actor("00000000000000000000000000000001"));
    // One transaction, executed step by step: the dataset that the views and the cells name is
    // created by the transaction itself, so its derived identity is read from the step result
    // (RM4.5 R2c). Every binding builds the same change the same way, reading the identity from
    // the created list of the creating command.
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .expect("populated golden transaction must open");
    let mut placer =
        collab_runtime::sugar::BlockPlacer::new(&runtime).expect("the empty order is readable");
    let mut step = |runtime: &mut DocumentRuntime, command: VectorCommand| {
        execute_vector(runtime, handle, &mut placer, &command)
            .expect("populated golden step must execute")
    };
    step(
        &mut runtime,
        VectorCommand::TextBlock {
            kind: TextBlockKind::Paragraph,
            block_index: 0,
        },
    );
    let text_id = match step(&mut runtime, Command::CreateRootText.into())
        .created
        .as_slice()
    {
        [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text creation reports one root text, got {other:?}"),
    };
    step(
        &mut runtime,
        Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "abcd".into(),
        }
        .into(),
    );
    step(
        &mut runtime,
        Command::CreateTextComment {
            text_id,
            start_scalar: 0,
            end_scalar: 2,
            body: "note".into(),
            created_by: MetadataValue::Text("tester".into()),
            quoted_context: Some("ab".into()),
        }
        .into(),
    );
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
    );
    let collab_types::CreatedIdentity::Component(dataset_id) = created.created[0] else {
        panic!("a dataset creation reports its component first")
    };
    step(&mut runtime, VectorCommand::TableView { dataset_id });
    step(
        &mut runtime,
        VectorCommand::ChartView {
            dataset_id,
            label_field_id: "name".into(),
            value_field_id: "score".into(),
        },
    );
    step(
        &mut runtime,
        VectorCommand::DatasetCell {
            dataset_id,
            row_id: "row-1".into(),
            field_id: "name".into(),
            value: DatasetCellValue::Text("Ada".into()),
        },
    );
    step(
        &mut runtime,
        VectorCommand::DatasetCell {
            dataset_id,
            row_id: "row-1".into(),
            field_id: "score".into(),
            value: DatasetCellValue::Int(9),
        },
    );
    runtime
        .commit(handle)
        .expect("populated golden transaction must commit");
    // Second run in the same text, then a deletion, so the canonical state
    // carries multiple runs and a deletion interval.
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "XY".into(),
            }],
        )
        .expect("populated golden second run must commit");
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id,
                start_scalar: 2,
                end_scalar: 4,
            }],
        )
        .expect("populated golden deletion must commit");
    runtime
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorVectorDigest {
    pub id: String,
    pub kind: String,
    pub visible_text: String,
    pub state_hash_hex: String,
}

pub fn format_connector_digests_json(digests: &[ConnectorVectorDigest]) -> String {
    let items: Vec<serde_json::Value> = digests
        .iter()
        .map(|d| {
            serde_json::json!({
                "id": d.id,
                "kind": d.kind,
                "visibleText": d.visible_text,
                "stateHashHex": d.state_hash_hex,
            })
        })
        .collect();
    serde_json::to_string(&items).expect("connector digests must serialize to JSON")
}

/// The frozen F1 connector digest pin, `tests/conformance/vectors/connector-digests-v1.json`.
///
/// Every surface asserts its computed digests against this file by value. Tests
/// read the pin and never write it; it changes only through a reviewed update
/// recorded in the remediation brief.
pub fn pinned_connector_digests() -> Vec<ConnectorVectorDigest> {
    const CONNECTOR_DIGEST_PIN: &str =
        include_str!("../../../../tests/conformance/vectors/connector-digests-v1.json");
    let pin: serde_json::Value = serde_json::from_str(CONNECTOR_DIGEST_PIN)
        .expect("connector digest pin must be valid JSON");
    let entries = pin["digests"]
        .as_array()
        .expect("connector digest pin must hold a digests array");
    entries
        .iter()
        .map(|entry| ConnectorVectorDigest {
            id: entry["id"]
                .as_str()
                .expect("pinned id is a string")
                .to_string(),
            kind: entry["kind"]
                .as_str()
                .expect("pinned kind is a string")
                .to_string(),
            visible_text: entry["visibleText"]
                .as_str()
                .expect("pinned visibleText is a string")
                .to_string(),
            state_hash_hex: entry["stateHashHex"]
                .as_str()
                .expect("pinned stateHashHex is a string")
                .to_string(),
        })
        .collect()
}

#[derive(Debug, Clone)]
pub enum AbstractTextVectorCommand {
    Insert {
        scalar_index: usize,
        text: String,
    },
    Delete {
        start_scalar: usize,
        end_scalar: usize,
    },
}

#[derive(Debug, Clone)]
pub struct AbstractTextMarkSetup {
    pub start_scalar: usize,
    pub end_scalar: usize,
    pub key: String,
    pub value: bool,
    pub boundary_mode: String,
}

#[derive(Debug, Clone)]
pub struct AbstractTextAnchorSpec {
    pub name: String,
    pub scalar_index: usize,
    pub association: String,
}

#[derive(Debug, Clone)]
pub struct AbstractTextBranch {
    pub actor_id_hex: String,
    pub commands: Vec<AbstractTextVectorCommand>,
}

#[derive(Debug, Clone)]
pub struct AbstractTextVectorCase {
    pub id: String,
    pub initial: String,
    pub setup_marks: Vec<AbstractTextMarkSetup>,
    pub anchors: Vec<AbstractTextAnchorSpec>,
    pub branches: Vec<AbstractTextBranch>,
    pub deliveries: Vec<Vec<usize>>,
    pub expected_visible_text: String,
    pub forbidden_substrings: Vec<String>,
    pub contiguous_runs: Vec<String>,
    pub resolved_scalar_indexes: Vec<(String, usize)>,
    pub expected_change_applied_count: Option<usize>,
    pub expected_state_hash_hex: String,
}

pub fn connector_permutations(items: Vec<usize>) -> Vec<Vec<usize>> {
    if items.len() <= 1 {
        return vec![items];
    }
    let mut out = Vec::new();
    for index in 0..items.len() {
        let mut rest = items.clone();
        let head = rest.remove(index);
        for mut tail in connector_permutations(rest) {
            let mut item = vec![head];
            item.append(&mut tail);
            out.push(item);
        }
    }
    out
}

fn connector_byte_index_for_utf16_offset(text: &str, offset: usize) -> usize {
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

pub fn connector_apply_text_patches(mut text: String, patches: &[collab_types::Patch]) -> String {
    for patch in patches {
        match patch {
            collab_types::Patch::TextInserted {
                range,
                text: inserted,
                ..
            } => {
                let start = connector_byte_index_for_utf16_offset(&text, range.start);
                text.insert_str(start, inserted);
            }
            collab_types::Patch::TextDeleted { range, .. } => {
                let start = connector_byte_index_for_utf16_offset(&text, range.start);
                let end = connector_byte_index_for_utf16_offset(&text, range.end());
                text.replace_range(start..end, "");
            }
            _ => {}
        }
    }
    text
}

pub fn abstract_text_vectors() -> Vec<AbstractTextVectorCase> {
    use serde_json::Value;

    const TEXT_VECTORS_JSON: &str =
        include_str!("../../../../tests/conformance/vectors/text-v1-cases.json");
    let digests = run_connector_conformance_suite();
    let text_root: Value =
        serde_json::from_str(TEXT_VECTORS_JSON).expect("text-v1-cases.json must be valid JSON");
    text_root["cases"]
        .as_array()
        .expect("text cases array")
        .iter()
        .map(|case| {
            let id = case["id"].as_str().unwrap().to_string();
            let digest = digests
                .iter()
                .find(|d| d.kind == "text-v1" && d.id == id)
                .expect("matching text-v1 digest");
            let initial = case["initial"].as_str().unwrap_or("").to_string();
            let mut setup_marks = Vec::new();
            if let Some(setup) = case["setup"].as_array() {
                for step in setup {
                    if let Some(mark) = step.get("mark") {
                        setup_marks.push(AbstractTextMarkSetup {
                            start_scalar: mark["start_scalar"].as_u64().unwrap() as usize,
                            end_scalar: mark["end_scalar"].as_u64().unwrap() as usize,
                            key: mark["key"].as_str().unwrap().to_string(),
                            value: mark["value"].as_bool().unwrap(),
                            boundary_mode: mark["boundary_mode"].as_str().unwrap().to_string(),
                        });
                    }
                }
            }
            let mut anchors = Vec::new();
            if let Some(arr) = case.get("anchors").and_then(Value::as_array) {
                for item in arr {
                    anchors.push(AbstractTextAnchorSpec {
                        name: item["name"].as_str().unwrap().to_string(),
                        scalar_index: item["scalar_index"].as_u64().unwrap() as usize,
                        association: item["association"].as_str().unwrap().to_string(),
                    });
                }
            }
            let mut branches = Vec::new();
            if let Some(arr) = case.get("branches").and_then(Value::as_array) {
                for branch in arr {
                    let commands = branch["commands"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|cmd| {
                            if let Some(ins) = cmd.get("insert") {
                                AbstractTextVectorCommand::Insert {
                                    scalar_index: ins["scalar_index"].as_u64().unwrap() as usize,
                                    text: ins["text"].as_str().unwrap().to_string(),
                                }
                            } else if let Some(del) = cmd.get("delete") {
                                AbstractTextVectorCommand::Delete {
                                    start_scalar: del["start_scalar"].as_u64().unwrap() as usize,
                                    end_scalar: del["end_scalar"].as_u64().unwrap() as usize,
                                }
                            } else {
                                panic!("unknown branch command {cmd}");
                            }
                        })
                        .collect();
                    branches.push(AbstractTextBranch {
                        actor_id_hex: branch["actor"].as_str().unwrap().to_string(),
                        commands,
                    });
                }
            }
            let deliveries = match case.get("deliveries") {
                Some(Value::String(s)) if s == "all_permutations" => {
                    connector_permutations((0..branches.len()).collect())
                }
                Some(Value::Array(arr)) => arr
                    .iter()
                    .map(|d| {
                        d.as_array()
                            .unwrap()
                            .iter()
                            .map(|i| i.as_u64().unwrap() as usize)
                            .collect()
                    })
                    .collect(),
                _ => vec![(0..branches.len()).collect()],
            };
            let expected = &case["expected"];
            let forbidden_substrings = expected
                .get("forbidden_substrings")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|v| v.as_str().unwrap().to_string())
                        .collect()
                })
                .unwrap_or_default();
            let contiguous_runs = expected
                .get("contiguous_runs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|v| v.as_str().unwrap().to_string())
                        .collect()
                })
                .unwrap_or_default();
            let resolved_scalar_indexes = expected
                .get("resolved_scalar_indexes")
                .and_then(Value::as_object)
                .map(|obj| {
                    obj.iter()
                        .map(|(k, v)| (k.clone(), v.as_u64().unwrap() as usize))
                        .collect()
                })
                .unwrap_or_default();
            let expected_change_applied_count = expected
                .get("change_applied_count")
                .and_then(Value::as_u64)
                .map(|v| v as usize);

            AbstractTextVectorCase {
                id,
                initial,
                setup_marks,
                anchors,
                branches,
                deliveries,
                expected_visible_text: digest.visible_text.clone(),
                forbidden_substrings,
                contiguous_runs,
                resolved_scalar_indexes,
                expected_change_applied_count,
                expected_state_hash_hex: digest.state_hash_hex.clone(),
            }
        })
        .collect()
}

/// Drives the abstract text vectors (`text-v1-cases.json`), abstract replication
/// vectors (`replication-v1-cases.json`), and binary goldens (`binary-v1-goldens.json`)
/// through the connector-facing runtime contract (`create`, `from_snapshot`,
/// `snapshot`, semantic `Command` transactions, `apply_change`, `anchor_at`,
/// `resolve_anchor`, `undo_change`, `visible_text`, `state_hash`) and returns
/// the ordered `ConnectorVectorDigest` list that every connector surface (Rust,
/// C ABI, WASM/TypeScript, React, SwiftUI) must match bit-for-bit.
/// The fourteen abstract connector digests (`text-v1` and `replication-v1`). They do not depend
/// on the binary goldens, so the regeneration command computes them through this function.
pub fn abstract_connector_digests() -> Vec<ConnectorVectorDigest> {
    abstract_connector_runs()
        .into_iter()
        .map(|(digest, _)| digest)
        .collect()
}

/// The post-state that a connector digest was computed from (RM4.7 T3b): the snapshot blob of the
/// runtime whose state hash the digest pins, taken at the moment the hash was taken, and the text
/// whose visible text the digest pins (`None` when the state holds no text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorState {
    pub snapshot_blob: Vec<u8>,
    pub visible_text_id: Option<TextId>,
}

/// The fourteen abstract connector digests with the post-state of each, from one run of the vectors.
/// `abstract_connector_digests` is this list without the states.
pub fn abstract_connector_runs() -> Vec<(ConnectorVectorDigest, ConnectorState)> {
    use collab_history::{decode_text_anchor, encode_text_anchor_v1, TEXT_ANCHOR_FORMAT_VERSION};
    use collab_snapshot::Snapshot;
    use collab_types::AnchorAssociation;
    use serde_json::Value;
    use std::collections::BTreeMap;

    const TEXT_VECTORS_JSON: &str =
        include_str!("../../../../tests/conformance/vectors/text-v1-cases.json");
    const REPLICATION_VECTORS_JSON: &str =
        include_str!("../../../../tests/conformance/vectors/replication-v1-cases.json");

    let mut digests = Vec::new();
    let base_actor = actor("00000000000000000000000000000001");

    // 1. Abstract text vectors (`text-v1-cases.json`). The text of a vector is one root text that
    // the first change of its base runtime creates (ADR-0022 decision 2.3, RT1) and fills with the
    // initial text; the identity is read from the creation and is the same for every vector,
    // because every base is a fresh runtime of the same actor.
    let text_root: Value =
        serde_json::from_str(TEXT_VECTORS_JSON).expect("text-v1-cases.json must be valid JSON");
    for case in text_root["cases"].as_array().expect("text cases array") {
        let id = case["id"].as_str().unwrap();
        let initial = case["initial"].as_str().unwrap_or("");
        if id == "unicode-index-conversion" {
            let expected = &case["expected"];
            assert_eq!(
                initial.len(),
                expected["utf8_bytes"].as_u64().unwrap() as usize
            );
            assert_eq!(
                initial.encode_utf16().count(),
                expected["utf16_code_units"].as_u64().unwrap() as usize
            );
            assert_eq!(
                initial.chars().count(),
                expected["unicode_scalars"].as_u64().unwrap() as usize
            );
            let actual = scalar_boundaries(initial);
            let expected_boundaries = expected["scalar_boundaries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| {
                    (
                        item["scalar"].as_u64().unwrap() as usize,
                        item["utf8"].as_u64().unwrap() as usize,
                        item["utf16"].as_u64().unwrap() as usize,
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(actual, expected_boundaries);

            let mut rt = runtime_for_actor(base_actor);
            let (text_id, commit) = create_text_with(&mut rt, initial);
            for &(scalar_idx, _, _) in &expected_boundaries {
                let anchor = rt
                    .anchor_at(text_id, scalar_idx, AnchorAssociation::BeforeConcurrent)
                    .unwrap();
                let blob = encode_text_anchor_v1(&anchor).unwrap();
                let decoded =
                    decode_text_anchor(u64::from(TEXT_ANCHOR_FORMAT_VERSION), &blob).unwrap();
                assert_eq!(rt.resolve_anchor(&decoded).unwrap(), scalar_idx);
            }
            digests.push((
                ConnectorVectorDigest {
                    id: id.to_string(),
                    kind: "text-v1".to_string(),
                    visible_text: rt.visible_text(text_id),
                    state_hash_hex: commit.state_hash.to_hex(),
                },
                ConnectorState {
                    snapshot_blob: rt.current_snapshot().snapshot_blob_bytes().unwrap(),
                    visible_text_id: Some(text_id),
                },
            ));
            continue;
        }

        let mut base = runtime_for_actor(base_actor);
        let (text_id, _) = create_text_with(&mut base, initial);
        if let Some(setup) = case["setup"].as_array() {
            for step in setup {
                if let Some(mark) = step.get("mark") {
                    base.transact(
                        TransactionMetadata::default(),
                        &[Command::SetMark {
                            text_id,
                            start_scalar: mark["start_scalar"].as_u64().unwrap() as usize,
                            end_scalar: mark["end_scalar"].as_u64().unwrap() as usize,
                            key: mark["key"].as_str().unwrap().to_string(),
                            value: CanonicalValue::Bool(mark["value"].as_bool().unwrap()),
                            boundary_mode: match mark["boundary_mode"].as_str().unwrap() {
                                "Fixed" => MarkBoundaryMode::Fixed,
                                "Expanding" => MarkBoundaryMode::Expanding,
                                other => panic!("unsupported boundary mode {other}"),
                            },
                        }],
                    )
                    .unwrap();
                }
            }
        }

        let mut anchor_blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        if let Some(anchors) = case.get("anchors").and_then(Value::as_array) {
            for item in anchors {
                let association = match item["association"].as_str().unwrap() {
                    "BeforeConcurrent" => AnchorAssociation::BeforeConcurrent,
                    "AfterConcurrent" => AnchorAssociation::AfterConcurrent,
                    other => panic!("unsupported anchor association {other}"),
                };
                let anchor = base
                    .anchor_at(
                        text_id,
                        item["scalar_index"].as_u64().unwrap() as usize,
                        association,
                    )
                    .unwrap();
                anchor_blobs.insert(
                    item["name"].as_str().unwrap().to_string(),
                    encode_text_anchor_v1(&anchor).unwrap(),
                );
            }
        }

        let base_snapshot_bytes = base.current_snapshot().snapshot_blob_bytes().unwrap();
        let base_visible = base.visible_text(text_id);

        let branches = case["branches"].as_array().cloned().unwrap_or_default();
        let mut branch_changes = Vec::new();
        for branch in branches {
            let snap = Snapshot::decode_canonical(&base_snapshot_bytes).unwrap();
            let mut branch_rt =
                DocumentRuntime::from_snapshot(snap, actor(branch["actor"].as_str().unwrap()))
                    .unwrap();
            let commands = branch["commands"]
                .as_array()
                .unwrap()
                .iter()
                .map(|cmd| {
                    if let Some(ins) = cmd.get("insert") {
                        Command::InsertText {
                            text_id,
                            scalar_index: ins["scalar_index"].as_u64().unwrap() as usize,
                            text: ins["text"].as_str().unwrap().to_string(),
                        }
                    } else if let Some(del) = cmd.get("delete") {
                        Command::DeleteText {
                            text_id,
                            start_scalar: del["start_scalar"].as_u64().unwrap() as usize,
                            end_scalar: del["end_scalar"].as_u64().unwrap() as usize,
                        }
                    } else {
                        panic!("unknown branch command {cmd}");
                    }
                })
                .collect::<Vec<_>>();
            let commit = branch_rt
                .transact(TransactionMetadata::default(), &commands)
                .unwrap();
            branch_changes.push(commit.outbound_change);
        }

        let deliveries: Vec<Vec<usize>> = match case.get("deliveries") {
            Some(Value::String(s)) if s == "all_permutations" => {
                connector_permutations((0..branch_changes.len()).collect())
            }
            Some(Value::Array(arr)) => arr
                .iter()
                .map(|d| {
                    d.as_array()
                        .unwrap()
                        .iter()
                        .map(|i| i.as_u64().unwrap() as usize)
                        .collect()
                })
                .collect(),
            _ => vec![(0..branch_changes.len()).collect()],
        };

        let mut canonical_hash: Option<String> = None;
        let mut canonical_visible: Option<String> = None;
        let mut canonical_blob: Option<Vec<u8>> = None;
        for delivery in deliveries {
            let snap = Snapshot::decode_canonical(&base_snapshot_bytes).unwrap();
            let mut replica = DocumentRuntime::from_snapshot(snap, base_actor).unwrap();
            let mut projection = base_visible.clone();
            let mut accepted_count = 0usize;
            for index in delivery {
                let applied = replica.apply_change(&branch_changes[index]).unwrap();
                accepted_count += applied.accepted_changes;
                projection = connector_apply_text_patches(projection, &applied.patches);
                assert_eq!(
                    projection,
                    replica.visible_text(text_id),
                    "case {id} patch projection diverged"
                );
            }
            let expected = &case["expected"];
            let visible = replica.visible_text(text_id);
            if let Some(exp_text) = expected.get("visible_text").and_then(Value::as_str) {
                assert_eq!(visible, exp_text, "case {id}");
            }
            if let Some(forbidden) = expected
                .get("forbidden_substrings")
                .and_then(Value::as_array)
            {
                for item in forbidden {
                    assert!(!visible.contains(item.as_str().unwrap()), "case {id}");
                }
            }
            if let Some(contiguous) = expected.get("contiguous_runs").and_then(Value::as_array) {
                for item in contiguous {
                    assert!(visible.contains(item.as_str().unwrap()), "case {id}");
                }
            }
            if let Some(indexes) = expected
                .get("resolved_scalar_indexes")
                .and_then(Value::as_object)
            {
                for (name, val) in indexes {
                    let blob = anchor_blobs.get(name).unwrap();
                    let decoded =
                        decode_text_anchor(u64::from(TEXT_ANCHOR_FORMAT_VERSION), blob).unwrap();
                    assert_eq!(
                        replica.resolve_anchor(&decoded).unwrap(),
                        val.as_u64().unwrap() as usize,
                        "case {id} anchor {name}"
                    );
                }
            }
            if let Some(applied) = expected.get("change_applied_count").and_then(Value::as_u64) {
                assert_eq!(accepted_count, applied as usize, "case {id}");
            }
            let hash_hex = replica.state_hash().unwrap().to_hex();
            if let Some(prev) = &canonical_hash {
                assert_eq!(prev, &hash_hex, "case {id} diverged across delivery order");
            } else {
                canonical_hash = Some(hash_hex);
                canonical_visible = Some(visible);
                canonical_blob = Some(replica.current_snapshot().snapshot_blob_bytes().unwrap());
            }
        }
        digests.push((
            ConnectorVectorDigest {
                id: id.to_string(),
                kind: "text-v1".to_string(),
                visible_text: canonical_visible.unwrap(),
                state_hash_hex: canonical_hash.unwrap(),
            },
            ConnectorState {
                snapshot_blob: canonical_blob.unwrap(),
                visible_text_id: Some(text_id),
            },
        ));
    }

    // 2. Abstract replication vectors (`replication-v1-cases.json`). The first change of an author
    // creates the root text that it fills (ADR-0022 decision 2.3, RT1). The three-change vectors
    // keep their one shared text: a base document creates it, and each author restores that
    // snapshot, so the three changes stay concurrent edits of the same text.
    let rep_root: Value = serde_json::from_str(REPLICATION_VECTORS_JSON)
        .expect("replication-v1-cases.json must be valid JSON");
    let observer_actor = actor("00000000000000000000000000000009");
    for case in rep_root["cases"].as_array().expect("replication cases") {
        let id = case["id"].as_str().unwrap();
        match id {
            "child-before-parent" => {
                let mut author = runtime_for_actor(base_actor);
                let (text_id, a1) = create_text_with(&mut author, "a1");
                let a2 = author
                    .transact(
                        TransactionMetadata::default(),
                        &[Command::InsertText {
                            text_id,
                            scalar_index: 2,
                            text: "a2".into(),
                        }],
                    )
                    .unwrap();
                let mut replica = runtime_for_actor(observer_actor);
                let first = replica.apply_change(&a2.outbound_change).unwrap();
                assert_eq!(first.accepted_changes, 0);
                assert_eq!(first.pending_changes, 1);
                assert!(first.patches.is_empty());
                assert_eq!(replica.visible_text(text_id), "");
                let second = replica.apply_change(&a1.outbound_change).unwrap();
                assert_eq!(second.accepted_changes, 2);
                assert_eq!(second.pending_changes, 0);
                assert_eq!(replica.visible_text(text_id), "a1a2");
                assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
                digests.push((
                    ConnectorVectorDigest {
                        id: id.to_string(),
                        kind: "replication-v1".to_string(),
                        visible_text: replica.visible_text(text_id),
                        state_hash_hex: replica.state_hash().unwrap().to_hex(),
                    },
                    ConnectorState {
                        snapshot_blob: replica.current_snapshot().snapshot_blob_bytes().unwrap(),
                        visible_text_id: Some(text_id),
                    },
                ));
            }
            "duplicate-change" => {
                let mut author = runtime_for_actor(base_actor);
                let (text_id, a1) = create_text_with(&mut author, "a1");
                let mut replica = runtime_for_actor(observer_actor);
                let first = replica.apply_change(&a1.outbound_change).unwrap();
                assert_eq!(first.accepted_changes, 1);
                assert_eq!(first.pending_changes, 0);
                for _ in 0..2 {
                    let dup = replica.apply_change(&a1.outbound_change).unwrap();
                    assert_eq!(dup.accepted_changes, 0);
                    assert_eq!(dup.pending_changes, 0);
                    assert!(dup.patches.is_empty());
                }
                assert_eq!(replica.visible_text(text_id), "a1");
                assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
                digests.push((
                    ConnectorVectorDigest {
                        id: id.to_string(),
                        kind: "replication-v1".to_string(),
                        visible_text: replica.visible_text(text_id),
                        state_hash_hex: replica.state_hash().unwrap().to_hex(),
                    },
                    ConnectorState {
                        snapshot_blob: replica.current_snapshot().snapshot_blob_bytes().unwrap(),
                        visible_text_id: Some(text_id),
                    },
                ));
            }
            "actor-fork-deterministic-winner" => {
                // Two replicas of one actor create the same root text (the identity derives from
                // the actor and the sequence) and fill it differently: a fork at one clock.
                let mut author_a = runtime_for_actor(base_actor);
                let mut author_b = runtime_for_actor(base_actor);
                let (text_id, fork_a) = create_text_with(&mut author_a, "fork-alpha");
                let (fork_text, fork_b) = create_text_with(&mut author_b, "fork-beta");
                assert_eq!(text_id, fork_text);
                let (low_bytes, high_bytes, low_text) = if fork_a.change_id < fork_b.change_id {
                    (fork_a.outbound_change, fork_b.outbound_change, "fork-alpha")
                } else {
                    (fork_b.outbound_change, fork_a.outbound_change, "fork-beta")
                };
                let mut r1 = runtime_for_actor(observer_actor);
                r1.apply_change(&low_bytes).unwrap();
                r1.apply_change(&high_bytes).unwrap();
                let mut r2 = runtime_for_actor(observer_actor);
                r2.apply_change(&high_bytes).unwrap();
                r2.apply_change(&low_bytes).unwrap();
                assert_eq!(r1.visible_text(text_id), low_text);
                assert_eq!(r2.visible_text(text_id), low_text);
                assert_eq!(r1.state_hash().unwrap(), r2.state_hash().unwrap());
                digests.push((
                    ConnectorVectorDigest {
                        id: id.to_string(),
                        kind: "replication-v1".to_string(),
                        visible_text: r1.visible_text(text_id),
                        state_hash_hex: r1.state_hash().unwrap().to_hex(),
                    },
                    ConnectorState {
                        snapshot_blob: r1.current_snapshot().snapshot_blob_bytes().unwrap(),
                        visible_text_id: Some(text_id),
                    },
                ));
            }
            "three-concurrent-change-permutations" | "merge-barrier-collapses-frontier" => {
                // The shared text exists before the three concurrent changes: a base runtime
                // creates it, and each author restores the base snapshot.
                let mut base = runtime_for_actor(base_actor);
                let (text_id, _) = create_text_with(&mut base, "");
                let base_snapshot = base.current_snapshot().snapshot_blob_bytes().unwrap();
                let restore = |actor_id: ActorId| {
                    DocumentRuntime::from_snapshot(
                        Snapshot::decode_canonical(&base_snapshot).unwrap(),
                        actor_id,
                    )
                    .unwrap()
                };
                let insert_first = |runtime: &mut DocumentRuntime, text: &str| {
                    runtime
                        .transact(
                            TransactionMetadata::default(),
                            &[Command::InsertText {
                                text_id,
                                scalar_index: 0,
                                text: text.into(),
                            }],
                        )
                        .unwrap()
                        .outbound_change
                };
                let changes = [
                    insert_first(
                        &mut restore(actor("00000000000000000000000000000001")),
                        "a1",
                    ),
                    insert_first(
                        &mut restore(actor("00000000000000000000000000000002")),
                        "b1",
                    ),
                    insert_first(
                        &mut restore(actor("00000000000000000000000000000003")),
                        "c1",
                    ),
                ];
                if id == "three-concurrent-change-permutations" {
                    let mut expected_hash: Option<String> = None;
                    let mut expected_blob: Option<Vec<u8>> = None;
                    for order in connector_permutations(vec![0, 1, 2]) {
                        let mut replica = restore(observer_actor);
                        let mut proj = String::new();
                        for idx in order {
                            let applied = replica.apply_change(&changes[idx]).unwrap();
                            proj = connector_apply_text_patches(proj, &applied.patches);
                        }
                        assert_eq!(proj, "a1b1c1");
                        assert_eq!(replica.visible_text(text_id), "a1b1c1");
                        let h = replica.state_hash().unwrap().to_hex();
                        if let Some(prev) = &expected_hash {
                            assert_eq!(prev, &h);
                        } else {
                            expected_hash = Some(h);
                            expected_blob =
                                Some(replica.current_snapshot().snapshot_blob_bytes().unwrap());
                        }
                    }
                    digests.push((
                        ConnectorVectorDigest {
                            id: id.to_string(),
                            kind: "replication-v1".to_string(),
                            visible_text: "a1b1c1".to_string(),
                            state_hash_hex: expected_hash.unwrap(),
                        },
                        ConnectorState {
                            snapshot_blob: expected_blob.unwrap(),
                            visible_text_id: Some(text_id),
                        },
                    ));
                } else {
                    let mut barrier_rt = restore(actor("00000000000000000000000000000004"));
                    for ch in &changes {
                        barrier_rt.apply_change(ch).unwrap();
                    }
                    let barrier = barrier_rt
                        .transact(
                            TransactionMetadata::default(),
                            &[Command::InsertText {
                                text_id,
                                scalar_index: 6,
                                text: "!".into(),
                            }],
                        )
                        .unwrap();
                    let mut expected_hash: Option<String> = None;
                    let mut expected_blob: Option<Vec<u8>> = None;
                    for order in connector_permutations(vec![0, 1, 2]) {
                        let mut replica = restore(observer_actor);
                        for idx in order {
                            replica.apply_change(&changes[idx]).unwrap();
                        }
                        replica.apply_change(&barrier.outbound_change).unwrap();
                        assert_eq!(replica.visible_text(text_id), "a1b1c1!");
                        let h = replica.state_hash().unwrap().to_hex();
                        assert_eq!(h, barrier.state_hash.to_hex());
                        expected_hash = Some(h);
                        expected_blob =
                            Some(replica.current_snapshot().snapshot_blob_bytes().unwrap());
                    }
                    digests.push((
                        ConnectorVectorDigest {
                            id: id.to_string(),
                            kind: "replication-v1".to_string(),
                            visible_text: "a1b1c1!".to_string(),
                            state_hash_hex: expected_hash.unwrap(),
                        },
                        ConnectorState {
                            snapshot_blob: expected_blob.unwrap(),
                            visible_text_id: Some(text_id),
                        },
                    ));
                }
            }
            other => panic!("unknown replication vector id {other}"),
        }
    }

    digests
}

pub fn run_connector_conformance_suite() -> Vec<ConnectorVectorDigest> {
    use collab_snapshot::Snapshot;
    use collab_types::{AnchorAssociation, ChangeId, Patch};
    let mut digests = abstract_connector_digests();
    let base_actor = actor("00000000000000000000000000000001");
    // 3. Binary goldens (`binary-v1-goldens.json`)
    let empty_rt = runtime_for_actor(base_actor);
    let tx_golden = transaction_lifecycle_golden("multi-command-with-failed-step-and-abort-v1");
    assert_eq!(
        empty_rt.state_hash().unwrap().to_hex(),
        tx_golden.initial_kernel_state_hash
    );
    let empty = snapshot_golden("empty");
    let empty_snap = Snapshot::decode_canonical(&empty.snapshot_blob_bytes).unwrap();
    assert_eq!(
        empty_snap.state_hash().unwrap().to_hex(),
        empty.kernel_state_hash
    );
    assert_eq!(
        empty_rt.state_hash().unwrap().to_hex(),
        empty.kernel_state_hash
    );
    digests.push(ConnectorVectorDigest {
        id: "empty-runtime".to_string(),
        kind: "binary-v1-snapshot".to_string(),
        visible_text: String::new(),
        state_hash_hex: empty_rt.state_hash().unwrap().to_hex(),
    });

    let populated = snapshot_golden("populated");
    let populated_snap = Snapshot::decode_canonical(&populated.snapshot_blob_bytes).unwrap();
    assert_eq!(
        populated_snap.state_hash().unwrap().to_hex(),
        populated.kernel_state_hash
    );

    let pop_rt = build_populated_golden_document();
    assert_eq!(
        pop_rt.state_hash().unwrap().to_hex(),
        populated.kernel_state_hash
    );
    let pop_text_id = populated_text_id(&pop_rt);
    digests.push(ConnectorVectorDigest {
        id: "populated-authoring".to_string(),
        kind: "binary-v1-snapshot".to_string(),
        visible_text: pop_rt.visible_text(pop_text_id),
        state_hash_hex: pop_rt.state_hash().unwrap().to_hex(),
    });

    let cmd_suite = command_vectors_golden();
    for case in &cmd_suite.cases {
        let snap = Snapshot::decode_canonical(&cmd_suite.base_snapshot_blob_bytes).unwrap();
        let mut rt = DocumentRuntime::from_snapshot(snap, actor(&cmd_suite.actor_id)).unwrap();
        assert_eq!(
            populated_text_id(&rt),
            TextId::from_hex(&cmd_suite.text_id).unwrap(),
            "the command vectors name the root text of their base"
        );
        let cmd = command_for_golden_id(&case.id, &rt);
        let res = transact_vectors(&mut rt, TransactionMetadata::default(), &[cmd]).unwrap();
        assert_eq!(res.change_id.to_hex(), case.change_id);
        assert_eq!(res.outbound_change, case.outbound_change_bytes);
        assert_eq!(res.state_hash.to_hex(), case.post_kernel_state_hash);
        assert_eq!(
            Patch::encode_list_v1(&res.patches).unwrap(),
            case.patches_bytes
        );
        digests.push(ConnectorVectorDigest {
            id: case.id.clone(),
            kind: "binary-v1-command".to_string(),
            visible_text: rt.visible_text(TextId::from_hex(&cmd_suite.text_id).unwrap()),
            state_hash_hex: res.state_hash.to_hex(),
        });
    }

    let tx_golden = transaction_lifecycle_golden("multi-command-with-failed-step-and-abort-v1");
    let mut tx_rt = runtime_for_actor(actor(&tx_golden.actor_id));
    assert_eq!(
        tx_rt.state_hash().unwrap().to_hex(),
        tx_golden.initial_kernel_state_hash
    );
    let tx = tx_rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let mut tx_placer = collab_runtime::sugar::BlockPlacer::new(&tx_rt).unwrap();
    // Step 0 creates the root text (ADR-0022 decision 2.3) and reports its identity; the vector
    // pins that identity, and the steps below name it.
    let created = tx_rt.execute(tx, Command::CreateRootText).unwrap();
    let tx_text_id = match created.created.as_slice() {
        [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text creation reports one root text, got {other:?}"),
    };
    assert_eq!(tx_text_id, TextId::from_hex(&tx_golden.text_id).unwrap());
    assert!(created.patches.is_empty());
    let step1 = execute_vector(
        &mut tx_rt,
        tx,
        &mut tx_placer,
        &VectorCommand::TextBlock {
            kind: TextBlockKind::Heading { level: 1 },
            block_index: 0,
        },
    )
    .unwrap();
    assert_eq!(
        Patch::encode_list_v1(&step1.patches).unwrap(),
        tx_golden.step_1_patches_bytes
    );
    let step2 = tx_rt
        .execute(
            tx,
            Command::InsertText {
                text_id: tx_text_id,
                scalar_index: 0,
                text: "Hi🌍!".into(),
            },
        )
        .unwrap();
    assert_eq!(
        Patch::encode_list_v1(&step2.patches).unwrap(),
        tx_golden.step_2_patches_bytes
    );
    let step3_err = tx_rt
        .execute(
            tx,
            Command::DeleteText {
                text_id: tx_text_id,
                start_scalar: 2,
                end_scalar: 99,
            },
        )
        .unwrap_err();
    assert_eq!(step3_err, collab_types::CollabError::InvalidRange);
    let step4 = tx_rt
        .execute(
            tx,
            Command::SetMark {
                text_id: tx_text_id,
                start_scalar: 0,
                end_scalar: 3,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        )
        .unwrap();
    assert_eq!(
        Patch::encode_list_v1(&step4.patches).unwrap(),
        tx_golden.step_4_patches_bytes
    );
    assert_eq!(
        tx_rt.state_hash().unwrap().to_hex(),
        tx_golden.initial_kernel_state_hash
    );
    let committed = tx_rt.commit(tx).unwrap();
    assert_eq!(committed.change_id.to_hex(), tx_golden.committed_change_id);
    assert_eq!(
        committed.outbound_change,
        tx_golden.committed_outbound_change_bytes
    );
    assert_eq!(
        Patch::encode_list_v1(&committed.patches).unwrap(),
        tx_golden.committed_patches_bytes
    );
    assert_eq!(
        committed.state_hash.to_hex(),
        tx_golden.post_commit_kernel_state_hash
    );
    assert_eq!(
        tx_rt.visible_text(tx_text_id),
        tx_golden.post_commit_visible_text
    );
    let failed = tx_rt.transact(
        TransactionMetadata::default(),
        &[
            Command::InsertText {
                text_id: tx_text_id,
                scalar_index: 4,
                text: " NO".into(),
            },
            Command::DeleteText {
                text_id: tx_text_id,
                start_scalar: 0,
                end_scalar: 99,
            },
        ],
    );
    assert_eq!(failed.unwrap_err(), collab_types::CollabError::InvalidRange);
    assert_eq!(
        tx_rt.state_hash().unwrap().to_hex(),
        tx_golden.post_commit_kernel_state_hash
    );
    let followup = tx_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: tx_text_id,
                scalar_index: 4,
                text: "?".into(),
            }],
        )
        .unwrap();
    assert_eq!(followup.change_id.to_hex(), tx_golden.followup_change_id);
    assert_eq!(
        followup.outbound_change,
        tx_golden.followup_outbound_change_bytes
    );
    assert_eq!(
        Patch::encode_list_v1(&followup.patches).unwrap(),
        tx_golden.followup_patches_bytes
    );
    assert_eq!(
        followup.state_hash.to_hex(),
        tx_golden.post_followup_kernel_state_hash
    );
    let tx_visible = tx_rt.visible_text(tx_text_id);
    assert_eq!(tx_visible, tx_golden.post_followup_visible_text);
    let tx_state_hash = tx_rt.state_hash().unwrap().to_hex();
    assert_eq!(tx_state_hash, tx_golden.post_followup_kernel_state_hash);
    digests.push(ConnectorVectorDigest {
        id: tx_golden.id.clone(),
        kind: "binary-v1-transaction".to_string(),
        visible_text: tx_visible,
        state_hash_hex: tx_state_hash,
    });

    let anchor_golden = anchor_vector_golden("text-anchor-v1-concurrent-edits");
    let a_text_id = TextId::from_hex(&anchor_golden.text_id).unwrap();
    let mut a1 = runtime_for_actor(actor(&anchor_golden.actor_1_id));
    // The base change creates the root text and fills it (ADR-0022 decision 2.3, rule I4): the
    // vector pins the identity that the creation derives.
    let a_base = a1
        .transact(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id: a_text_id,
                    scalar_index: 0,
                    text: "ab👋cd".into(),
                },
            ],
        )
        .unwrap();
    assert_eq!(
        a_base.created,
        vec![collab_types::CreatedIdentity::RootText(a_text_id)]
    );
    assert_eq!(a_base.change_id.to_hex(), anchor_golden.base_change_id);
    assert_eq!(a_base.outbound_change, anchor_golden.base_change_bytes);
    assert_eq!(
        a_base.state_hash.to_hex(),
        anchor_golden.base_kernel_state_hash
    );
    let start_anchor = a1
        .anchor_at(a_text_id, 0, AnchorAssociation::AfterConcurrent)
        .unwrap();
    let gap_before_anchor = a1
        .anchor_at(a_text_id, 3, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    let gap_after_anchor = a1
        .anchor_at(a_text_id, 3, AnchorAssociation::AfterConcurrent)
        .unwrap();
    let end_anchor = a1
        .anchor_at(a_text_id, 5, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    assert_eq!(
        collab_history::encode_text_anchor_v1(&start_anchor).unwrap(),
        anchor_golden.start_anchor_bytes
    );
    assert_eq!(
        collab_history::encode_text_anchor_v1(&gap_before_anchor).unwrap(),
        anchor_golden.gap_before_anchor_bytes
    );
    assert_eq!(
        collab_history::encode_text_anchor_v1(&gap_after_anchor).unwrap(),
        anchor_golden.gap_after_anchor_bytes
    );
    assert_eq!(
        collab_history::encode_text_anchor_v1(&end_anchor).unwrap(),
        anchor_golden.end_anchor_bytes
    );
    let anchors = [
        start_anchor,
        gap_before_anchor,
        gap_after_anchor,
        end_anchor,
    ];
    assert_eq!(
        anchors.map(|ref a| a1.resolve_anchor(a).unwrap()),
        anchor_golden.initial_resolved
    );
    let ins_apply = a1
        .apply_change(&anchor_golden.concurrent_insert_change_bytes)
        .unwrap();
    assert_eq!(
        Patch::encode_list_v1(&ins_apply.patches).unwrap(),
        anchor_golden.concurrent_insert_apply_patches_bytes
    );
    assert_eq!(
        ins_apply.state_hash.to_hex(),
        anchor_golden.post_insert_kernel_state_hash
    );
    assert_eq!(
        a1.visible_text(a_text_id),
        anchor_golden.post_insert_visible_text
    );
    assert_eq!(
        anchors.map(|ref a| a1.resolve_anchor(a).unwrap()),
        anchor_golden.post_insert_resolved
    );
    let del_apply = a1
        .apply_change(&anchor_golden.concurrent_delete_change_bytes)
        .unwrap();
    assert_eq!(
        Patch::encode_list_v1(&del_apply.patches).unwrap(),
        anchor_golden.concurrent_delete_apply_patches_bytes
    );
    let a_visible = a1.visible_text(a_text_id);
    assert_eq!(a_visible, anchor_golden.post_delete_visible_text);
    let a_state_hash = a1.state_hash().unwrap().to_hex();
    assert_eq!(a_state_hash, anchor_golden.post_delete_kernel_state_hash);
    assert_eq!(
        anchors.map(|ref a| a1.resolve_anchor(a).unwrap()),
        anchor_golden.post_delete_resolved
    );
    digests.push(ConnectorVectorDigest {
        id: anchor_golden.id.clone(),
        kind: "binary-v1-anchor".to_string(),
        visible_text: a_visible,
        state_hash_hex: a_state_hash,
    });

    let undo_golden = undo_vector_golden("selective-insertion-undo-and-rejections-v1");
    let u_text_id = TextId::from_hex(&undo_golden.text_id).unwrap();
    let mut u_rt = runtime_for_actor(actor(&undo_golden.actor_id));
    let u1 = u_rt
        .transact(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id: u_text_id,
                    scalar_index: 0,
                    text: "Hello ".into(),
                },
            ],
        )
        .unwrap();
    assert_eq!(
        u1.created,
        vec![collab_types::CreatedIdentity::RootText(u_text_id)]
    );
    assert_eq!(u1.change_id.to_hex(), undo_golden.setup_insert.change_id);
    let u2 = u_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: u_text_id,
                scalar_index: 6,
                text: "brave ".into(),
            }],
        )
        .unwrap();
    assert_eq!(u2.change_id.to_hex(), undo_golden.target_insert.change_id);
    let u3 = u_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: u_text_id,
                scalar_index: 12,
                text: "world".into(),
            }],
        )
        .unwrap();
    assert_eq!(u3.change_id.to_hex(), undo_golden.later_insert.change_id);
    let u_cid = ChangeId::from_hex(&undo_golden.undo_target_change_id).unwrap();
    let undo_res = u_rt
        .undo_change(u_cid, TransactionMetadata::default())
        .unwrap();
    assert_eq!(undo_res.change_id.to_hex(), undo_golden.undo_change_id);
    assert_eq!(
        undo_res.outbound_change,
        undo_golden.undo_outbound_change_bytes
    );
    assert_eq!(
        Patch::encode_list_v1(&undo_res.patches).unwrap(),
        undo_golden.undo_patches_bytes
    );
    assert_eq!(
        undo_res.state_hash.to_hex(),
        undo_golden.undo_post_kernel_state_hash
    );
    let u_visible = u_rt.visible_text(u_text_id);
    assert_eq!(u_visible, undo_golden.undo_post_visible_text);
    let u_del = u_rt
        .transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id: u_text_id,
                start_scalar: 5,
                end_scalar: 11,
            }],
        )
        .unwrap();
    assert_eq!(
        u_del.change_id.to_hex(),
        undo_golden.unsupported_delete_target.change_id
    );
    let undo_del_err = u_rt
        .undo_change(u_del.change_id, TransactionMetadata::default())
        .unwrap_err();
    assert!(matches!(
        undo_del_err,
        collab_types::CollabError::UnsupportedUndo(_)
    ));
    let u_state_hash = u_rt.state_hash().unwrap().to_hex();
    assert_eq!(
        u_state_hash,
        undo_golden.unsupported_delete_target.post_kernel_state_hash
    );
    // RM4.7 review fix, X7: the digest pins one state, the state after the later delete, so the visible
    // text is sampled there too (the text after the undo was asserted against the vector above).
    digests.push(ConnectorVectorDigest {
        id: undo_golden.id.clone(),
        kind: "binary-v1-undo".to_string(),
        visible_text: u_rt.visible_text(u_text_id),
        state_hash_hex: u_state_hash,
    });

    digests
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_codec::{decode_canonical, encode, CborValue};
    use collab_history::{
        change_set_hash_for_ids, decode_text_anchor, encode_text_anchor_v1, reference_replay_order,
        ChangeBody, ChangeBodyInit, ChangeGraph, ChangeRecord, ValidatedChange, Version,
    };
    use collab_snapshot::Snapshot;
    use collab_text::{CausalContext, ProductionTextState};
    use collab_types::{
        ActorId, AnchorAssociation, ArtifactKind, AtomRef, CanonicalValue, ChangeId,
        ChangeMetadata, ChartPoint, ChartProjection, CollabError, Command, ComponentId,
        DatasetCellValue, DatasetField, DatasetFieldType, MarkBoundaryMode, Operation, OperationId,
        Patch, Result, RuntimeConfig, TableProjection, TableProjectionRow, TextAnchor, TextId,
        TransactionId, TransactionMetadata, CHANGE_BODY_OPERATION_TAGS,
    };
    use collab_ws::{WireFrame, WIRE_PROTOCOL_FRAME_TAGS};
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet, VecDeque};

    const REPLICATION_VECTORS: &str =
        include_str!("../../../../tests/conformance/vectors/replication-v1-cases.json");
    const TEXT_VECTORS: &str =
        include_str!("../../../../tests/conformance/vectors/text-v1-cases.json");
    const CONTRACT_VECTORS: &str =
        include_str!("../../../../tests/conformance/vectors/contract-goldens.json");
    const CONTRACT_REJECTIONS: &str =
        include_str!("../../../../tests/conformance/vectors/contract-rejections.json");
    const CONTRACT_REGISTRY: &str = include_str!("../../../../schemas/contract-versions.json");
    const CONTRACT_CDDL: &str = include_str!("../../../../schemas/wire-protocol.cddl");
    const KERNEL_V4_GOLDENS: &str =
        include_str!("../../../../tests/conformance/vectors/block-kernel-v4-goldens.json");
    const SNAPSHOT_REJECTIONS: &str =
        include_str!("../../../../tests/conformance/vectors/snapshot-rejections.json");

    #[test]
    fn r0_authoring_profile_matches_independent_literal_vectors() {
        let vectors: Value = serde_json::from_str(include_str!(
            "../../../../tests/conformance/vectors/authoring-profile-v1-goldens.json"
        ))
        .unwrap();
        for case in vectors["transaction_ids"].as_array().unwrap() {
            let actor_id = ActorId::from_hex(case["actor_id"].as_str().unwrap()).unwrap();
            let id = collab_history::transaction_id_for_actor(
                actor_id,
                case["sequence"].as_u64().unwrap(),
            );
            assert_eq!(id.to_hex(), case["transaction_id"].as_str().unwrap());
        }
        for case in vectors["undo_metadata"].as_array().unwrap() {
            let mut runtime = runtime_for_actor(ActorId::from_bytes([1; 16]));
            // The text of the change under test is a root text that an earlier change created.
            let (text_id, _) = create_text_with(&mut runtime, "");
            let result = runtime
                .transact(
                    TransactionMetadata {
                        undoable: case["requested"].as_bool().unwrap(),
                        ..Default::default()
                    },
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "a".into(),
                    }],
                )
                .unwrap();
            let CborValue::Array(body) = decode_canonical(&result.outbound_change).unwrap() else {
                panic!("change array")
            };
            let CborValue::Map(metadata) = &body[7] else {
                panic!("metadata map")
            };
            let (_, extension) = metadata
                .iter()
                .find(|(key, _)| key == &CborValue::Int(255))
                .unwrap();
            assert_eq!(
                encode(extension).unwrap(),
                hex_to_bytes(case["extension_cbor_hex"].as_str().unwrap())
            );
            assert_eq!(
                runtime.undo_status(result.change_id).requested,
                case["requested"].as_bool()
            );
        }
    }

    #[test]
    fn contract_registry_matches_implementation_and_hash_domains() {
        let registry: Value = serde_json::from_str(CONTRACT_REGISTRY).unwrap();
        assert_eq!(registry["schema_version"], 2);
        // The set of top-level keys is the contract; the file's own key order is not.
        let mut top_level_keys: Vec<&String> = registry.as_object().unwrap().keys().collect();
        top_level_keys.sort();
        assert_eq!(
            top_level_keys,
            [
                "artifacts",
                "capabilities",
                "hash_domains",
                "schema_version",
                "supporting_profiles"
            ]
        );
        let artifacts = registry["artifacts"].as_object().unwrap();
        assert_eq!(artifacts.len(), 7);

        // ADR-0021: every artifact has exactly one current version, which is
        // both the write version and the whole read set.
        let (change_body, canonical_state, snapshot_blob) = collab_ws::EXECUTABLE_ARTIFACT_TUPLE;
        assert_eq!(change_body, collab_types::CHANGE_FORMAT_VERSION);
        assert_eq!(canonical_state, collab_snapshot::CANONICAL_STATE_EPOCH);
        assert_eq!(snapshot_blob, collab_snapshot::SNAPSHOT_FORMAT_VERSION);
        let expected_artifacts = [
            (
                "change-body",
                serde_json::json!(change_body),
                "u16",
                "supported",
                "internal-pre-stable-durable",
                Value::String("wire-protocol.cddl#change-body".into()),
            ),
            (
                "canonical-state",
                serde_json::json!(canonical_state),
                "u16-epoch",
                "supported",
                "internal-pre-stable",
                Value::String("wire-protocol.cddl#canonical-state".into()),
            ),
            (
                "snapshot-blob",
                serde_json::json!(snapshot_blob),
                "u16",
                "supported",
                "internal-pre-stable",
                Value::String("wire-protocol.cddl#snapshot".into()),
            ),
            (
                "sync-protocol-frame",
                serde_json::json!(collab_ws::WIRE_PROTOCOL_VERSION),
                "u16",
                "supported",
                "preview",
                Value::String("wire-protocol.cddl#frame".into()),
            ),
            (
                "patch-list",
                serde_json::json!(1),
                "u16",
                "supported",
                "boundary-format",
                Value::String("wire-protocol.cddl#patch-list".into()),
            ),
            (
                "text-anchor",
                serde_json::json!(collab_history::TEXT_ANCHOR_FORMAT_VERSION),
                "u16",
                "supported",
                "embedded-and-standalone",
                Value::String("wire-protocol.cddl#text-anchor".into()),
            ),
            (
                "native-abi",
                serde_json::json!({"major": 1, "minor": 3}),
                "u16-major-minor",
                "accepted",
                "stable",
                Value::String("schemas/native-abi-v1.json".into()),
            ),
        ];
        for (name, write, version_type, lifecycle, exposure, schema) in expected_artifacts {
            let artifact = &artifacts[name];
            assert_eq!(artifact["version_type"], version_type, "artifact {name}");
            assert_eq!(artifact["write"], write, "artifact {name} write");
            // ADR-0021 / ADR-0019 Amendment 1: one current version per artifact. The native ABI is
            // additive within its major version: native-abi 1.3 still serves hosts built against
            // 1.0, 1.1, and 1.2 (`arca_abi_check_version(1, 0..=3)`), so its read set lists every
            // accepted minor.
            let expected_read = if name == "native-abi" {
                serde_json::json!([
                    {"major": 1, "minor": 0},
                    {"major": 1, "minor": 1},
                    {"major": 1, "minor": 2},
                    {"major": 1, "minor": 3}
                ])
            } else {
                serde_json::json!([write.clone()])
            };
            assert_eq!(artifact["read"], expected_read, "artifact {name} read set");
            let versions = artifact["versions"].as_object().unwrap();
            assert_eq!(versions.len(), 1, "artifact {name} keeps one version");
            let key = match &write {
                Value::Object(abi) => format!("{}.{}", abi["major"], abi["minor"]),
                other => other.to_string(),
            };
            let version = &versions[&key];
            assert_eq!(version["lifecycle"], lifecycle, "artifact {name}");
            assert_eq!(version["exposure"], exposure, "artifact {name}");
            assert_eq!(version["schema"], schema, "artifact {name}");
            assert!(
                version["closed_world"].as_bool().unwrap(),
                "artifact {name}"
            );
            for capability in version["capabilities"].as_array().unwrap() {
                let capability = capability.as_str().unwrap();
                let registered = &registry["capabilities"][capability];
                assert!(
                    registered["meaning"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty()),
                    "capability {capability} of {name}"
                );
                assert_eq!(
                    registered["artifact"],
                    format!("{name}@{key}"),
                    "capability {capability} of {name}"
                );
            }
        }
        assert_eq!(
            artifacts["patch-list"]["versions"]["1"]["authority"],
            "adrs/0022-generic-component-contract.md"
        );
        assert!(artifacts["patch-list"]["versions"]["1"]["encoding"]
            .as_str()
            .unwrap()
            .contains("[kind, payload]"));

        let frame = &artifacts["sync-protocol-frame"]["versions"]["4"];
        assert_eq!(
            frame["executable_tuple"],
            serde_json::json!({
                "change-body": change_body,
                "canonical-state": canonical_state,
                "snapshot-blob": snapshot_blob
            })
        );
        // ADR-0022 decision 7 (H1 to H5) replaces the epoch-era registry identity flag.
        assert_eq!(frame["requires_official_registry_sha256"], true);
        assert_eq!(frame["requires_state_profiles"], true);
        assert_eq!(frame["negotiates_artifact_versions"], true);
        assert_eq!(
            json_u64_array(&frame["frame_tags"]),
            WIRE_PROTOCOL_FRAME_TAGS
        );
        let change = &artifacts["change-body"]["versions"]["2"];
        assert_eq!(
            json_u64_array(&change["operation_tags"]),
            CHANGE_BODY_OPERATION_TAGS
        );
        assert_eq!(
            change["numeric_constraints"],
            serde_json::json!({
                "signed-i64": {"minimum": "-9223372036854775808", "maximum": "9223372036854775807"},
                "unsigned-u32": {"minimum": "0", "maximum": "4294967295"},
                "positive-u64": {"minimum": "1", "maximum": "18446744073709551615"}
            })
        );
        assert_eq!(
            artifacts["snapshot-blob"]["versions"]["4"]["contains"],
            serde_json::json!(["canonical-state@4", "text-anchor@1", "component-envelope@1"])
        );

        let abi_v1 = &artifacts["native-abi"]["versions"]["1.3"];
        assert_eq!(
            abi_v1["header"],
            "runtime/crates/collab-ffi/include/arcanine_ffi.h"
        );
        assert_eq!(abi_v1["authority"], "adrs/0019-native-c-abi-v1-contract.md");
        assert!(abi_v1["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cap| cap == "projection-revisions-v1"));
        assert!(abi_v1["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cap| cap == "session-undo-redo"));
        assert!(abi_v1["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cap| cap == "native-abi-v1-3"));
        let abi_manifest: Value =
            serde_json::from_str(include_str!("../../../../schemas/native-abi-v1.json")).unwrap();
        assert_eq!(abi_manifest["schema"], "arcanine.native-abi.v1");
        assert_eq!(abi_manifest["contract_id"], "native-abi");
        assert_eq!(abi_manifest["version"]["major"], 1);
        assert_eq!(abi_manifest["version"]["minor"], 3);
        assert!(abi_manifest.get("runtime_profiles").is_none());
        assert_eq!(
            abi_manifest["status_codes"].as_array().unwrap().len(),
            28,
            "28 status codes (0..=4, 7..=28 and 255)"
        );
        let cap_flags = abi_manifest["capability_flags"].as_array().unwrap();
        assert_eq!(cap_flags.len(), 6, "6 honest capability flags (0x1E5)");
        let mask_sum: u64 = cap_flags.iter().map(|c| c["mask"].as_u64().unwrap()).sum();
        assert_eq!(mask_sum, 0x1E5);
        assert!(cap_flags
            .iter()
            .all(|c| c["c_macro"] != "ARCA_CAP_DURABLE_AUTHORING_SESSIONS"));
        assert!(
            abi_manifest["constants"].is_object(),
            "native-abi-v1.json must declare machine-readable constants"
        );
        assert!(
            abi_manifest["subcodes"].is_object(),
            "native-abi-v1.json must declare machine-readable subcodes"
        );
        assert_eq!(abi_manifest["structs"].as_array().unwrap().len(), 17);
        assert_eq!(abi_manifest["symbols"].as_array().unwrap().len(), 87);

        let proj_batch_profile = &registry["supporting_profiles"]["projection-patch-batch"];
        assert_eq!(proj_batch_profile["version"], 1);
        assert_eq!(proj_batch_profile["lifecycle"], "supported");
        assert_eq!(
            proj_batch_profile["authority"],
            "adrs/0015-projection-revisions-and-authoring-policy.md"
        );
        assert_eq!(
            proj_batch_profile["encoding"],
            "wire-protocol.cddl#projection-patch-batch"
        );
        assert_eq!(proj_batch_profile["patch_format_version"], 1);
        assert_eq!(proj_batch_profile["runtime_support"], true);

        for (profile_name, expected_encoding) in [
            ("table-projection", "wire-protocol.cddl#table-projection"),
            ("chart-projection", "wire-protocol.cddl#chart-projection"),
        ] {
            let profile = &registry["supporting_profiles"][profile_name];
            assert_eq!(profile["version"], 1, "{profile_name}");
            assert_eq!(profile["lifecycle"], "supported", "{profile_name}");
            assert_eq!(
                profile["authority"], "adrs/0013-dataset-cell-registers-and-derived-views.md",
                "{profile_name}"
            );
            assert_eq!(profile["encoding"], expected_encoding, "{profile_name}");
            assert_eq!(profile["runtime_support"], true, "{profile_name}");
        }
        assert_eq!(
            registry["supporting_profiles"]["transaction-id-profile"]["output_bytes"],
            16
        );
        assert_eq!(
            registry["supporting_profiles"]["successor-reapply-plan"]["version"],
            u64::from(collab_history::SUCCESSOR_REAPPLY_PLAN_VERSION)
        );
        assert_eq!(
            registry["supporting_profiles"]["successor-reapply-plan"]["encoding"],
            "wire-protocol.cddl#successor-reapply-plan"
        );
        let expected_domains = [
            (
                "transaction-id",
                "collab-runtime/transaction-id/v1",
                "transaction-id-profile@1",
                "ActorId[16] followed by actor_sequence u64 big-endian",
            ),
            (
                "change-id",
                "collab-runtime/change/v2",
                "change-body@2",
                "canonical ChangeBody bytes",
            ),
            (
                "change-set-hash",
                "collab-runtime/change-set/v1",
                "change-set-hash-profile@1",
                "canonical CBOR array of sorted deduplicated ChangeIds",
            ),
            (
                "kernel-state-hash",
                "collab-runtime/state/v4",
                "canonical-state@4",
                "canonical logical-state bytes",
            ),
            (
                "snapshot-blob-hash",
                "collab-runtime/snapshot-blob/v4",
                "snapshot-blob@4",
                "canonical restorable snapshot bytes",
            ),
            (
                "view-hash",
                "collab-runtime/view/v1",
                "view-hash-profile@1",
                "canonical CBOR array of TextId and visible-text pairs in TextId order",
            ),
            (
                "frontier-hash",
                "collab-runtime/frontier/v1",
                "frontier-hash-profile@1",
                "canonical CBOR array of sorted deduplicated frontier ChangeIds",
            ),
            (
                "component-definition-hash",
                "collab-runtime/component-definition/v1",
                "component-definition-hash-profile@1",
                "canonical deterministic CBOR of the component-definition-v1 map (text keys sorted by encoded bytes, no floats)",
            ),
            (
                "component-id",
                "collab-runtime/component-id/v1",
                "change-body@2",
                "canonical CBOR of the operation-id of the creating operation 129",
            ),
            (
                "owned-text-id",
                "collab-runtime/owned-text-id/v1",
                "change-body@2",
                "canonical CBOR array of the operation-id of the creating operation 129 and the field-name",
            ),
            (
                "comment-id",
                "collab-runtime/comment-id/v1",
                "change-body@2",
                "canonical CBOR of the operation-id of the creating operation 80",
            ),
            (
                "root-text-id",
                "collab-runtime/root-text-id/v1",
                "change-body@2",
                "canonical CBOR of the operation-id of the creating operation 36",
            ),
        ];
        assert_eq!(
            registry["hash_domains"].as_object().unwrap().len(),
            expected_domains.len()
        );
        for (name, domain, governed_by, preimage) in expected_domains {
            let registered = &registry["hash_domains"][name];
            assert_eq!(registered["domain_ascii"], domain, "hash {name}");
            assert_eq!(registered["separator_hex"], "00", "hash {name}");
            assert_eq!(registered["governed_by"], governed_by, "hash {name}");
            assert_eq!(registered["preimage"], preimage, "hash {name}");
        }
    }

    #[test]
    fn literal_contract_vectors_match_cddl_and_rust_decoders() {
        let vectors: Value = serde_json::from_str(CONTRACT_VECTORS).unwrap();
        let mut operation_tags = Vec::new();
        for (index, vector) in vectors["operations"].as_array().unwrap().iter().enumerate() {
            let bytes = hex_to_bytes(vector["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &bytes).unwrap();
            let body = ChangeBody::decode_canonical(&bytes).unwrap();
            assert_eq!(body.canonical_bytes().unwrap(), bytes);
            assert_eq!(body.format_version(), collab_types::CHANGE_FORMAT_VERSION);
            assert_eq!(
                body.document_id(),
                collab_types::DocumentId::from_bytes([1; 16])
            );
            assert_eq!(body.scope_id(), collab_types::ScopeId::from_bytes([2; 16]));
            assert_eq!(body.actor_id(), ActorId::from_bytes([3; 16]));
            // The operation vectors keep the actor sequence they were authored with: the removal
            // of operations 96 and 112 to 115 (RM4.5 R3) dropped their vectors and renumbered
            // nothing, so the sequences of the later vectors keep their gap.
            let expected_sequence = match vector["id"].as_str().unwrap() {
                "merge-barrier" => 1,
                "text-insert-run" => 2,
                "text-delete-atoms" => 3,
                "text-mark-span" => 4,
                "comment-create" => 5,
                // Operation 36 (RM4.6 P1) took the first free sequence after the vectors above.
                "root-text-create" => 10,
                "component-placement" => 11,
                "component-create" => 12,
                "component-set-field" => 13,
                "registry-append" => 14,
                // Operation 35 (RM4.7 T2) took the first free sequence after the vectors above.
                "text-insert-inline" => 15,
                // Operations 81 and 82 (RM4.8 K1c1) took the next free sequences.
                "comment-append-message" => 16,
                "comment-set-status" => 17,
                // Operation 132 (Wave 1, ADR-0027) took the next free sequence.
                "scope-policy-set" => 18,
                other => panic!("unexpected operation vector {other} at index {index}"),
            };
            assert_eq!(body.actor_sequence(), expected_sequence);
            assert!(body.dependencies().is_empty());
            assert_eq!(body.transaction_id(), TransactionId::from_bytes([8; 16]));
            assert_eq!(body.metadata(), &ChangeMetadata::default());
            assert_eq!(body.operations().len(), 1);
            let tag = body.operations()[0].opcode();
            assert_eq!(tag, vector["tag"].as_u64().unwrap());
            assert_operation_semantics(vector["id"].as_str().unwrap(), &body.operations()[0]);
            operation_tags.push(tag);
        }
        assert_eq!(operation_tags, CHANGE_BODY_OPERATION_TAGS);

        let mut frame_tags = Vec::new();
        for vector in vectors["frames"].as_array().unwrap() {
            let bytes = hex_to_bytes(vector["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &bytes).unwrap();
            let frame = WireFrame::decode(&bytes).unwrap();
            assert_eq!(frame.encode().unwrap(), bytes);
            // The consuming encoder is what both production fan-out paths use,
            // so the frozen contract vectors must hold it to the same bytes as
            // the borrowing one. Without this the golden vectors would only
            // constrain half of the encoders that reach the wire.
            assert_eq!(frame.clone().into_encoded().unwrap(), bytes);
            let tag = frame.frame_type.tag();
            assert_eq!(tag, vector["tag"].as_u64().unwrap());
            assert_frame_semantics(vector["id"].as_str().unwrap(), &frame);
            frame_tags.push(tag);
        }
        frame_tags.sort_unstable();
        assert_eq!(frame_tags, (1..=25_u64).collect::<Vec<_>>());

        // ADR-0029 + ADR-0030 additive wire frame tags (26..=44) must all validate against the
        // closed-world CDDL rule, round-trip through WireFrame::encode/into_encoded/decode, and
        // pass verify_wire_frame_round_trip; together with contract-goldens frames 1..=25 they
        // cover every tag in WIRE_PROTOCOL_FRAME_TAGS (contiguous 1..=44).
        let doc = collab_types::DocumentId::from_bytes([1; 16]);
        let scope = collab_types::ScopeId::from_bytes([2; 16]);
        let session = ActorId::from_bytes([9; 16]);
        let state_hash = collab_types::KernelStateHash::from_bytes([10; 32]);
        let ckpt_id = collab_ws::CheckpointId::from_bytes([0x77; 16]);
        let empty_patches = collab_types::Patch::encode_list_v1(&[]).unwrap();
        let empty_id_map =
            collab_history::encode_successor_id_map(&collab_types::SuccessorIdMap::default())
                .unwrap();
        let sample_change = hex_to_bytes(
            vectors["operations"][0]["canonical_cbor_hex"]
                .as_str()
                .unwrap(),
        );
        let sample_feed_entry = collab_ws::FeedEntry {
            ingest_cursor: 42,
            change_id: ChangeId::from_bytes([0x21; 32]),
            actor_id: session,
            actor_sequence: 3,
            transaction_id: collab_types::TransactionId::from_bytes([0x22; 16]),
            canonical_bytes: Some(sample_change.clone()),
            attribution: None,
        };
        let sample_ckpt_meta = collab_ws::CheckpointMetadata {
            checkpoint_id: ckpt_id,
            snapshot_generation: 2,
            state_hash,
            ingest_cursor: 42,
            label: "v1-release".into(),
            created_by: Some("user:alice".into()),
            created_at_unix_secs: 1_765_000_000,
        };
        let additive_frames = vec![
            WireFrame::conditional_change_batch(
                session,
                doc,
                scope,
                1,
                vec![sample_change.clone()],
                vec![collab_types::TransactionPrecondition::StateHashEquals(
                    state_hash,
                )],
            ),
            WireFrame::feed_subscribe(
                session,
                doc,
                scope,
                1,
                Some(0),
                collab_ws::FeedMode::Changes,
                128,
            ),
            WireFrame::feed_batch(
                session,
                doc,
                scope,
                Some(1),
                vec![sample_feed_entry],
                42,
                true,
                state_hash,
            ),
            WireFrame::feed_cursor_expired(session, doc, scope, 1, 10, 42, state_hash),
            WireFrame::feed_unsubscribe(session, doc, scope, 1),
            WireFrame::read_stream_start(session, doc, scope, 1, state_hash, 64, [0x44; 32]),
            WireFrame::read_stream_chunk(session, doc, scope, 1, 0, b"chunk".to_vec(), true),
            WireFrame::bulk_command_start(
                session,
                doc,
                scope,
                1,
                7,
                64,
                [0x55; 32],
                true,
                Some("bulk".into()),
            ),
            WireFrame::bulk_command_chunk(session, doc, scope, 1, 7, 0, b"part".to_vec(), true),
            WireFrame::bulk_command_commit(session, doc, scope, 1, 7),
            WireFrame::change_group_start(session, doc, scope, 1, [0x66; 16], 1, 64),
            WireFrame::change_group_chunk(
                session,
                doc,
                scope,
                1,
                [0x66; 16],
                0,
                vec![sample_change],
                true,
            ),
            WireFrame::change_group_commit(session, doc, scope, 1, [0x66; 16]),
            WireFrame::checkpoint_create(session, doc, scope, 1, "v1-release".into()),
            WireFrame::checkpoint_response(
                session,
                doc,
                scope,
                1,
                collab_ws::CheckpointResponse::Created(sample_ckpt_meta.clone()),
            ),
            WireFrame::seal_from_checkpoint_request(
                session,
                doc,
                scope,
                1,
                ckpt_id,
                collab_types::DocumentId::from_bytes([13; 16]),
                collab_types::ScopeId::from_bytes([14; 16]),
            ),
            WireFrame::undo_mark_response(
                session,
                doc,
                scope,
                1,
                4,
                2,
                0,
                vec![ChangeId::from_bytes([11; 32])],
                state_hash,
                empty_patches,
                true,
                false,
            ),
            WireFrame::successor_id_map_request(session, doc, scope, 1),
            WireFrame::successor_id_map_response(
                session,
                doc,
                scope,
                1,
                state_hash,
                collab_types::DocumentId::from_bytes([13; 16]),
                collab_types::ScopeId::from_bytes([14; 16]),
                empty_id_map,
            ),
            WireFrame::multi_feed_subscribe(
                session,
                1,
                Some(0),
                collab_ws::FeedMode::Changes,
                64,
                Some(collab_ws::LogId::from_bytes([0xab; 16])),
                None,
            ),
            WireFrame::multi_feed_batch(
                session,
                Some(1),
                vec![collab_ws::MultiFeedEvent {
                    global_cursor: 1,
                    document_id: doc,
                    scope_id: scope,
                    kind: collab_ws::MultiFeedEventKind::ScopePurged {
                        mode: collab_ws::PurgeMode::Tombstone,
                    },
                }],
                1,
                true,
                collab_ws::LogId::from_bytes([0xab; 16]),
            ),
            WireFrame::multi_feed_cursor_expired(
                session,
                1,
                0,
                5,
                collab_ws::LogId::from_bytes([0xab; 16]),
            ),
            WireFrame::multi_feed_unsubscribe(session, 1),
        ];
        for frame in additive_frames {
            let bytes = frame.encode().unwrap();
            assert_eq!(frame.clone().into_encoded().unwrap(), bytes);
            cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|err| panic!("frame {:?} failed CDDL: {err:?}", frame.frame_type));
            assert_eq!(WireFrame::decode(&bytes).unwrap(), frame);
            assert_eq!(
                crate::verify_wire_frame_round_trip(&bytes).unwrap(),
                frame.frame_type.tag()
            );
            frame_tags.push(frame.frame_type.tag());
        }
        frame_tags.sort_unstable();
        assert_eq!(frame_tags, WIRE_PROTOCOL_FRAME_TAGS);

        // Verify additional ADR-0030 payload variants against the closed-world CDDL grammar.
        let as_of_query =
            collab_history::encode_read_query(&collab_history::ReadQuery::RootTexts).unwrap();
        let extra_adr0030_frames = vec![
            WireFrame::read_as_of(session, doc, scope, 2, ckpt_id, as_of_query),
            WireFrame::feed_subscribe(
                session,
                doc,
                scope,
                2,
                None,
                collab_ws::FeedMode::MetadataOnly,
                1,
            ),
            WireFrame::feed_batch(
                session,
                doc,
                scope,
                None,
                vec![collab_ws::FeedEntry {
                    ingest_cursor: 43,
                    change_id: ChangeId::from_bytes([0x23; 32]),
                    actor_id: session,
                    actor_sequence: 4,
                    transaction_id: collab_types::TransactionId::from_bytes([0x24; 16]),
                    canonical_bytes: None,
                    attribution: None,
                }],
                43,
                false,
                state_hash,
            ),
            WireFrame::checkpoint_list(session, doc, scope, 2),
            WireFrame::checkpoint_delete(session, doc, scope, 3, ckpt_id),
            WireFrame::checkpoint_response(
                session,
                doc,
                scope,
                2,
                collab_ws::CheckpointResponse::Listed(vec![collab_ws::CheckpointMetadata {
                    created_by: None,
                    ..sample_ckpt_meta
                }]),
            ),
            WireFrame::checkpoint_response(
                session,
                doc,
                scope,
                3,
                collab_ws::CheckpointResponse::Deleted {
                    checkpoint_id: ckpt_id,
                    deleted: true,
                },
            ),
        ];
        for frame in extra_adr0030_frames {
            let bytes = frame.encode().unwrap();
            assert_eq!(frame.clone().into_encoded().unwrap(), bytes);
            cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &bytes).unwrap_or_else(|err| {
                panic!("extra frame {:?} failed CDDL: {err:?}", frame.frame_type)
            });
            assert_eq!(WireFrame::decode(&bytes).unwrap(), frame);
            assert_eq!(
                crate::verify_wire_frame_round_trip(&bytes).unwrap(),
                frame.frame_type.tag()
            );
        }

        for vector in vectors["anchors"].as_array().unwrap() {
            assert_eq!(vector["version"], 1);
            let bytes = hex_to_bytes(vector["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("text-anchor", CONTRACT_CDDL, &bytes).unwrap();
            let anchor = decode_text_anchor(1, &bytes).unwrap();
            assert_eq!(
                anchor,
                TextAnchor {
                    text_id: TextId::from_bytes([4; 16]),
                    left: AtomRef::Start,
                    right: AtomRef::End,
                    association: AnchorAssociation::AfterConcurrent,
                }
            );
            assert_eq!(encode_text_anchor_v1(&anchor).unwrap(), bytes);
            assert!(matches!(
                decode_text_anchor(2, &bytes),
                Err(CollabError::UnsupportedArtifactVersion {
                    artifact: ArtifactKind::TextAnchor,
                    requested: 2,
                    supported: &[1],
                })
            ));
        }

        let binary: Value = serde_json::from_str(BINARY_GOLDENS).unwrap();
        for vector in binary["snapshots"].as_array().unwrap() {
            let bytes = hex_to_bytes(vector["snapshot_blob_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("snapshot", CONTRACT_CDDL, &bytes).unwrap();
            let snapshot = Snapshot::decode_canonical(&bytes).unwrap();
            assert_eq!(snapshot.snapshot_blob_bytes().unwrap(), bytes);
            cddl_cat::validate_cbor_bytes(
                "canonical-state",
                CONTRACT_CDDL,
                &snapshot.canonical_state_bytes().unwrap(),
            )
            .unwrap();
        }
    }

    /// RM4.5 R3 (Q20, ADR-0022 decision 9): the patch-list rule of the CDDL accepts every patch
    /// list that the golden vectors hold and every kind of the kind table, and the Rust codec
    /// decodes each of them and re-encodes it to the same bytes. The flat encoding that ADR-0011
    /// section 2 described does not match the rule.
    #[test]
    fn patch_list_goldens_and_every_kind_match_the_cddl_patch_list() {
        fn collect(value: &Value, out: &mut Vec<String>) {
            match value {
                Value::Object(map) => {
                    for (key, value) in map {
                        if key.ends_with("patches_cbor_hex") {
                            out.push(value.as_str().unwrap().to_owned());
                        } else {
                            collect(value, out);
                        }
                    }
                }
                Value::Array(items) => items.iter().for_each(|item| collect(item, out)),
                _ => {}
            }
        }
        let binary: Value = serde_json::from_str(BINARY_GOLDENS).unwrap();
        let mut lists = Vec::new();
        collect(&binary, &mut lists);
        assert!(
            lists.len() >= 20,
            "the binary goldens hold patch lists: {}",
            lists.len()
        );
        // One patch of every kind of the table, with the shapes of ADR-0022 decision 9 (the bytes
        // were produced by the independent encoder of tools/oracle/cbor.py).
        let kinds = [
            "8200845001010101010101010101010101010101020565616c706861",
            "82018350020202020202020202020202020202020004",
            "82028350030303030303030303030303030303030103",
            "8203815004040404040404040404040404040404",
            "820483500e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0002",
            "8205835005050505050505050505050505050505810003",
            "8206845007070707070707070707070707070707f6f601",
            "82078550080808080808080808080808080808088100018301500606060606060606060606060606065265617369646500",
            "82088250090909090909090909090909090909098282657469746c65f6826563656c6c73626162",
            "820981500a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a",
            "820a81500f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f",
            "820b81825820111111111111111111111111111111111111111111111111111111111111111158202222222222222222222222222222222222222222222222222222222222222222",
            "820c82500d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d01",
        ];
        for kind in kinds {
            let item = hex_to_bytes(kind);
            let mut list = vec![0x81];
            list.extend_from_slice(&item);
            lists.push(list.iter().map(|byte| format!("{byte:02x}")).collect());
        }
        for hex in &lists {
            let bytes = hex_to_bytes(hex);
            let Ok(patches) = Patch::decode_list_v1(&bytes) else {
                panic!("the Rust codec must decode {hex}");
            };
            assert_eq!(Patch::encode_list_v1(&patches).unwrap(), bytes, "{hex}");
            cddl_cat::validate_cbor_bytes("patch-list", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{hex} must match patch-list: {error:?}"));
        }
        // The flat encoding of ADR-0011 does not match the rule.
        let flat = hex_to_bytes("818500501111111111111111111111111111111100066648656c6c6f20");
        assert!(cddl_cat::validate_cbor_bytes("patch-list", CONTRACT_CDDL, &flat).is_err());
        assert!(Patch::decode_list_v1(&flat).is_err());
    }

    #[test]
    fn projection_patch_batch_table_and_chart_projections_match_cddl_rules() {
        use collab_runtime::{
            PatchBatchV1, ProjectionDiagnostic, ProjectionInstance, ProjectionRevision,
        };
        use collab_types::{
            ActorId, ChangeId, ChartPoint, ChartProjection, ComponentId, DatasetCellValue,
            DatasetField, DatasetFieldType, Patch, TableProjection, TableProjectionRow, TextId,
            Utf16Range,
        };

        let inst = ProjectionInstance::from_bytes([0x33; 16]).unwrap();
        let empty_batch = PatchBatchV1 {
            batch_version: 1,
            patch_format_version: 1,
            instance: inst.clone(),
            base_revision: ProjectionRevision(0),
            revision: ProjectionRevision(0),
            patches: Vec::new(),
            diagnostics: Vec::new(),
        };
        let empty_bytes = empty_batch.encode_cbor_v1().unwrap();
        cddl_cat::validate_cbor_bytes("projection-patch-batch", CONTRACT_CDDL, &empty_bytes)
            .unwrap();
        assert_eq!(
            PatchBatchV1::decode_cbor_v1(&empty_bytes).unwrap(),
            empty_batch
        );

        let unknown_patch = Patch::from_cbor_v1(
            decode_canonical(&hex_to_bytes("820c82500d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d01")).unwrap(),
        )
        .unwrap();
        let full_batch = PatchBatchV1 {
            batch_version: 1,
            patch_format_version: 1,
            instance: inst,
            base_revision: ProjectionRevision(4),
            revision: ProjectionRevision(5),
            patches: vec![
                Patch::TextInserted {
                    text_id: TextId::from_bytes([0x01; 16]),
                    range: Utf16Range::new(0, 3),
                    text: "hey".into(),
                },
                unknown_patch,
            ],
            diagnostics: vec![
                ProjectionDiagnostic::PendingDependencies { count: 2 },
                ProjectionDiagnostic::ActorFork {
                    actor_id: ActorId::from_bytes([0x02; 16]),
                    canonical: ChangeId::from_bytes([0x10; 32]),
                    quarantined: ChangeId::from_bytes([0x20; 32]),
                },
                ProjectionDiagnostic::Quarantined {
                    changes: vec![
                        ChangeId::from_bytes([0x10; 32]),
                        ChangeId::from_bytes([0x20; 32]),
                    ],
                },
            ],
        };
        let full_bytes = full_batch.encode_cbor_v1().unwrap();
        cddl_cat::validate_cbor_bytes("projection-patch-batch", CONTRACT_CDDL, &full_bytes)
            .unwrap();
        assert_eq!(
            PatchBatchV1::decode_cbor_v1(&full_bytes).unwrap(),
            full_batch
        );

        let bad_batch_ver = encode(&CborValue::Array(vec![
            CborValue::Int(2),
            CborValue::Int(1),
            CborValue::Bytes(vec![0x33; 16]),
            CborValue::Int(0),
            CborValue::Int(0),
            CborValue::Array(vec![]),
            CborValue::Array(vec![]),
        ]))
        .unwrap();
        assert!(cddl_cat::validate_cbor_bytes(
            "projection-patch-batch",
            CONTRACT_CDDL,
            &bad_batch_ver
        )
        .is_err());

        let table = TableProjection {
            component_id: ComponentId::from_bytes([0x41; 16]),
            dataset_id: ComponentId::from_bytes([0x42; 16]),
            fields: vec![
                DatasetField {
                    field_id: "label".into(),
                    field_type: DatasetFieldType::Text,
                },
                DatasetField {
                    field_id: "value".into(),
                    field_type: DatasetFieldType::Int,
                },
            ],
            rows: vec![
                TableProjectionRow {
                    row_id: "r1".into(),
                    cells: vec![
                        ("label".into(), Some(DatasetCellValue::Text("Q1".into()))),
                        ("value".into(), Some(DatasetCellValue::Int(-42))),
                    ],
                },
                TableProjectionRow {
                    row_id: "r2".into(),
                    cells: vec![("label".into(), None), ("value".into(), None)],
                },
            ],
        };
        let table_bytes = table.encode_v1().unwrap();
        cddl_cat::validate_cbor_bytes("table-projection", CONTRACT_CDDL, &table_bytes).unwrap();
        assert_eq!(TableProjection::decode_v1(&table_bytes).unwrap(), table);
        assert!(
            cddl_cat::validate_cbor_bytes("table-projection", CONTRACT_CDDL, &[0x81, 0x00])
                .is_err()
        );

        let chart = ChartProjection {
            component_id: ComponentId::from_bytes([0x51; 16]),
            dataset_id: ComponentId::from_bytes([0x42; 16]),
            label_field_id: "label".into(),
            value_field_id: "value".into(),
            points: vec![
                ChartPoint {
                    row_id: "r1".into(),
                    label: "Q1".into(),
                    value: -42,
                },
                ChartPoint {
                    row_id: "r2".into(),
                    label: "Q2".into(),
                    value: 100,
                },
            ],
        };
        let chart_bytes = chart.encode_v1().unwrap();
        cddl_cat::validate_cbor_bytes("chart-projection", CONTRACT_CDDL, &chart_bytes).unwrap();
        assert_eq!(ChartProjection::decode_v1(&chart_bytes).unwrap(), chart);
        assert!(
            cddl_cat::validate_cbor_bytes("chart-projection", CONTRACT_CDDL, &[0x81, 0x00])
                .is_err()
        );
    }

    /// The production source lines of `source` outside `#[cfg(test)]` items, as (line, text). An
    /// item that follows the attribute ends at the closing brace that has the indentation of the
    /// attribute (rustfmt's layout), or at its own line when it has no body.
    fn production_lines(source: &str) -> Vec<(usize, String)> {
        let mut lines = Vec::new();
        let mut pending_indent: Option<usize> = None;
        let mut closing: Option<String> = None;
        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim();
            if let Some(closer) = &closing {
                if line == closer {
                    closing = None;
                }
                continue;
            }
            if trimmed == "#[cfg(test)]" {
                pending_indent = Some(line.len() - line.trim_start().len());
                continue;
            }
            if let Some(indent) = pending_indent {
                if trimmed.starts_with("#[") || trimmed.is_empty() {
                    continue;
                }
                pending_indent = None;
                if trimmed.ends_with('{') || (trimmed.contains('{') && !trimmed.ends_with(';')) {
                    closing = Some(format!("{}}}", " ".repeat(indent)));
                }
                continue;
            }
            lines.push((index + 1, line.to_owned()));
        }
        lines
    }

    /// RM4.5 R3 (Q21): no production decoder reads a fixed-width identifier by hand. Every
    /// `try_from_slice` call of the production source is listed here with the reason that it is not
    /// a decoder of a CBOR value that the shared codec (`collab_types::identifier_cbor::CborId`)
    /// serves, and every listed call must still exist. The pre-consolidation outcome of each
    /// consolidated site is pinned by its crate (collab-history tests/fixed_id_decoder_outcomes.rs,
    /// collab-snapshot fixed_id_decoder_outcomes, collab-text canonical_text_id_decoder_keeps_its_
    /// head_outcomes, collab-types tests/projection_decoder_outcomes.rs). The scan root can be
    /// pointed at another tree with ARCANINE_FIXED_ID_SCAN_ROOT (used to show that the pre-R3
    /// sources fail this test).
    #[test]
    fn no_hand_written_fixed_id_decoder_remains() {
        // (path suffix, text of the call, reason)
        const ALLOWED: &[(&str, &str, &str)] = &[
            ("collab-history/src/lib.rs", "ChangeId::try_from_slice(&digest)", "digest to identifier, not a decoder"),
            ("collab-history/src/lib.rs", "ChangeSetHash::try_from_slice(&digest)", "digest to identifier, not a decoder"),
            ("collab-history/src/lib.rs", "ComponentId::try_from_slice(&digest[..16])", "derived identity from a digest (ADR-0022 decision 2.1), not a decoder"),
            ("collab-history/src/lib.rs", "CommentId::try_from_slice(&digest[..16])", "derived identity from a digest (ADR-0022 decision 2.1), not a decoder"),
            ("collab-history/src/lib.rs", "TextId::try_from_slice(&digest[..16])", "derived identity from a digest (ADR-0022 decision 2.1), not a decoder"),
            ("collab-types/src/lib.rs", "pub fn try_from_slice(bytes: &[u8])", "the definition that the shared codec calls"),
            ("collab-types/src/identifier_cbor.rs", "$name::try_from_slice(&bytes)", "the shared codec"),
            ("collab-snapshot/src/kernel/generic.rs", "ActorId::try_from_slice(actor)", "an OperationId inside a canonical value; every failure maps to the component envelope class by contract (InvalidComponentEnvelope), which the shared codec's CollabError would not give"),
            ("collab-provider/src/lib.rs", "pub fn try_from_slice(slice: &[u8]) -> ProviderResult<Self>", "RoomLeaseOwnerId operational lease owner identifier, not a CBOR decoder"),
            ("collab-provider/src/lib.rs", "ScopeId::try_from_slice(row.get", "bytes of a database row, not CBOR"),
            ("collab-provider/src/lib.rs", "LogId::try_from_slice(row.get", "bytes of a database row, not CBOR"),
            ("collab-provider/src/lib.rs", "LogId::try_from_slice(&bytes)", "hex-decoded log identity file on filesystem, not CBOR"),
            ("collab-authoring/src/lib.rs", "AuthoringSessionId::try_from_slice(&take_bytes(", "the authoring journal (RM4.9) decodes through its own take_bytes with journal-specific shape errors (InvalidJournal); not one of the RM4.2 sites"),
            ("collab-authoring/src/lib.rs", "DocumentId::try_from_slice(&take_bytes(", "the authoring journal, as above"),
            ("collab-authoring/src/lib.rs", "ScopeId::try_from_slice(&take_bytes(", "the authoring journal, as above"),
            ("collab-authoring/src/lib.rs", "ActorId::try_from_slice(&take_bytes(actor", "the authoring journal, as above"),
            ("collab-authoring/src/lib.rs", "change_id: ChangeId::try_from_slice(&take_bytes(", "the authoring journal, as above"),
            ("collab-authoring/src/lib.rs", "let change_id = ChangeId::try_from_slice(&take_bytes(", "the authoring journal, as above"),
            ("collab-ws/src/lib.rs", "let session_id = ActorId::try_from_slice(", "frame decoder: a shape error maps to WsRelayError::Codec (From<CodecError>) and a length error to WsRelayError::Protocol; the shared CborId returns CollabError for both stages, which `?` would wrap as WsRelayError::Artifact and which a map_err to Protocol would move from Codec"),
            ("collab-ws/src/lib.rs", "let document_id = DocumentId::try_from_slice(", "frame decoder, as above"),
            ("collab-ws/src/lib.rs", "ScopeId::try_from_slice(expect_bytes(value", "frame decoder, as above"),
            ("collab-ws/src/lib.rs", "ChangeId::try_from_slice(expect_bytes(value", "frame decoder, as above"),
            ("collab-ws/src/negotiation.rs", "hash: ComponentRegistryHash::try_from_slice(", "handshake decoder: a shape error is WsRelayError::Codec and a length error WsRelayError::Artifact (From<CollabError>)"),
        ];
        let root = std::env::var("ARCANINE_FIXED_ID_SCAN_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .canonicalize()
            .unwrap();
        fn rust_files(directory: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(directory) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    rust_files(&path, out);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        rust_files(&root.join("crates"), &mut files);
        files.sort();
        let mut used = vec![false; ALLOWED.len()];
        let mut offenders = Vec::new();
        for file in &files {
            let text = file.to_string_lossy().replace('\\', "/");
            let name = file.file_name().unwrap().to_string_lossy();
            // Test sources and test-only modules are not production decoders.
            if !text.contains("/src/")
                || text.contains("/tests/")
                || name.contains("test")
                || name.contains("head_outcomes")
                || name.contains("head_corpus")
                || text.contains("collab-conformance/")
                || text.contains("collab-text-oracle/")
            {
                continue;
            }
            let source = std::fs::read_to_string(file).unwrap();
            for (line_number, line) in production_lines(&source) {
                let code = line.trim();
                if code.starts_with("//") || !code.contains("try_from_slice") {
                    continue;
                }
                let covering = ALLOWED.iter().position(|(suffix, needle, _)| {
                    text.ends_with(suffix) && line.contains(needle)
                });
                match covering {
                    Some(position) => used[position] = true,
                    None => offenders.push(format!("{text}:{line_number}: {code}")),
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "hand-written fixed-id decoders must use collab_types::identifier_cbor::CborId:\n{}",
            offenders.join("\n")
        );
        let stale: Vec<_> = ALLOWED
            .iter()
            .zip(&used)
            .filter(|(_, used)| !**used)
            .map(|((suffix, needle, _), _)| format!("{suffix}: {needle}"))
            .collect();
        assert!(
            stale.is_empty(),
            "allowed sites that no longer exist: {stale:?}"
        );
    }

    #[test]
    fn contract_schema_and_decoders_reject_unknown_versions_and_tags() {
        let vectors: Value = serde_json::from_str(CONTRACT_VECTORS).unwrap();
        let change_bytes = hex_to_bytes(
            vectors["operations"][0]["canonical_cbor_hex"]
                .as_str()
                .unwrap(),
        );
        let CborValue::Array(mut change) = decode_canonical(&change_bytes).unwrap() else {
            panic!("change vector must be an array");
        };
        for requested in [1_u64, 3] {
            change[0] = CborValue::Int(requested as i128);
            let unsupported_change = encode(&CborValue::Array(change.clone())).unwrap();
            assert!(cddl_cat::validate_cbor_bytes(
                "change-body",
                CONTRACT_CDDL,
                &unsupported_change
            )
            .is_err());
            assert!(matches!(
                ChangeBody::decode_canonical(&unsupported_change),
                Err(CollabError::UnsupportedArtifactVersion {
                    artifact: ArtifactKind::ChangeBody,
                    requested: actual,
                    supported: &[2],
                }) if actual == requested
            ));
        }
        change[0] = CborValue::Int(2);
        let CborValue::Array(operations) = &mut change[8] else {
            panic!("change operations must be an array");
        };
        let CborValue::Array(operation) = &mut operations[0] else {
            panic!("operation must be an array");
        };
        operation[0] = CborValue::Int(255);
        let unknown_operation = encode(&CborValue::Array(change)).unwrap();
        assert!(
            cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &unknown_operation)
                .is_err()
        );
        assert!(matches!(
            ChangeBody::decode_canonical(&unknown_operation),
            Err(CollabError::Structural(_))
        ));

        let frame_bytes =
            hex_to_bytes(vectors["frames"][6]["canonical_cbor_hex"].as_str().unwrap());
        let CborValue::Map(mut frame) = decode_canonical(&frame_bytes).unwrap() else {
            panic!("frame vector must be a map");
        };
        let (_, frame_tag) = frame
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("frame_type".into()))
            .unwrap();
        *frame_tag = CborValue::Int(255);
        let unknown_frame = encode(&CborValue::Map(frame)).unwrap();
        assert!(cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &unknown_frame).is_err());
        assert!(WireFrame::decode(&unknown_frame).is_err());
    }

    /// The host-command goldens, read at run time (RM4.5 R4): the file is produced only by the
    /// regeneration command, so it is not part of the compile-time inputs.
    fn host_command_goldens_text() -> String {
        std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/conformance/vectors/host-command-goldens.json"
        ))
        .expect("tests/conformance/vectors/host-command-goldens.json must exist")
    }

    #[test]
    fn f1_generic_surface_drives_every_vector_to_the_reference_digests_and_the_pin() {
        // RM4.5 R4 and R5: the 29 vectors, driven only through host commands (a vector command
        // that creates a block, a dataset, a cell, or a view is expressed as generic commands),
        // reach the same digests as the reference run of the runtime and the frozen pin, and
        // every change and hash that the reference run checks against a golden is checked inside
        // the generic run.
        let generic =
            host_surface::run_generic_conformance_suite(&mut host_surface::RustHostSurface);
        assert_eq!(generic.len(), 29);
        assert_eq!(generic, run_connector_conformance_suite());
        assert_eq!(
            generic,
            pinned_connector_digests(),
            "the generic surface must equal the frozen pin by value"
        );
    }

    #[test]
    fn host_command_goldens_validate_against_the_cddl_rules() {
        let goldens: Value = serde_json::from_str(&host_command_goldens_text()).unwrap();
        assert_eq!(goldens["format_version"], 1);
        assert_eq!(
            goldens["grammar"],
            "schemas/wire-protocol.cddl#host-command"
        );
        let commands = goldens["commands"].as_array().unwrap();
        let tags: std::collections::BTreeSet<u64> = commands
            .iter()
            .map(|command| command["tag"].as_u64().unwrap())
            .collect();
        assert_eq!(
            tags,
            collab_history::HOST_COMMAND_STEP_TAGS
                .iter()
                .copied()
                .collect(),
            "every step tag has at least one golden"
        );
        for command in commands {
            let id = command["id"].as_str().unwrap();
            let bytes = hex_to_bytes(command["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("host-command", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{id} must match host-command: {error:?}"));
            cddl_cat::validate_cbor_bytes("host-step-command", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{id} must match host-step-command: {error:?}"));
            assert!(
                cddl_cat::validate_cbor_bytes("host-transaction", CONTRACT_CDDL, &bytes).is_err(),
                "{id} is a step, not a transaction"
            );
            // The reference decoder accepts exactly what the grammar admits.
            assert!(collab_history::decode_host_step(&bytes).is_ok(), "{id}");
        }
        for transaction in goldens["transactions"].as_array().unwrap() {
            let id = transaction["id"].as_str().unwrap();
            let bytes = hex_to_bytes(transaction["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("host-command", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{id} must match host-command: {error:?}"));
            cddl_cat::validate_cbor_bytes("host-transaction", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{id} must match host-transaction: {error:?}"));
            assert!(
                cddl_cat::validate_cbor_bytes("host-step-command", CONTRACT_CDDL, &bytes).is_err(),
                "{id} is a transaction, not a step"
            );
            assert!(collab_history::decode_host_step(&bytes).is_err(), "{id}");
        }
        for conditional in goldens["conditional_transactions"].as_array().unwrap() {
            let id = conditional["id"].as_str().unwrap();
            let bytes = hex_to_bytes(conditional["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("host-command", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{id} must match host-command: {error:?}"));
            cddl_cat::validate_cbor_bytes("host-conditional-transaction", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| {
                    panic!("{id} must match host-conditional-transaction: {error:?}")
                });
            assert!(
                cddl_cat::validate_cbor_bytes("host-step-command", CONTRACT_CDDL, &bytes).is_err(),
                "{id} is a conditional transaction, not a step"
            );
            assert!(
                cddl_cat::validate_cbor_bytes("host-transaction", CONTRACT_CDDL, &bytes).is_err(),
                "{id} is a conditional transaction, not an unconditional transaction"
            );
            assert!(collab_history::decode_host_step(&bytes).is_err(), "{id}");
            let decoded = collab_history::decode_host_command(&bytes).unwrap();
            assert_eq!(
                collab_history::encode_host_command(&decoded).unwrap(),
                bytes,
                "{id} round-trip"
            );
        }
        for created in goldens["created_identities"].as_array().unwrap() {
            let id = created["id"].as_str().unwrap();
            let bytes = hex_to_bytes(created["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("created-identities", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{id} must match created-identities: {error:?}"));
            assert!(
                collab_history::decode_created_identities(&bytes).is_ok(),
                "{id}"
            );
        }
        for case in goldens["rejections"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let rule = case["rule"].as_str().unwrap();
            let bytes = hex_to_bytes(case["cbor_hex"].as_str().unwrap());
            match case["expected_layer"].as_str().unwrap() {
                // A schema refusal is a refusal of the CDDL rule too.
                "schema" => assert!(
                    cddl_cat::validate_cbor_bytes(rule, CONTRACT_CDDL, &bytes).is_err(),
                    "{id}: the CDDL rule {rule} must refuse the bytes"
                ),
                // A semantic rule (a block on both sides of a placement) is a gap of the
                // representation: the CDDL admits the bytes and the decoder refuses them.
                "semantic" => assert!(
                    cddl_cat::validate_cbor_bytes(rule, CONTRACT_CDDL, &bytes).is_ok(),
                    "{id}: the CDDL cannot express this rule"
                ),
                // A canonical or malformed refusal belongs to the codec, not to the grammar.
                _ => {}
            }
        }
    }

    /// The official `core.dataset@1` manifest with `type_id` and `capabilities` replaced, a
    /// definition that is valid and has its own hash.
    fn dataset_variant(type_id: &str, capabilities: &[&str]) -> CanonicalValue {
        let mut manifest = collab_snapshot::kernel::ComponentRegistry::official()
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
                *value = CanonicalValue::Text(type_id.into());
            }
            if key == &CanonicalValue::Text("capabilities".into()) {
                *value = CanonicalValue::Array(
                    capabilities
                        .iter()
                        .map(|capability| CanonicalValue::Text((*capability).into()))
                        .collect(),
                );
            }
        }
        manifest
    }

    #[test]
    fn read_queries_round_trip_and_match_the_cddl_rule() {
        use collab_history::{decode_read_query, encode_read_query, ReadQuery, READ_QUERY_TAGS};
        use collab_types::{CommentId, ComponentId, PlacementTarget, TextId};
        assert_eq!(
            READ_QUERY_TAGS,
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
        );
        let component = ComponentId::from_bytes([0x11; 16]);
        let queries = [
            ReadQuery::Component(component),
            ReadQuery::Children(PlacementTarget::ScopeRoot),
            ReadQuery::Children(PlacementTarget::ComponentSlot {
                parent: component,
                slot: "content".into(),
            }),
            ReadQuery::Text(TextId::from_bytes([0x22; 16])),
            ReadQuery::CommentIds,
            ReadQuery::Comment(CommentId::from_bytes([0x33; 16])),
            ReadQuery::RootTexts,
            ReadQuery::ResolveReference {
                component_id: component,
                field: "source".into(),
            },
            ReadQuery::EffectiveRegistry,
            ReadQuery::ScopePolicy,
            ReadQuery::SubtreeRead {
                component_id: component,
                include_texts: true,
                include_comments: false,
                max_depth: Some(4),
            },
            ReadQuery::SubtreeRead {
                component_id: component,
                include_texts: false,
                include_comments: true,
                max_depth: None,
            },
            ReadQuery::DocumentRead {
                include_texts: true,
                include_comments: true,
                include_detached: false,
                include_registry: true,
            },
            ReadQuery::ReadBatch {
                queries: vec![
                    ReadQuery::RootTexts,
                    ReadQuery::Component(component),
                    ReadQuery::PlacementDiagnostics,
                ],
            },
            ReadQuery::PlacementDiagnostics,
            ReadQuery::AnchorAt {
                text_id: TextId::from_bytes([4; 16]),
                scalar_index: u32::MAX,
                association: AnchorAssociation::BeforeConcurrent,
            },
            ReadQuery::ResolveAnchor(TextAnchor {
                text_id: TextId::from_bytes([4; 16]),
                left: AtomRef::Start,
                right: AtomRef::End,
                association: AnchorAssociation::AfterConcurrent,
            }),
        ];
        for query in &queries {
            let bytes = encode_read_query(query).unwrap();
            cddl_cat::validate_cbor_bytes("read-query", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{query:?} must match read-query: {error:?}"));
            assert_eq!(&decode_read_query(&bytes).unwrap(), query);
        }
        // The grammar is closed: an unknown tag, a missing or an extra argument, an empty or
        // nested ReadBatch, an empty or over-64-byte field-name, and a wrong identifier length
        // are refused, each in its class.
        let mut short_id = vec![0x82, 0x01, 0x4f];
        short_id.extend([0x11; 15]);
        let empty_field = encode(&CborValue::Array(vec![
            CborValue::Int(7),
            CborValue::Bytes(vec![0x11; 16]),
            CborValue::Text(String::new()),
        ]))
        .unwrap();
        let long_field = encode(&CborValue::Array(vec![
            CborValue::Int(7),
            CborValue::Bytes(vec![0x11; 16]),
            CborValue::Text("f".repeat(65)),
        ]))
        .unwrap();
        let empty_batch = encode(&CborValue::Array(vec![
            CborValue::Int(12),
            CborValue::Array(Vec::new()),
        ]))
        .unwrap();
        let nested_batch = encode(&CborValue::Array(vec![
            CborValue::Int(12),
            CborValue::Array(vec![CborValue::Array(vec![
                CborValue::Int(12),
                CborValue::Array(vec![CborValue::Array(vec![CborValue::Int(6)])]),
            ])]),
        ]))
        .unwrap();
        for bad_structural in [
            vec![0x81, 0x0e],
            vec![0x81, 0x0a],
            vec![0x82, 0x0d, 0x00],
            vec![0x82, 0x09, 0x00],
            vec![0x81, 0x07],
            vec![0x82, 0x08, 0x00],
            vec![0x81, 0x00],
            vec![0x82, 0x04, 0x00],
            vec![0x81, 0x01],
            empty_field.clone(),
            long_field.clone(),
            empty_batch.clone(),
            nested_batch.clone(),
        ] {
            assert!(
                matches!(
                    decode_read_query(&bad_structural),
                    Err(CollabError::Structural(_))
                ),
                "expected Structural on {bad_structural:02x?}"
            );
        }
        assert!(matches!(
            decode_read_query(&short_id),
            Err(CollabError::InvalidIdLength { .. })
        ));
        assert!(matches!(decode_read_query(&[]), Err(CollabError::Codec(_))));
        // An indefinite-length array is not canonical CBOR.
        assert!(matches!(
            decode_read_query(&[0x9f, 0x04, 0xff]),
            Err(CollabError::Codec(_))
        ));
        for refused in [
            vec![0x81, 0x0e],
            vec![0x81, 0x0a],
            vec![0x82, 0x0d, 0x00],
            vec![0x82, 0x09, 0x00],
            vec![0x81, 0x07],
            vec![0x82, 0x08, 0x00],
            vec![0x81, 0x00],
            vec![0x82, 0x04, 0x00],
            vec![0x81, 0x01],
            empty_field,
            long_field,
            empty_batch,
            nested_batch,
            short_id,
        ] {
            assert!(
                cddl_cat::validate_cbor_bytes("read-query", CONTRACT_CDDL, &refused).is_err(),
                "the rule refuses {refused:02x?}"
            );
        }
    }

    #[test]
    fn read_views_match_their_cddl_rules() {
        use collab_history::{
            encode_comment_ids, encode_comment_view, encode_component_children,
            encode_component_view, encode_root_texts, encode_text_view, CommentView, ComponentView,
            FieldView, InlineView, MarkRangeView, TextView,
        };
        use collab_types::{
            CanonicalValue, CommentId, CommentMessage, CommentStatus, ComponentId,
            ComponentLifecycleState, ComponentReference, MetadataValue, OperationId,
            PinnedDefinitionKey, PlacementTarget, ScopeId, TextId,
        };
        let valid = |rule: &str, bytes: &[u8]| {
            cddl_cat::validate_cbor_bytes(rule, CONTRACT_CDDL, bytes)
                .unwrap_or_else(|error| panic!("{rule}: {error:?}"));
        };
        let component = ComponentId::from_bytes([0x11; 16]);
        let parent = ComponentId::from_bytes([0x12; 16]);
        let text = TextId::from_bytes([0x22; 16]);
        let definition = PinnedDefinitionKey {
            type_id: "example.kanban-card".into(),
            schema_version: 1,
            definition_hash: [0x44; 32],
        };
        let fields = BTreeMap::from([
            ("points".to_owned(), FieldView::Value(None)),
            (
                "status".to_owned(),
                FieldView::Value(Some(CanonicalValue::Text("doing".into()))),
            ),
            (
                "nothing".to_owned(),
                FieldView::Value(Some(CanonicalValue::Null)),
            ),
            (
                "tags".to_owned(),
                FieldView::Map(BTreeMap::from([
                    ("b".to_owned(), CanonicalValue::Int(2)),
                    ("aa".to_owned(), CanonicalValue::Bool(true)),
                ])),
            ),
            ("title".to_owned(), FieldView::OwnedText(text)),
            (
                "source".to_owned(),
                FieldView::Reference(ComponentReference {
                    target_scope: ScopeId::from_bytes([0x55; 16]),
                    target_component: parent,
                }),
            ),
        ]);
        let mut view = ComponentView {
            component_id: component,
            definition,
            lifecycle: ComponentLifecycleState::Attached {
                target: PlacementTarget::ComponentSlot {
                    parent,
                    slot: "notes".into(),
                },
                index: 3,
            },
            fields,
            slots: vec![
                (
                    "cell:00112233445566778899aabbccddeeff".to_owned(),
                    vec![parent],
                ),
                ("notes".to_owned(), vec![parent, component]),
            ],
        };
        let attached = encode_component_view(&view).unwrap();
        valid("component-view", &attached);
        assert_eq!(attached, encode_component_view(&view).unwrap());
        view.lifecycle = ComponentLifecycleState::Attached {
            target: PlacementTarget::ScopeRoot,
            index: 0,
        };
        valid("component-view", &encode_component_view(&view).unwrap());
        view.lifecycle = ComponentLifecycleState::Detached;
        let detached = encode_component_view(&view).unwrap();
        valid("component-view", &detached);
        view.lifecycle = ComponentLifecycleState::Tombstoned;
        let tombstoned = encode_component_view(&view).unwrap();
        valid("component-view", &tombstoned);
        assert_ne!(detached, tombstoned);
        // An unset register and a register that holds null are different views.
        let mut unset = view.clone();
        unset
            .fields
            .insert("nothing".to_owned(), FieldView::Value(None));
        assert_ne!(encode_component_view(&unset).unwrap(), tombstoned);
        view.fields.clear();
        view.slots.clear();
        valid("component-view", &encode_component_view(&view).unwrap());

        valid(
            "component-children",
            &encode_component_children(&[]).unwrap(),
        );
        valid(
            "component-children",
            &encode_component_children(&[component, parent]).unwrap(),
        );

        let text_view = TextView {
            text_id: text,
            visible: "Ship the editor".into(),
            marks: vec![
                MarkRangeView {
                    key: "core.bold".into(),
                    start: 0,
                    end: 4,
                    value: CanonicalValue::Bool(true),
                },
                MarkRangeView {
                    key: "core.color".into(),
                    start: 5,
                    end: 8,
                    value: CanonicalValue::Text("#ff0000".into()),
                },
            ],
            inlines: vec![InlineView {
                index: 4,
                kind: "core.mention".into(),
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("ref".into()),
                    CanonicalValue::Text("u".into()),
                )]),
            }],
        };
        valid("text-view", &encode_text_view(&text_view).unwrap());
        valid(
            "text-view",
            &encode_text_view(&TextView {
                text_id: text,
                visible: String::new(),
                marks: Vec::new(),
                inlines: Vec::new(),
            })
            .unwrap(),
        );

        let comment = CommentId::from_bytes([0x33; 16]);
        valid("comment-ids", &encode_comment_ids(&[]).unwrap());
        valid("comment-ids", &encode_comment_ids(&[comment]).unwrap());
        let author = actor("00000000000000000000000000000001");
        let mut comment_view = CommentView {
            comment_id: comment,
            text_id: text,
            start: 0,
            end: 4,
            status: CommentStatus::Open,
            messages: vec![
                (
                    OperationId::new(author, 3, 0).unwrap(),
                    CommentMessage {
                        author: MetadataValue::Text("ana".into()),
                        body: "first".into(),
                    },
                ),
                (
                    OperationId::new(author, 4, 0).unwrap(),
                    CommentMessage {
                        author: MetadataValue::Bytes(vec![1, 2, 3]),
                        body: "reply".into(),
                    },
                ),
            ],
            quoted_context: Some("Ship".into()),
            created_by: MetadataValue::Text("ana".into()),
        };
        let open = encode_comment_view(&comment_view).unwrap();
        valid("comment-view", &open);
        comment_view.status = CommentStatus::Resolved;
        comment_view.quoted_context = None;
        let resolved = encode_comment_view(&comment_view).unwrap();
        valid("comment-view", &resolved);
        assert_ne!(open, resolved);

        valid("root-texts", &encode_root_texts(&[]).unwrap());
        valid("root-texts", &encode_root_texts(&[text]).unwrap());

        use collab_history::{
            encode_effective_registry_view, encode_reference_resolution_view,
            ReferenceResolutionView,
        };
        use collab_types::ReferenceResolutionState;

        valid(
            "reference-resolution-view",
            &encode_reference_resolution_view(&ReferenceResolutionView::Unset).unwrap(),
        );
        for state in [
            ReferenceResolutionState::Resolved,
            ReferenceResolutionState::MissingLoadable,
            ReferenceResolutionState::Tombstoned,
            ReferenceResolutionState::Inaccessible,
            ReferenceResolutionState::InvalidType,
        ] {
            valid(
                "reference-resolution-view",
                &encode_reference_resolution_view(&ReferenceResolutionView::Set {
                    state,
                    target_scope_id: ScopeId::from_bytes([0x44; 16]),
                    target_component_id: component,
                })
                .unwrap(),
            );
        }
        let bad_ref_state = encode(&CborValue::Array(vec![
            CborValue::Int(5),
            CborValue::Array(vec![
                CborValue::Bytes(vec![0x44; 16]),
                CborValue::Bytes(vec![0x11; 16]),
            ]),
        ]))
        .unwrap();
        assert!(cddl_cat::validate_cbor_bytes(
            "reference-resolution-view",
            CONTRACT_CDDL,
            &bad_ref_state
        )
        .is_err());

        valid(
            "effective-registry-view",
            &encode_effective_registry_view(&[]).unwrap(),
        );
        let official_entries: Vec<([u8; 32], CanonicalValue)> =
            collab_snapshot::kernel::ComponentRegistry::official()
                .definitions()
                .map(|def| (def.hash(), def.manifest().unwrap()))
                .collect();
        assert_eq!(official_entries.len(), 24);
        valid(
            "effective-registry-view",
            &encode_effective_registry_view(&official_entries).unwrap(),
        );
        let bad_reg_entry = encode(&CborValue::Array(vec![CborValue::Array(vec![
            CborValue::Bytes(vec![0xaa; 31]),
            CborValue::Map(vec![]),
        ])]))
        .unwrap();
        assert!(cddl_cat::validate_cbor_bytes(
            "effective-registry-view",
            CONTRACT_CDDL,
            &bad_reg_entry
        )
        .is_err());
    }

    #[test]
    fn registry_keys_encoding_validates_against_the_cddl_rule() {
        // S1: the encoding of the official registry, of a registry with an appended definition,
        // and of a registry with two definitions of one key matches the registry-keys rule, and
        // the rule refuses the shapes that a host must never see.
        let official = collab_snapshot::kernel::ComponentRegistry::official();
        let bytes = official.keys_cbor().unwrap();
        cddl_cat::validate_cbor_bytes("registry-keys", CONTRACT_CDDL, &bytes)
            .unwrap_or_else(|error| panic!("the official keys must match: {error:?}"));

        let mut runtime = runtime_for_actor(actor("00000000000000000000000000000001"));
        runtime
            .transact(
                collab_types::TransactionMetadata::default(),
                &[
                    Command::AppendRegistryDefinitions {
                        definitions: vec![dataset_variant("example.shared", &["example.first"])],
                    },
                    Command::AppendRegistryDefinitions {
                        definitions: vec![dataset_variant("example.shared", &["example.second"])],
                    },
                ],
            )
            .unwrap();
        let conflicting = runtime.component_registry().keys_cbor().unwrap();
        cddl_cat::validate_cbor_bytes("registry-keys", CONTRACT_CDDL, &conflicting)
            .unwrap_or_else(|error| panic!("the conflicting keys must match: {error:?}"));
        let CborValue::Array(items) = decode_canonical(&conflicting).unwrap() else {
            panic!("registry-keys is an array")
        };
        assert_eq!(items.len(), official.definitions().count() + 2);
        let shared = items
            .iter()
            .filter(|item| {
                matches!(item, CborValue::Array(parts)
                    if parts.get(1) == Some(&CborValue::Text("example.shared".into())))
            })
            .count();
        assert_eq!(shared, 2, "a shared key is listed once for each hash");

        // Shapes that the rule refuses: a key without a version, a 31-byte hash, a text version,
        // and a map in place of the list.
        let key = |hash: Vec<u8>, version: CborValue| {
            encode(&CborValue::Array(vec![CborValue::Array(vec![
                CborValue::Bytes(hash),
                CborValue::Text("core.paragraph".into()),
                version,
            ])]))
            .unwrap()
        };
        assert!(cddl_cat::validate_cbor_bytes(
            "registry-keys",
            CONTRACT_CDDL,
            &key(vec![0; 32], CborValue::Int(1))
        )
        .is_ok());
        assert!(cddl_cat::validate_cbor_bytes(
            "registry-keys",
            CONTRACT_CDDL,
            &key(vec![0; 31], CborValue::Int(1))
        )
        .is_err());
        assert!(cddl_cat::validate_cbor_bytes(
            "registry-keys",
            CONTRACT_CDDL,
            &key(vec![0; 32], CborValue::Text("1".into()))
        )
        .is_err());
        let short = encode(&CborValue::Array(vec![CborValue::Array(vec![
            CborValue::Bytes(vec![0; 32]),
            CborValue::Text("core.paragraph".into()),
        ])]))
        .unwrap();
        assert!(cddl_cat::validate_cbor_bytes("registry-keys", CONTRACT_CDDL, &short).is_err());
        let map = encode(&CborValue::Map(Vec::new())).unwrap();
        assert!(cddl_cat::validate_cbor_bytes("registry-keys", CONTRACT_CDDL, &map).is_err());
    }

    #[test]
    fn host_command_goldens_are_exactly_what_the_reference_produces() {
        // The file is produced only by the regeneration command (never edited by hand), so a
        // difference from the reference output means a hand edit or an unregenerated change.
        assert_eq!(
            host_command_goldens_text(),
            regenerate::host_command_goldens_output().unwrap(),
            "run the regeneration command (ARCANINE_REGENERATE_VECTORS=write)"
        );
    }

    #[test]
    fn host_scenarios_replay_from_their_bytes_on_the_reference() {
        // C3: a host-defined block is appended, created, placed, and edited from recorded bytes.
        assert_eq!(
            host_surface::replay_host_scenarios(&mut host_surface::RustHostSurface),
            1
        );
    }

    #[test]
    fn host_scenario_reads_replay_on_the_reference() {
        // Step 2: every recorded read query returns the recorded view bytes.
        assert_eq!(
            host_surface::replay_host_scenario_reads(&mut host_surface::RustHostSurface),
            35
        );
    }

    #[test]
    fn contract_versions_register_the_host_command_grammar() {
        let registry: Value = serde_json::from_str(CONTRACT_REGISTRY).unwrap();
        let abi = &registry["artifacts"]["native-abi"]["versions"]["1.3"];
        let host = &abi["host_command"];
        assert_eq!(host["schema"], "wire-protocol.cddl#host-command");
        assert_eq!(
            host["created_identities_schema"],
            "wire-protocol.cddl#created-identities"
        );
        assert_eq!(
            host["registry_keys_schema"],
            "wire-protocol.cddl#registry-keys"
        );
        assert_eq!(
            host["goldens"],
            "tests/conformance/vectors/host-command-goldens.json"
        );
        // The registry lists the command tags in ascending order: the step tags 1 to 13, 15
        // (CreateRootText, ADR-0022 decision 2.3), and 16 (InsertInline, ADR-0024 decision 1), and
        // 17 and 18 (AppendComment and SetCommentStatus, ADR-0024 decision 5), and the batch tag 14.
        let mut expected: Vec<u64> = collab_history::HOST_COMMAND_STEP_TAGS.to_vec();
        expected.push(collab_history::HOST_COMMAND_TRANSACTION_TAG);
        expected.push(collab_history::HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG);
        expected.sort_unstable();
        assert_eq!(json_u64_array(&host["command_tags"]), expected);
        assert_eq!(json_u64_array(&host["created_kinds"]), vec![0, 1, 2, 3]);
        assert!(abi["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|capability| capability == "generic-host-commands"));
        assert_eq!(
            registry["capabilities"]["generic-host-commands"]["artifact"],
            "native-abi@1.3"
        );
        // Step 2: the read capability is registered with the tags of the read codec.
        assert!(abi["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|capability| capability == "generic-reads"));
        assert_eq!(
            registry["capabilities"]["generic-reads"]["artifact"],
            "native-abi@1.3"
        );
        assert_eq!(
            registry["capabilities"]["projection-revisions-v1"]["artifact"],
            "native-abi@1.3"
        );
        assert_eq!(
            registry["capabilities"]["native-abi-v1-3"]["artifact"],
            "native-abi@1.3"
        );
        assert_eq!(
            json_u64_array(&registry["capabilities"]["generic-reads"]["query_tags"]),
            collab_history::READ_QUERY_TAGS.to_vec()
        );
        assert_eq!(
            registry["capabilities"]["generic-reads"]["view_schemas"],
            serde_json::json!([
                "wire-protocol.cddl#component-view",
                "wire-protocol.cddl#component-children",
                "wire-protocol.cddl#text-view",
                "wire-protocol.cddl#comment-ids",
                "wire-protocol.cddl#comment-view",
                "wire-protocol.cddl#root-texts",
                "wire-protocol.cddl#reference-resolution-view",
                "wire-protocol.cddl#effective-registry-view",
                "wire-protocol.cddl#scope-policy-view",
                "wire-protocol.cddl#subtree-view",
                "wire-protocol.cddl#document-view",
                "wire-protocol.cddl#read-batch-view",
                "wire-protocol.cddl#placement-diagnostics-view",
                "wire-protocol.cddl#anchor-view",
                "wire-protocol.cddl#resolved-anchor-view"
            ])
        );

        // The CDDL agrees: the step choice lists the eighteen commands in tag order, the
        // transaction is tag 14, and the conditional transaction is tag 20 (ADR-0029).
        let parsed = cddl_cat::parse_cddl(CONTRACT_CDDL).unwrap();
        assert_eq!(
            cddl_choice_names(&parsed, "host-step-command")
                .iter()
                .map(|name| cddl_array_leading_tag(&parsed, name))
                .collect::<Vec<_>>(),
            collab_history::HOST_COMMAND_STEP_TAGS.to_vec()
        );
        assert_eq!(
            cddl_array_leading_tag(&parsed, "host-transaction"),
            collab_history::HOST_COMMAND_TRANSACTION_TAG
        );
        assert_eq!(
            cddl_array_leading_tag(&parsed, "host-conditional-transaction"),
            collab_history::HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG
        );
        for rule in [
            "host-command",
            "host-conditional-transaction",
            "host-precondition",
            "created-identities",
            "registry-keys",
            "registry-key",
            "subtree-view",
            "document-view",
            "read-batch-view",
            "placement-diagnostics-view",
            "budget-report-view",
            "successor-id-map",
        ] {
            assert!(parsed.rules.iter().any(|candidate| candidate.name == rule));
        }
    }

    #[test]
    fn presence_v1_read_and_body_vectors_agree_with_cddl_and_anchor_codec() {
        use collab_history::{decode_read_query, encode_read_query, ReadQuery};
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../tests/conformance/vectors/presence-v1.json"
        ))
        .unwrap();
        let bytes = |field: &str| hex_to_bytes(fixture[field].as_str().unwrap());
        let anchor = decode_text_anchor(1, &bytes("anchor_hex")).unwrap();
        let capture = ReadQuery::AnchorAt {
            text_id: anchor.text_id,
            scalar_index: 0,
            association: anchor.association,
        };
        for (key, query) in [
            ("capture_query_hex", capture),
            ("resolve_query_hex", ReadQuery::ResolveAnchor(anchor)),
        ] {
            assert_eq!(encode_read_query(&query).unwrap(), bytes(key));
            assert_eq!(decode_read_query(&bytes(key)).unwrap(), query);
        }
        for (key, rule) in [
            ("active_hex", "collaborative-presence-v1"),
            ("idle_hex", "collaborative-presence-v1"),
            ("leave_hex", "collaborative-presence-v1"),
            ("capture_view_hex", "anchor-view"),
            ("resolve_view_hex", "resolved-anchor-view"),
        ] {
            let raw = bytes(key);
            cddl_cat::validate_cbor_bytes(rule, CONTRACT_CDDL, &raw).unwrap();
            assert_eq!(encode(&decode_canonical(&raw).unwrap()).unwrap(), raw);
        }
        let mut full = bytes("anchor_hex");
        full.push(0);
        for invalid in [vec![], vec![0x80], full, vec![0; 257]] {
            let query = encode(&CborValue::Array(vec![
                CborValue::Int(15),
                CborValue::Bytes(invalid),
            ]))
            .unwrap();
            assert!(decode_read_query(&query).is_err());
        }
        for (index, association) in [(-1, 1), (1i128 << 32, 0), (0, 2)] {
            let query = encode(&CborValue::Array(vec![
                CborValue::Int(14),
                CborValue::Bytes(vec![4; 16]),
                CborValue::Int(index),
                CborValue::Int(association),
            ]))
            .unwrap();
            assert!(decode_read_query(&query).is_err());
        }
    }

    #[test]
    fn adr0029_views_and_extended_frames_validate_against_cddl() {
        use collab_history::{
            decode_budget_report_view, decode_document_view, decode_placement_diagnostics_view,
            decode_read_batch_view, decode_subtree_view, decode_successor_id_map,
            encode_budget_report_view, encode_document_view, encode_placement_diagnostics_view,
            encode_read_batch_view, encode_subtree_view, encode_successor_id_map,
            BudgetDimensionView, BudgetReportView, BudgetTier, DocumentView,
            PlacementDiagnosticView, SubtreeView,
        };
        use collab_types::{
            CommentId, ComponentId, DocumentId, KernelStateHash, OperationId,
            PlacementConflictReason, PlacementTarget, ScopeId, SeedTextRunSpan, SuccessorIdMap,
            TextId,
        };

        let doc = DocumentId::from_bytes([1; 16]);
        let scope = ScopeId::from_bytes([2; 16]);
        let session = ActorId::from_bytes([9; 16]);
        let state_hash = KernelStateHash::from_bytes([10; 32]);
        let comp = ComponentId::from_bytes([0x11; 16]);
        let text = TextId::from_bytes([0x22; 16]);

        let subtree = SubtreeView {
            root: comp,
            components: Vec::new(),
            texts: Vec::new(),
            comments: Vec::new(),
        };
        let subtree_bytes = encode_subtree_view(&subtree).unwrap();
        cddl_cat::validate_cbor_bytes("subtree-view", CONTRACT_CDDL, &subtree_bytes).unwrap();
        assert_eq!(decode_subtree_view(&subtree_bytes).unwrap(), subtree);

        let document_view = DocumentView {
            root_children: vec![comp],
            root_texts: vec![text],
            components: Vec::new(),
            texts: Vec::new(),
            comments: Vec::new(),
            registry: None,
        };
        let doc_view_bytes = encode_document_view(&document_view).unwrap();
        cddl_cat::validate_cbor_bytes("document-view", CONTRACT_CDDL, &doc_view_bytes).unwrap();
        assert_eq!(
            decode_document_view(&doc_view_bytes).unwrap(),
            document_view
        );

        let batch =
            collab_history::ReadBatchView(vec![subtree_bytes.clone(), doc_view_bytes.clone()]);
        let batch_bytes = encode_read_batch_view(&batch).unwrap();
        cddl_cat::validate_cbor_bytes("read-batch-view", CONTRACT_CDDL, &batch_bytes).unwrap();
        assert_eq!(decode_read_batch_view(&batch_bytes).unwrap(), batch);

        let diagnostics = collab_history::PlacementDiagnosticsView(vec![PlacementDiagnosticView {
            operation_id: OperationId::new(ActorId::from_bytes([3; 16]), 1, 0).unwrap(),
            component_id: comp,
            reason: PlacementConflictReason::DuplicateSiblingKey,
            target: Some(PlacementTarget::ScopeRoot),
        }]);
        let diag_bytes = encode_placement_diagnostics_view(&diagnostics).unwrap();
        cddl_cat::validate_cbor_bytes("placement-diagnostics-view", CONTRACT_CDDL, &diag_bytes)
            .unwrap();
        assert_eq!(
            decode_placement_diagnostics_view(&diag_bytes).unwrap(),
            diagnostics
        );

        let budget = BudgetReportView {
            version: collab_history::BUDGET_REPORT_VIEW_VERSION,
            highest_tier: BudgetTier::SoftWarning70,
            dimensions: vec![BudgetDimensionView {
                name: "actors".into(),
                used: 700,
                hard_limit: 1000,
                reserve_limit: 900,
                tier: BudgetTier::SoftWarning70,
            }],
        };
        let budget_bytes = encode_budget_report_view(&budget).unwrap();
        cddl_cat::validate_cbor_bytes("budget-report-view", CONTRACT_CDDL, &budget_bytes).unwrap();
        assert_eq!(decode_budget_report_view(&budget_bytes).unwrap(), budget);

        let mut id_map = SuccessorIdMap::default();
        id_map
            .components
            .insert(comp, ComponentId::from_bytes([0xaa; 16]));
        id_map.texts.insert(text, TextId::from_bytes([0xbb; 16]));
        id_map.comments.insert(
            CommentId::from_bytes([0x33; 16]),
            CommentId::from_bytes([0xcc; 16]),
        );
        id_map.seed_text_runs.insert(
            TextId::from_bytes([0xbb; 16]),
            vec![SeedTextRunSpan {
                start_scalar: 0,
                scalar_len: 5,
                operation_id: OperationId::new(ActorId::from_bytes([4; 16]), 1, 0).unwrap(),
            }],
        );
        let id_map_bytes = encode_successor_id_map(&id_map).unwrap();
        cddl_cat::validate_cbor_bytes("successor-id-map", CONTRACT_CDDL, &id_map_bytes).unwrap();
        assert_eq!(decode_successor_id_map(&id_map_bytes).unwrap(), id_map);

        let extended_frames = vec![
            WireFrame::client_open_with_options(
                doc,
                scope,
                1,
                1024,
                true,
                Some("macbook-pro".into()),
                collab_ws::ThinActorMode::SessionActor,
            ),
            WireFrame::client_open_with_options(
                doc,
                scope,
                2,
                1024,
                false,
                None,
                collab_ws::ThinActorMode::ServiceWriter,
            ),
            WireFrame::command_create_undo_mark(session, doc, scope, 3),
            WireFrame::command_undo_to_mark(session, doc, scope, 4, 9),
            WireFrame::read_budget_report(session, doc, scope, 5),
            WireFrame::scope_lineage_with_id_map(
                session,
                doc,
                scope,
                Some(6),
                None,
                Some(collab_types::DocumentSeal {
                    successor_document_id: DocumentId::from_bytes([13; 16]),
                    successor_scope_id: ScopeId::from_bytes([14; 16]),
                    sealed_state_hash: state_hash,
                    sealed_heads: BTreeSet::from([ChangeId::from_bytes([11; 32])]),
                }),
                Some(id_map_bytes),
            ),
        ];
        for frame in extended_frames {
            let bytes = frame.encode().unwrap();
            assert_eq!(frame.clone().into_encoded().unwrap(), bytes);
            cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &bytes).unwrap();
            assert_eq!(WireFrame::decode(&bytes).unwrap(), frame);
            assert_eq!(
                crate::verify_wire_frame_round_trip(&bytes).unwrap(),
                frame.frame_type.tag()
            );
        }
    }

    #[test]
    fn closed_world_cddl_rejects_every_unregistered_tag() {
        let parsed = cddl_cat::parse_cddl(CONTRACT_CDDL).unwrap();
        assert_eq!(
            cddl_choice_names(&parsed, "operation")
                .iter()
                .map(|name| cddl_array_leading_tag(&parsed, name))
                .collect::<Vec<_>>(),
            CHANGE_BODY_OPERATION_TAGS
        );
        assert_eq!(
            cddl_choice_names(&parsed, "frame")
                .iter()
                .map(|name| cddl_first_generic_uint(&parsed, name))
                .collect::<Vec<_>>(),
            WIRE_PROTOCOL_FRAME_TAGS
        );

        let vectors: Value = serde_json::from_str(CONTRACT_VECTORS).unwrap();
        let change_bytes = hex_to_bytes(
            vectors["operations"][0]["canonical_cbor_hex"]
                .as_str()
                .unwrap(),
        );
        let CborValue::Array(change_template) = decode_canonical(&change_bytes).unwrap() else {
            panic!("change vector must be an array");
        };
        for tag in 0..=255_u64 {
            if CHANGE_BODY_OPERATION_TAGS.contains(&tag) {
                continue;
            }
            let mut change = change_template.clone();
            let CborValue::Array(operations) = &mut change[8] else {
                panic!("change operations must be an array");
            };
            let CborValue::Array(operation) = &mut operations[0] else {
                panic!("operation must be an array");
            };
            operation[0] = CborValue::Int(tag as i128);
            let bytes = encode(&CborValue::Array(change)).unwrap();
            assert!(cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &bytes).is_err());
            assert!(ChangeBody::decode_canonical(&bytes).is_err());
        }

        let frame_bytes =
            hex_to_bytes(vectors["frames"][6]["canonical_cbor_hex"].as_str().unwrap());
        let CborValue::Map(frame_template) = decode_canonical(&frame_bytes).unwrap() else {
            panic!("frame vector must be a map");
        };
        for tag in 0..=255_u64 {
            if WIRE_PROTOCOL_FRAME_TAGS.contains(&tag) {
                continue;
            }
            let mut frame = frame_template.clone();
            let (_, frame_tag) = frame
                .iter_mut()
                .find(|(key, _)| key == &CborValue::Text("frame_type".into()))
                .unwrap();
            *frame_tag = CborValue::Int(tag as i128);
            let bytes = encode(&CborValue::Map(frame)).unwrap();
            assert!(cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &bytes).is_err());
            assert!(WireFrame::decode(&bytes).is_err());
        }
    }

    #[test]
    fn semantic_constraints_close_cddl_representation_gaps() {
        let vectors: Value = serde_json::from_str(CONTRACT_VECTORS).unwrap();
        let merge_bytes = hex_to_bytes(
            vectors["operations"][0]["canonical_cbor_hex"]
                .as_str()
                .unwrap(),
        );
        let CborValue::Array(mut change) = decode_canonical(&merge_bytes).unwrap() else {
            panic!("change vector must be an array");
        };
        change[7] = CborValue::Map(vec![(
            CborValue::Int(5),
            CborValue::Int(i64::MAX as i128 + 1),
        )]);
        let oversized_i64 = encode(&CborValue::Array(change)).unwrap();
        assert!(
            cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &oversized_i64).is_ok()
        );
        assert!(ChangeBody::decode_canonical(&oversized_i64).is_err());

        let insert_bytes = hex_to_bytes(
            vectors["operations"][1]["canonical_cbor_hex"]
                .as_str()
                .unwrap(),
        );
        let CborValue::Array(mut change) = decode_canonical(&insert_bytes).unwrap() else {
            panic!("change vector must be an array");
        };
        let CborValue::Array(operations) = &mut change[8] else {
            panic!("change operations must be an array");
        };
        let CborValue::Array(operation) = &mut operations[0] else {
            panic!("operation must be an array");
        };
        let CborValue::Array(payload) = &mut operation[1] else {
            panic!("insert payload must be an array");
        };
        payload[3] = CborValue::Bytes(vec![0xff]);
        let invalid_utf8 = encode(&CborValue::Array(change)).unwrap();
        assert!(cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &invalid_utf8).is_ok());
        assert!(matches!(
            ChangeBody::decode_canonical(&invalid_utf8),
            Err(CollabError::InvalidUtf8)
        ));

        let binary: Value = serde_json::from_str(BINARY_GOLDENS).unwrap();
        let populated = hex_to_bytes(
            binary["snapshots"][1]["snapshot_blob_hex"]
                .as_str()
                .unwrap(),
        );
        // RM4.5 R2c: the int of a dataset cell is the signed 64-bit range (the `cells` value
        // schema bounds it), so a cell candidate above it is refused by the generic admission.
        let score_key = {
            let key = encode(&CborValue::Array(vec![
                CborValue::Text("row-1".into()),
                CborValue::Text("score".into()),
            ]))
            .unwrap();
            key.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        let oversized_snapshot_i64 = mutate_snapshot_state(&populated, |state| {
            let cells = dataset_cell_registers(state);
            let (_, CborValue::Array(candidates)) = cells
                .iter_mut()
                .find(|(key, _)| key == &CborValue::Text(score_key.clone()))
                .expect("the populated score cell")
            else {
                panic!("a register is an array of candidates");
            };
            let CborValue::Array(candidate) = &mut candidates[0] else {
                panic!("candidate must be an array");
            };
            let CborValue::Array(score_value) = &mut candidate[1] else {
                panic!("value must be a mark-value");
            };
            score_value[1] = CborValue::Int(i64::MAX as i128 + 1);
        });
        assert!(
            cddl_cat::validate_cbor_bytes("snapshot", CONTRACT_CDDL, &oversized_snapshot_i64)
                .is_ok()
        );
        assert!(Snapshot::decode_canonical(&oversized_snapshot_i64).is_err());
    }

    /// Re-encodes `blob` after editing its nested canonical-state map.
    fn mutate_snapshot_state(blob: &[u8], edit: impl FnOnce(&mut CborValue)) -> Vec<u8> {
        let CborValue::Map(mut fields) = decode_canonical(blob).unwrap() else {
            panic!("snapshot must be a map");
        };
        let (_, CborValue::Bytes(state_bytes)) = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("canonical_state".into()))
            .unwrap()
        else {
            panic!("canonical_state must be a byte string");
        };
        let mut state = decode_canonical(state_bytes).unwrap();
        edit(&mut state);
        *state_bytes = encode(&state).unwrap();
        encode(&CborValue::Map(fields)).unwrap()
    }

    /// The cell registers of the first dataset envelope in a canonical state: the entries of
    /// `components[i][7]["cells"]` (RM4.5 R2c: a dataset cell is a `profile_map` register whose key
    /// is the hexadecimal of the canonical CBOR of `[row-id, field-id]`).
    fn dataset_cell_registers(state: &mut CborValue) -> &mut Vec<(CborValue, CborValue)> {
        let CborValue::Map(fields) = state else {
            panic!("canonical state must be a map");
        };
        let (_, CborValue::Array(components)) = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("components".into()))
            .unwrap()
        else {
            panic!("components must be an array");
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
            .expect("dataset envelope");
        let CborValue::Map(durable_state) = &mut envelope[7] else {
            panic!("durable state must be a map");
        };
        let (_, CborValue::Map(cells)) = durable_state
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("cells".into()))
            .unwrap()
        else {
            panic!("cells must be a map");
        };
        cells
    }

    /// ADR-0022 decision 12, rule G3 (RM4.5 review fix F1): the literal negative vectors of the
    /// generic operations are present, and the reference refuses each with the recorded layer and
    /// class and leaves a fresh document as it was. The oracle decides the same vectors from their
    /// bytes (`tools/oracle/verify.py`).
    #[test]
    fn g3_generic_negative_vectors_are_present_and_refused_by_the_reference() {
        let vectors: Value = serde_json::from_str(CONTRACT_REJECTIONS).unwrap();
        for (id, layer, error) in [
            (
                "component-create-definition-not-in-causal-past",
                "semantic",
                Some("UnsupportedComponentVersion"),
            ),
            ("component-create-identity-field", "schema", None),
            (
                "component-set-field-clear-required",
                "semantic",
                Some("InvalidComponentEnvelope"),
            ),
            (
                "component-set-field-key-on-state-field",
                "semantic",
                Some("InvalidComponentEnvelope"),
            ),
            (
                "component-set-field-no-key-on-map-field",
                "semantic",
                Some("InvalidComponentEnvelope"),
            ),
        ] {
            let case = vectors["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == id)
                .unwrap_or_else(|| panic!("G3 vector {id} is missing"));
            assert_eq!(case["rule"], "change-body", "{id}");
            assert_eq!(case["expected_layer"], layer, "{id}");
            let bytes = hex_to_bytes(case["cbor_hex"].as_str().unwrap());
            if layer == "schema" {
                assert!(
                    cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &bytes).is_err(),
                    "{id}: the wire grammar refuses it"
                );
                assert!(ChangeBody::decode_canonical(&bytes).is_err(), "{id}");
                continue;
            }
            assert_eq!(case["stage"], "apply", "{id}");
            assert_eq!(case["expected_error"], error.unwrap(), "{id}");
            assert!(cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &bytes).is_ok());
            ChangeBody::decode_canonical(&bytes)
                .unwrap_or_else(|failure| panic!("{id} must decode: {failure:?}"));
            let mut runtime = DocumentRuntime::new(
                DocumentId::default(),
                ScopeId::default(),
                ActorId::from_bytes([0xee; 16]),
            );
            let before = runtime.state_hash().unwrap();
            assert_eq!(
                runtime.apply_change(&bytes).unwrap_err().code(),
                error.unwrap(),
                "{id}"
            );
            assert_eq!(
                runtime.state_hash().unwrap(),
                before,
                "{id}: the refusal leaves the document as it was"
            );
        }
        let snapshots: Value = serde_json::from_str(SNAPSHOT_REJECTIONS).unwrap();
        let case = |id: &str| {
            snapshots["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == id)
                .unwrap_or_else(|| panic!("snapshot rejection {id} is missing"))
                .clone()
        };
        assert_eq!(
            case("register-not-an-antichain")["expected_error"],
            "InvalidComponentEnvelope"
        );
        let precedence = case("actor-clock-failure-precedes-later-register-candidate-failure");
        assert_eq!(precedence["expected_error"], "InvalidSnapshot");
        assert_eq!(precedence["expected_invariant"], "actor_clock");
    }

    /// RM4.5 review fix F2, item 5 (ADR-0022 rule O1 at snapshot admission): a register candidate
    /// or a placement-log entry that is concurrent with the 129 that created its component is
    /// refused. The two cases are made by the regeneration command from the reference behavior and
    /// decided by the oracle from the bytes; both empty the dependency set of the last actor-clock
    /// entry, so the writer no longer observes the creation.
    #[test]
    fn g3_snapshot_creation_precedence_vectors_are_present_and_refused_by_the_reference() {
        let goldens: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        let rejections: Value = serde_json::from_str(SNAPSHOT_REJECTIONS).unwrap();
        for (id, base_id, error) in [
            (
                "register-candidate-concurrent-with-component-creation",
                "populated-conflict-v4",
                "InvalidComponentEnvelope",
            ),
            (
                "placement-entry-concurrent-with-component-creation",
                "placed-hierarchy-and-lifecycle-v4",
                "InvalidComponentPlacement",
            ),
        ] {
            let case = rejections["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == id)
                .unwrap_or_else(|| panic!("snapshot rejection {id} is missing"));
            assert_eq!(case["base_case"], base_id, "{id}");
            assert_eq!(case["mutation"], "clear-last-dependencies", "{id}");
            assert_eq!(case["expected_error"], error, "{id}");
            let base = goldens["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|golden| golden["id"] == base_id)
                .unwrap();
            let base_bytes = hex_to_bytes(base["snapshot_blob_hex"].as_str().unwrap());
            Snapshot::decode_canonical(&base_bytes).unwrap();
            let bytes = crate::regenerate::snapshot_rejection_bytes(
                &base_bytes,
                case["mutation"].as_str().unwrap(),
            )
            .unwrap();
            assert_eq!(
                Snapshot::decode_canonical(&bytes).unwrap_err().code(),
                error,
                "{id}"
            );
        }
    }

    /// RM4.5 review fix F2, item 6(a): a CDDL rule is defined once. `definition-hash = id32` was
    /// written twice.
    #[test]
    fn cddl_rules_are_defined_once() {
        let mut seen = std::collections::BTreeMap::new();
        for (index, line) in CONTRACT_CDDL.lines().enumerate() {
            let Some((name, rest)) = line.split_once(" = ") else {
                continue;
            };
            let is_rule = !name.is_empty()
                && !name.starts_with([' ', ';'])
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if is_rule && !rest.starts_with('=') {
                if let Some(first) = seen.insert(name.to_string(), index + 1) {
                    panic!(
                        "CDDL rule {name} is defined at lines {first} and {}",
                        index + 1
                    );
                }
            }
        }
        assert!(seen.contains_key("definition-hash"));
        assert!(seen.contains_key("successor-reapply-plan"));
        assert!(seen.contains_key("predecessor-link"));
        assert!(seen.contains_key("seal-link"));
    }

    #[test]
    fn successor_reapply_plan_and_lineage_links_match_their_cddl_rules() {
        use collab_history::{
            decode_successor_reapply_plan, encode_predecessor_link, encode_seal_link,
            encode_successor_reapply_plan, encode_text_anchor_v1, ReapplyBlockRef, ReapplyFieldKey,
            ReapplyIdRef, ReapplyPlacementTarget, ReapplyReference, ReapplySkipReason,
            ReapplySkippedItem, ReapplyStep, ReapplyTextPos, ReapplyTextSpan, SuccessorReapplyPlan,
            SUCCESSOR_REAPPLY_PLAN_VERSION,
        };
        use collab_types::inline_catalog::InlineKind;
        use collab_types::{
            ActorId, AnchorAssociation, AtomId, AtomRef, CanonicalValue, ChangeId, CommentStatus,
            DocumentId, DocumentSeal, KernelStateHash, MarkBoundaryMode, MarkValue, MetadataValue,
            OperationId, PinnedDefinitionKey, PredecessorLink, ScopeId, TextAnchor, TextId,
        };

        let pred_link = PredecessorLink {
            predecessor_document_id: DocumentId::from_bytes([1; 16]),
            predecessor_scope_id: ScopeId::from_bytes([2; 16]),
            predecessor_state_hash: KernelStateHash::from_bytes([3; 32]),
            predecessor_heads: BTreeSet::from([ChangeId::from_bytes([4; 32])]),
        };
        let pred_bytes = encode_predecessor_link(&pred_link).unwrap();
        cddl_cat::validate_cbor_bytes("predecessor-link", CONTRACT_CDDL, &pred_bytes).unwrap();

        let seal_link = DocumentSeal {
            successor_document_id: DocumentId::from_bytes([5; 16]),
            successor_scope_id: ScopeId::from_bytes([6; 16]),
            sealed_state_hash: KernelStateHash::from_bytes([7; 32]),
            sealed_heads: BTreeSet::from([ChangeId::from_bytes([8; 32])]),
        };
        let seal_bytes = encode_seal_link(&seal_link).unwrap();
        cddl_cat::validate_cbor_bytes("seal-link", CONTRACT_CDDL, &seal_bytes).unwrap();

        let op = OperationId::new(ActorId::from_bytes([0xaa; 16]), 1, 0).unwrap();
        let anchor_cbor = encode_text_anchor_v1(&TextAnchor {
            text_id: TextId::from_bytes([0x10; 16]),
            left: AtomRef::Atom(AtomId::new(op, 0)),
            right: AtomRef::End,
            association: AnchorAssociation::AfterConcurrent,
        })
        .unwrap();
        let manifest = CanonicalValue::Map(vec![
            (
                CanonicalValue::Text("slots".into()),
                CanonicalValue::Map(Vec::new()),
            ),
            (
                CanonicalValue::Text("fields".into()),
                CanonicalValue::Map(Vec::new()),
            ),
            (
                CanonicalValue::Text("anchors".into()),
                CanonicalValue::Array(Vec::new()),
            ),
            (
                CanonicalValue::Text("type_id".into()),
                CanonicalValue::Text("app.custom-box".into()),
            ),
            (
                CanonicalValue::Text("commands".into()),
                CanonicalValue::Array(Vec::new()),
            ),
            (
                CanonicalValue::Text("capabilities".into()),
                CanonicalValue::Array(Vec::new()),
            ),
            (
                CanonicalValue::Text("state_profile".into()),
                CanonicalValue::Text("core.generic.v1".into()),
            ),
            (
                CanonicalValue::Text("schema_version".into()),
                CanonicalValue::Int(1),
            ),
            (
                CanonicalValue::Text("manifest_format".into()),
                CanonicalValue::Int(1),
            ),
            (
                CanonicalValue::Text("migration_policy".into()),
                CanonicalValue::Text("explicit_only".into()),
            ),
        ]);

        let plan = SuccessorReapplyPlan {
            plan_format_version: SUCCESSOR_REAPPLY_PLAN_VERSION,
            predecessor_document_id: DocumentId::from_bytes([1; 16]),
            predecessor_scope_id: ScopeId::from_bytes([2; 16]),
            predecessor_state_hash: KernelStateHash::from_bytes([3; 32]),
            successor_document_id: DocumentId::from_bytes([5; 16]),
            successor_scope_id: ScopeId::from_bytes([6; 16]),
            source_change_ids: vec![ChangeId::from_bytes([9; 32])],
            steps: vec![
                ReapplyStep::AppendRegistryDefinitions {
                    definitions: vec![manifest],
                },
                ReapplyStep::CreateRootText,
                ReapplyStep::CreateComponent {
                    definition: PinnedDefinitionKey {
                        type_id: "app.custom-box".into(),
                        schema_version: 1,
                        definition_hash: [0x55; 32],
                    },
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::from([(
                        "ref".to_owned(),
                        ReapplyReference {
                            target_scope: ScopeId::from_bytes([6; 16]),
                            target_component: ReapplyIdRef::Concrete([0x20; 16]),
                        },
                    )]),
                },
                ReapplyStep::InsertText {
                    text: ReapplyIdRef::Concrete([0x10; 16]),
                    pos: ReapplyTextPos::SeedAnchor {
                        intra_gap_offset: 1,
                        anchor_cbor,
                    },
                    content: "hi".into(),
                },
                ReapplyStep::DeleteText {
                    text: ReapplyIdRef::Created {
                        step_index: 1,
                        slot: 0,
                    },
                    span: ReapplyTextSpan {
                        start: ReapplyTextPos::Scalar(0),
                        end: ReapplyTextPos::Scalar(1),
                    },
                },
                ReapplyStep::SetMark {
                    text: ReapplyIdRef::Concrete([0x10; 16]),
                    span: ReapplyTextSpan {
                        start: ReapplyTextPos::Scalar(0),
                        end: ReapplyTextPos::Scalar(2),
                    },
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Fixed,
                },
                ReapplyStep::ClearMark {
                    text: ReapplyIdRef::Concrete([0x10; 16]),
                    span: ReapplyTextSpan {
                        start: ReapplyTextPos::Scalar(0),
                        end: ReapplyTextPos::Scalar(2),
                    },
                    key: "core.bold".into(),
                    boundary_mode: MarkBoundaryMode::Expanding,
                },
                ReapplyStep::CreateComment {
                    text: ReapplyIdRef::Concrete([0x10; 16]),
                    span: ReapplyTextSpan {
                        start: ReapplyTextPos::Scalar(0),
                        end: ReapplyTextPos::Scalar(2),
                    },
                    body: "note".into(),
                    created_by: MetadataValue::Text("bob".into()),
                    quoted_context: None,
                },
                ReapplyStep::SetField {
                    component: ReapplyIdRef::Created {
                        step_index: 2,
                        slot: 0,
                    },
                    field: "cell_attributes".into(),
                    key: ReapplyFieldKey::Column(ReapplyIdRef::Concrete([0x21; 16])),
                    value: MarkValue::Clear,
                },
                ReapplyStep::AttachComponent {
                    component: ReapplyIdRef::Created {
                        step_index: 2,
                        slot: 0,
                    },
                    target: ReapplyPlacementTarget::CellSlot {
                        parent: ReapplyIdRef::Concrete([0x20; 16]),
                        key: ReapplyIdRef::Concrete([0x21; 16]),
                    },
                    before: ReapplyBlockRef::Start,
                    after: ReapplyBlockRef::End,
                },
                ReapplyStep::MoveComponent {
                    component: ReapplyIdRef::Concrete([0x20; 16]),
                    target: ReapplyPlacementTarget::ScopeRoot,
                    before: ReapplyBlockRef::Start,
                    after: ReapplyBlockRef::End,
                },
                ReapplyStep::DetachComponent {
                    component: ReapplyIdRef::Concrete([0x20; 16]),
                },
                ReapplyStep::TombstoneComponent {
                    component: ReapplyIdRef::Concrete([0x20; 16]),
                },
                ReapplyStep::RestoreComponent {
                    component: ReapplyIdRef::Concrete([0x20; 16]),
                    target: ReapplyPlacementTarget::ComponentSlot {
                        parent: ReapplyIdRef::Created {
                            step_index: 2,
                            slot: 0,
                        },
                        slot: "content".into(),
                    },
                    before: ReapplyBlockRef::Start,
                    after: ReapplyBlockRef::End,
                },
                ReapplyStep::InsertInline {
                    text: ReapplyIdRef::Concrete([0x10; 16]),
                    pos: ReapplyTextPos::Scalar(0),
                    kind: InlineKind::Mention,
                    value: CanonicalValue::Map(vec![(
                        CanonicalValue::Text("ref".into()),
                        CanonicalValue::Text("user:1".into()),
                    )]),
                },
                ReapplyStep::AppendComment {
                    comment: ReapplyIdRef::Created {
                        step_index: 7,
                        slot: 0,
                    },
                    body: "ack".into(),
                    author: MetadataValue::Text("alice".into()),
                },
                ReapplyStep::SetCommentStatus {
                    comment: ReapplyIdRef::Created {
                        step_index: 7,
                        slot: 0,
                    },
                    status: CommentStatus::Open,
                },
            ],
            skipped: vec![ReapplySkippedItem {
                source_index: 0,
                operation_index: Some(1),
                reason: ReapplySkipReason::TargetTombstoned,
                detail: "tombstoned".into(),
            }],
        };
        let plan_bytes = encode_successor_reapply_plan(&plan).unwrap();
        cddl_cat::validate_cbor_bytes("successor-reapply-plan", CONTRACT_CDDL, &plan_bytes)
            .unwrap();
        assert_eq!(decode_successor_reapply_plan(&plan_bytes).unwrap(), plan);

        // Unknown step tag 14 (host-transaction tag, never a reapply-step) is rejected by both CDDL and Rust.
        let bad_step = collab_codec::encode(&collab_codec::CborValue::Array(vec![
            collab_codec::CborValue::Int(1),
            collab_codec::CborValue::Bytes(vec![1; 16]),
            collab_codec::CborValue::Bytes(vec![2; 16]),
            collab_codec::CborValue::Bytes(vec![3; 32]),
            collab_codec::CborValue::Bytes(vec![5; 16]),
            collab_codec::CborValue::Bytes(vec![6; 16]),
            collab_codec::CborValue::Array(Vec::new()),
            collab_codec::CborValue::Array(vec![collab_codec::CborValue::Array(vec![
                collab_codec::CborValue::Int(14),
                collab_codec::CborValue::Array(Vec::new()),
            ])]),
            collab_codec::CborValue::Array(Vec::new()),
        ]))
        .unwrap();
        assert!(
            cddl_cat::validate_cbor_bytes("successor-reapply-plan", CONTRACT_CDDL, &bad_step)
                .is_err()
        );
        assert!(decode_successor_reapply_plan(&bad_step).is_err());
    }

    /// RM4.8 (K1c3): no command vector is superseded any more. The comment-create vector is verified
    /// from its recorded post-state like every other command vector, and the oracle table and the README
    /// both say so.
    #[test]
    fn oracle_and_readme_label_no_command_vector_superseded() {
        let families = include_str!("../../../../tools/oracle/families.py");
        let table = families
            .split("SUPERSEDED_COMMANDS = {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("the oracle keeps the table of superseded commands");
        let entries: Vec<&str> = table
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with('"'))
            .collect();
        assert!(entries.is_empty(), "{entries:?}");
        let readme = include_str!("../../../../tests/conformance/vectors/README.md");
        assert!(
            !readme.contains("stays superseded")
                && !readme.contains("superseded: removed or regenerated by RM4.8"),
            "the README still labels a command vector superseded"
        );
        assert!(
            !readme.contains("deferred, RM4.7") && !readme.contains("DEFERRED to RM4.7"),
            "the README still labels an item deferred to RM4.7"
        );
        assert!(!families.contains("superseded: removed or regenerated by RM4.5"));
        assert!(!readme.contains("superseded: removed or regenerated by RM4.5"));
    }

    /// RM4.5 review fix F2, item 6(d) and (e): SPEC-003 does not say that a creation seeds a
    /// placement (ADR-0022 decision 8.1 removed that), and SPEC-006 does not say that created
    /// identities are still pending RM4.5 R4 (the commit result lists them).
    #[test]
    fn specs_state_the_final_placement_and_identity_rules() {
        let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let component_model = flat(include_str!(
            "../../../../specs/003-document-component-model.md"
        ));
        assert!(!component_model.contains("placement that their creation seeds"));
        assert!(component_model.contains("explicit `128` `Attach`"));
        let transactions = flat(include_str!(
            "../../../../specs/006-transactions-commands-patches.md"
        ));
        assert!(!transactions.contains("until the commit result lists created identities"));
        assert!(!transactions.contains("(RM4.5 R4)"));
        assert!(transactions.contains("commit result lists the identities"));
    }

    #[test]
    fn unsupported_profile_131_is_refused_at_apply_not_on_the_wire() {
        // RM4.4 run 7 (planner ruling): the change decodes, and admission refuses the profile
        // the runtime does not execute (rule R-f step 2) with UnsupportedStateProfile.
        let vectors: Value = serde_json::from_str(CONTRACT_REJECTIONS).unwrap();
        let case = vectors["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "unsupported-profile-131")
            .expect("unsupported-profile-131 must be a contract rejection");
        assert_eq!(case["rule"], "change-body");
        assert_eq!(case["artifact_version"], 2);
        assert_eq!(case["expected_layer"], "semantic");
        assert_eq!(case["expected_error"], "UnsupportedStateProfile");
        assert_eq!(case["stage"], "apply");
        let bytes = hex_to_bytes(case["cbor_hex"].as_str().unwrap());
        assert!(cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &bytes).is_ok());
        ChangeBody::decode_canonical(&bytes).expect("the 131 with an unexecuted profile decodes");
        let mut runtime = DocumentRuntime::new(
            DocumentId::default(),
            ScopeId::default(),
            ActorId::from_bytes([0xee; 16]),
        );
        assert_eq!(
            runtime.apply_change(&bytes).unwrap_err().code(),
            "UnsupportedStateProfile"
        );
    }

    #[test]
    fn literal_contract_rejections_fail_at_the_declared_layer() {
        let vectors: Value = serde_json::from_str(CONTRACT_REJECTIONS).unwrap();
        for vector in vectors["cases"].as_array().unwrap() {
            let id = vector["id"].as_str().unwrap();
            let rule = vector["rule"].as_str().unwrap();
            let layer = vector["expected_layer"].as_str().unwrap();
            let version = vector["artifact_version"].as_u64().unwrap();
            let bytes = hex_to_bytes(vector["cbor_hex"].as_str().unwrap());
            match layer {
                "canonical" => {
                    assert!(decode_canonical(&bytes).is_err(), "rejection {id}");
                    match rule {
                        "change-body" => assert!(ChangeBody::decode_canonical(&bytes).is_err()),
                        "frame" => assert!(WireFrame::decode(&bytes).is_err()),
                        "snapshot" => assert!(Snapshot::decode_canonical(&bytes).is_err()),
                        "text-anchor" => assert!(decode_text_anchor(version, &bytes).is_err()),
                        other => panic!("unhandled canonical rule {other}"),
                    }
                }
                "schema" => {
                    assert!(
                        cddl_cat::validate_cbor_bytes(rule, CONTRACT_CDDL, &bytes).is_err(),
                        "rejection {id}"
                    );
                    match rule {
                        "change-body" => assert!(ChangeBody::decode_canonical(&bytes).is_err()),
                        "frame" => assert!(WireFrame::decode(&bytes).is_err()),
                        "snapshot" => assert!(Snapshot::decode_canonical(&bytes).is_err()),
                        "text-anchor" => assert!(decode_text_anchor(version, &bytes).is_err()),
                        other => panic!("unhandled rejection rule {other}"),
                    }
                }
                "semantic" => {
                    assert!(cddl_cat::validate_cbor_bytes(rule, CONTRACT_CDDL, &bytes).is_ok());
                    // Stage apply (RM4.4 run 6): the change decodes, and the registry rule of the
                    // operation 131 refuses it when a runtime applies it.
                    if vector.get("stage").and_then(Value::as_str) == Some("apply") {
                        ChangeBody::decode_canonical(&bytes)
                            .unwrap_or_else(|error| panic!("{id} must decode: {error:?}"));
                        let mut runtime = DocumentRuntime::new(
                            DocumentId::default(),
                            ScopeId::default(),
                            ActorId::from_bytes([0xee; 16]),
                        );
                        let error = runtime.apply_change(&bytes).unwrap_err();
                        assert_eq!(
                            error.code(),
                            vector["expected_error"].as_str().unwrap(),
                            "{id}"
                        );
                        continue;
                    }
                    let error = match rule {
                        "change-body" => ChangeBody::decode_canonical(&bytes).unwrap_err(),
                        "snapshot" => Snapshot::decode_canonical(&bytes).unwrap_err(),
                        other => panic!("unhandled semantic rule {other}"),
                    };
                    match vector["expected_error"].as_str().unwrap() {
                        "InvalidUtf8" => assert_eq!(error, CollabError::InvalidUtf8),
                        // RM4.7 T2: a value outside the schema of its inline kind, refused with
                        // the one class of the text catalogs.
                        "InvalidRange" => assert_eq!(error, CollabError::InvalidRange),
                        "Codec" => assert!(matches!(error, CollabError::Codec(_))),
                        "Structural" => assert!(matches!(error, CollabError::Structural(_))),
                        // RM4.5 R2c: the cell of a dataset is a generic register, whose admission
                        // gives the envelope class.
                        "InvalidComponentEnvelope" => assert_eq!(
                            error,
                            CollabError::ComponentKernel(
                                collab_types::ComponentKernelError::InvalidEnvelope
                            )
                        ),
                        other => panic!("unhandled semantic error {other} for {id}"),
                    }
                }
                "malformed" => {
                    assert!(cddl_cat::validate_cbor_bytes(rule, CONTRACT_CDDL, &bytes).is_err());
                    assert!(decode_canonical(&bytes).is_err());
                    match rule {
                        "change-body" => assert!(ChangeBody::decode_canonical(&bytes).is_err()),
                        "frame" => assert!(WireFrame::decode(&bytes).is_err()),
                        "snapshot" => assert!(Snapshot::decode_canonical(&bytes).is_err()),
                        "text-anchor" => assert!(decode_text_anchor(version, &bytes).is_err()),
                        other => panic!("unhandled malformed rule {other}"),
                    }
                }
                "version" => match rule {
                    "change-body" => assert!(matches!(
                        ChangeBody::decode_canonical(&bytes),
                        Err(CollabError::UnsupportedArtifactVersion {
                            artifact: ArtifactKind::ChangeBody,
                            ..
                        })
                    )),
                    "frame" => assert!(matches!(
                        WireFrame::decode(&bytes),
                        Err(collab_ws::WsRelayError::Artifact(
                            CollabError::UnsupportedArtifactVersion {
                                artifact: ArtifactKind::SyncProtocolFrame,
                                ..
                            }
                        ))
                    )),
                    "snapshot" => assert!(matches!(
                        Snapshot::decode_canonical(&bytes),
                        Err(CollabError::UnsupportedArtifactVersion {
                            artifact: ArtifactKind::SnapshotBlob,
                            ..
                        })
                    )),
                    "text-anchor" => assert!(matches!(
                        decode_text_anchor(version, &bytes),
                        Err(CollabError::UnsupportedArtifactVersion {
                            artifact: ArtifactKind::TextAnchor,
                            ..
                        })
                    )),
                    other => panic!("unhandled version rule {other}"),
                },
                other => panic!("unhandled rejection layer {other}"),
            }
        }
    }

    fn json_u64_array(value: &Value) -> Vec<u64> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_u64().unwrap())
            .collect()
    }

    fn cddl_choice_names(cddl: &cddl_cat::ast::Cddl, rule_name: &str) -> Vec<String> {
        use cddl_cat::ast::{RuleVal, Type1, Type2};
        let rule = cddl
            .rules
            .iter()
            .find(|rule| rule.name == rule_name)
            .unwrap();
        let RuleVal::AssignType(cddl_cat::ast::Type(choices)) = &rule.val else {
            panic!("{rule_name} must be a type rule");
        };
        choices
            .iter()
            .map(|choice| match choice {
                Type1::Simple(Type2::Typename(name)) => name.name.clone(),
                _ => panic!("{rule_name} choices must be named rules"),
            })
            .collect()
    }

    fn cddl_array_leading_tag(cddl: &cddl_cat::ast::Cddl, rule_name: &str) -> u64 {
        use cddl_cat::ast::{GrpEntVal, MemberKeyVal, RuleVal, Type1, Type2, Value};
        let rule = cddl
            .rules
            .iter()
            .find(|rule| rule.name == rule_name)
            .unwrap();
        let RuleVal::AssignType(cddl_cat::ast::Type(choices)) = &rule.val else {
            panic!("{rule_name} must be a type rule");
        };
        let Type1::Simple(Type2::Array(group)) = &choices[0] else {
            panic!("{rule_name} must begin with an array");
        };
        let GrpEntVal::Member(member) = &group.0[0].0[0].val else {
            panic!("{rule_name} first entry must be a member");
        };
        assert!(
            member.key.is_none()
                || matches!(member.key.as_ref().unwrap().val, MemberKeyVal::Bareword(_))
        );
        let cddl_cat::ast::Type(values) = &member.value;
        match &values[0] {
            Type1::Simple(Type2::Value(Value::Uint(tag))) => *tag,
            _ => panic!("{rule_name} must begin with a literal uint tag"),
        }
    }

    fn cddl_first_generic_uint(cddl: &cddl_cat::ast::Cddl, rule_name: &str) -> u64 {
        use cddl_cat::ast::{RuleVal, Type1, Type2, Value};
        let rule = cddl
            .rules
            .iter()
            .find(|rule| rule.name == rule_name)
            .unwrap();
        let RuleVal::AssignType(cddl_cat::ast::Type(choices)) = &rule.val else {
            panic!("{rule_name} must be a type rule");
        };
        let Type1::Simple(Type2::Typename(name)) = &choices[0] else {
            panic!("{rule_name} must instantiate frame-envelope");
        };
        assert_eq!(name.name, "frame-envelope");
        match &name.generic_args[0] {
            Type1::Simple(Type2::Value(Value::Uint(tag))) => *tag,
            _ => panic!("{rule_name} must use a literal uint frame tag"),
        }
    }

    fn assert_operation_semantics(id: &str, operation: &Operation) {
        match (id, operation) {
            ("merge-barrier", Operation::MergeBarrier) => {}
            ("root-text-create", Operation::RootTextCreate) => {
                // Operation 36 (ADR-0022 decision 2.3): the payload is empty and carries no
                // identity; the root text is the derivation of the operation id.
            }
            ("component-create", Operation::ComponentCreate(create)) => {
                // Operation 129 (ADR-0022 decision 2): the payload carries a pinned key, initial
                // fields, and references, and no identity or owned-resources element.
                assert_eq!(create.definition.type_id, "com.example.card");
                assert_eq!(create.definition.schema_version, 1);
                assert_eq!(
                    create.initial_fields.get("title"),
                    Some(&CanonicalValue::Text("Hello".into()))
                );
                assert!(create.references.is_empty());
            }
            ("component-set-field", Operation::ComponentSetField(set)) => {
                // Operation 130 (ADR-0022 decision 3): a keyed profile_map write of a Set value.
                assert_eq!(
                    set.component_id,
                    collab_types::ComponentId::from_bytes([4; 16])
                );
                assert_eq!(set.field, "tags");
                assert_eq!(set.key.as_deref(), Some("urgent"));
                assert_eq!(
                    set.value,
                    collab_types::MarkValue::Set(CanonicalValue::Int(3))
                );
            }
            ("registry-append", Operation::RegistryAppend(value)) => {
                // Operation 131 (ADR-0022 rule R-f): one re-expressed alias definition whose
                // key is the alias key, carried by this change of the fixed generator actor.
                assert_eq!(value.definitions.len(), 1);
                let manifest = match &value.definitions[0] {
                    CanonicalValue::Map(entries) => entries,
                    other => panic!("131 definition must be a map, got {other:?}"),
                };
                let field = |name: &str| {
                    manifest
                        .iter()
                        .find(|(key, _)| *key == CanonicalValue::Text(name.into()))
                        .map(|(_, value)| value.clone())
                };
                assert_eq!(
                    field("type_id"),
                    Some(CanonicalValue::Text("example.chart-view".into()))
                );
                assert_eq!(field("schema_version"), Some(CanonicalValue::Int(1)));
            }
            ("text-insert-inline", Operation::TextInsertInline(value)) => {
                // Operation 35 (ADR-0024 decision 1): a mention with a label, at the start of the
                // text, whose payload is the closed schema of the kind.
                assert_eq!(value.text_id, TextId::from_bytes([4; 16]));
                assert_eq!(
                    (value.left_origin, value.right_origin),
                    (AtomRef::Start, AtomRef::End)
                );
                assert_eq!(
                    value.kind,
                    collab_types::inline_catalog::InlineKind::Mention
                );
                assert_eq!(
                    value.value,
                    CanonicalValue::Map(vec![
                        (
                            CanonicalValue::Text("ref".into()),
                            CanonicalValue::Text("user:1".into())
                        ),
                        (
                            CanonicalValue::Text("label".into()),
                            CanonicalValue::Text("Ada".into())
                        ),
                    ])
                );
            }
            ("text-insert-run", Operation::TextInsertRun(value)) => {
                assert_eq!(value.text_id, TextId::from_bytes([4; 16]));
                assert_eq!(
                    (value.left_origin, value.right_origin),
                    (AtomRef::Start, AtomRef::End)
                );
                assert_eq!(value.utf8, b"A");
            }
            ("text-delete-atoms", Operation::TextDeleteAtoms(value)) => {
                assert_eq!(value.text_id, TextId::from_bytes([4; 16]));
                assert_eq!(value.intervals.len(), 1);
                assert_eq!(
                    (
                        value.intervals[0].start_scalar,
                        value.intervals[0].scalar_count
                    ),
                    (0, 1)
                );
                assert_eq!(
                    value.intervals[0].run_id,
                    OperationId::new(ActorId::from_bytes([3; 16]), 1, 0).unwrap()
                );
            }
            ("text-mark-span", Operation::TextMarkSpan(value)) => {
                let expected_start = TextAnchor {
                    text_id: TextId::from_bytes([4; 16]),
                    left: AtomRef::Start,
                    right: AtomRef::End,
                    association: AnchorAssociation::AfterConcurrent,
                };
                assert_eq!(value.key, "core.bold");
                assert_eq!(value.text_id, expected_start.text_id);
                assert_eq!(value.start, expected_start);
                assert_eq!(
                    value.end,
                    TextAnchor {
                        association: AnchorAssociation::BeforeConcurrent,
                        ..expected_start
                    }
                );
                assert_eq!(
                    value.value,
                    collab_types::MarkValue::Set(CanonicalValue::Bool(true))
                );
                assert_eq!(value.boundary_mode, MarkBoundaryMode::Fixed);
                assert_eq!(
                    (
                        value.explicit_start_association,
                        value.explicit_end_association
                    ),
                    (None, None)
                );
            }
            ("comment-create", Operation::CommentCreate(value)) => {
                // ADR-0022 rule I1: the payload carries no identity.
                let start = TextAnchor {
                    text_id: TextId::from_bytes([4; 16]),
                    left: AtomRef::Start,
                    right: AtomRef::End,
                    association: AnchorAssociation::AfterConcurrent,
                };
                let end = TextAnchor {
                    association: AnchorAssociation::BeforeConcurrent,
                    ..start
                };
                assert_eq!(
                    value,
                    &collab_types::CommentCreate {
                        anchor: collab_types::TextRange { start, end },
                        status: collab_types::CommentStatus::Open,
                        message: collab_types::CommentMessage {
                            author: collab_types::MetadataValue::Text("agent".into()),
                            body: "note".into(),
                        },
                        quoted_context: None,
                        created_by: collab_types::MetadataValue::Text("agent".into()),
                    }
                );
            }
            ("comment-append-message", Operation::CommentAppendMessage(value)) => {
                assert_eq!(
                    value,
                    &collab_types::CommentAppendMessage {
                        comment_id: collab_types::CommentId::from_bytes([7; 16]),
                        message: collab_types::CommentMessage {
                            author: collab_types::MetadataValue::Text("agent".into()),
                            body: "reply".into(),
                        },
                    }
                );
            }
            ("comment-set-status", Operation::CommentSetStatus(value)) => {
                assert_eq!(
                    value,
                    &collab_types::CommentSetStatus {
                        comment_id: collab_types::CommentId::from_bytes([7; 16]),
                        status: collab_types::CommentStatus::Resolved,
                    }
                );
            }
            ("component-placement", Operation::ComponentPlacement(value)) => {
                assert_eq!(
                    value.component_id,
                    collab_types::ComponentId::from_bytes([9; 16])
                );
                assert_eq!(
                    value.action,
                    collab_types::PlacementAction::Attach {
                        target: collab_types::PlacementTarget::ScopeRoot,
                        before: collab_types::BlockRef::Start,
                        after: collab_types::BlockRef::End,
                    }
                );
            }
            ("scope-policy-set", Operation::ScopePolicySet(policy)) => {
                assert_eq!(policy, &crate::regenerate::sample_scope_policy());
            }
            _ => panic!("vector {id} does not match its expected operation"),
        }
    }

    fn assert_frame_semantics(id: &str, frame: &WireFrame) {
        assert_eq!(frame.protocol_version, collab_ws::WIRE_PROTOCOL_VERSION);
        let expected_session = if id == "client-open" {
            ActorId::from_bytes([0; 16])
        } else {
            ActorId::from_bytes([9; 16])
        };
        assert_eq!(frame.session_id, expected_session, "frame {id} session_id");
        assert_eq!(
            frame.document_id,
            collab_types::DocumentId::from_bytes([1; 16])
        );
        assert_eq!(
            frame.scope_id,
            Some(collab_types::ScopeId::from_bytes([2; 16]))
        );
        let expected_request_id = match id {
            "client-open"
            | "server-open"
            | "command-request"
            | "command-response"
            | "read-request"
            | "read-response"
            | "version-summary"
            | "catch-up-batch"
            | "snapshot-start"
            | "snapshot-chunk"
            | "seal-request"
            | "lineage-request"
            | "scope-lineage"
            | "plan-reapply-request"
            | "plan-reapply-response" => Some(1),
            _ => None,
        };
        assert_eq!(
            frame.request_id, expected_request_id,
            "frame {id} request_id"
        );
        assert_eq!(frame.checksum, None, "frame {id} checksum");
        let registry = collab_types::ComponentRegistryIdentity {
            hash: collab_types::ComponentRegistryHash::from_bytes(
                collab_snapshot::kernel::official_registry_sha256(),
            ),
        };
        let (change_body, canonical_state, snapshot_blob) = collab_ws::EXECUTABLE_ARTIFACT_TUPLE;
        match (id, &frame.payload) {
            ("client-hello", collab_ws::FramePayload::ClientHello(hello)) => {
                assert_eq!(
                    *hello,
                    collab_ws::ClientHello {
                        max_frame_bytes: 1024,
                        presence: true,
                        change_body_versions: vec![change_body],
                        canonical_state_epochs: vec![canonical_state],
                        snapshot_blob_versions: vec![snapshot_blob],
                        official_registry: registry,
                        state_profiles: collab_ws::supported_state_profiles(),
                        device_id: None,
                    }
                );
            }
            ("server-hello", collab_ws::FramePayload::ServerHello(hello)) => {
                assert_eq!(
                    *hello,
                    collab_ws::ServerHello {
                        max_frame_bytes: 1024,
                        presence: true,
                        change_body_version: change_body,
                        canonical_state_epoch: canonical_state,
                        snapshot_blob_version: snapshot_blob,
                        state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
                        official_registry: registry,
                        // Rule H5 (RM4.5 R2c): a ServerHello advertises the profiles of the room's
                        // registry, here the official one. They are a subset of the executed set that
                        // a ClientHello advertises (rule H1); here the two sets are equal.
                        state_profiles: collab_snapshot::kernel::ComponentRegistry::official()
                            .state_profile_ids()
                            .into_iter()
                            .map(str::to_owned)
                            .collect(),
                        assigned_actor_id: None,
                    }
                );
            }
            (
                "change-batch",
                collab_ws::FramePayload::ChangeBatch {
                    changes,
                    client_operation_id,
                },
            ) => {
                assert!(changes.is_empty());
                assert!(client_operation_id.is_none());
            }
            (
                "ack",
                collab_ws::FramePayload::Ack {
                    durable_ids,
                    existing_ids,
                },
            ) => {
                assert_eq!(durable_ids, &[ChangeId::from_bytes([11; 32])]);
                assert!(existing_ids.is_empty());
            }
            ("nack", collab_ws::FramePayload::Nack(nack)) => {
                assert_eq!(*nack, collab_ws::Nack::new("Rejected", "invalid"));
            }
            ("presence-update", collab_ws::FramePayload::PresenceUpdate { sequence: 1, body }) => {
                assert_eq!(body, b"cursor")
            }
            ("ping", collab_ws::FramePayload::Ping)
            | ("pong", collab_ws::FramePayload::Pong)
            | ("close", collab_ws::FramePayload::Close) => {}
            ("client-open", collab_ws::FramePayload::ClientOpen(open)) => {
                assert_eq!(
                    *open,
                    collab_ws::ClientOpen {
                        max_frame_bytes: 1024,
                        presence: true,
                        device_id: None,
                        actor_mode: collab_ws::ThinActorMode::SessionActor,
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::client_open(
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        1024,
                        true,
                    )
                );
            }
            ("server-open", collab_ws::FramePayload::ServerOpen(open)) => {
                assert_eq!(
                    *open,
                    collab_ws::ServerOpen {
                        max_frame_bytes: 1024,
                        presence: true,
                        state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
                        registry_keys: collab_snapshot::kernel::ComponentRegistry::official()
                            .keys_cbor()
                            .unwrap(),
                    }
                );
            }
            ("command-request", collab_ws::FramePayload::CommandRequest(request)) => {
                let expected_command_bytes =
                    collab_history::encode_host_step(&collab_types::Command::CreateRootText)
                        .unwrap();
                assert_eq!(
                    *request,
                    collab_ws::CommandRequest::Execute {
                        command_bytes: expected_command_bytes.clone(),
                        undoable: true,
                        undo_group: Some("typing".into()),
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::command_execute(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        expected_command_bytes,
                        true,
                        Some("typing".into()),
                    )
                );
            }
            ("command-response", collab_ws::FramePayload::CommandResponse(response)) => {
                assert_eq!(
                    *response,
                    collab_ws::CommandResponse {
                        change_id: Some(ChangeId::from_bytes([11; 32])),
                        state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
                        patches: collab_types::Patch::encode_list_v1(&[]).unwrap(),
                        created: collab_history::encode_created_identities(&[
                            collab_types::CreatedIdentity::RootText(
                                collab_types::TextId::from_bytes([4; 16])
                            )
                        ])
                        .unwrap(),
                        can_undo: true,
                        can_redo: false,
                    }
                );
            }
            ("read-request", collab_ws::FramePayload::ReadRequest(request)) => {
                let expected_query_bytes =
                    collab_history::encode_read_query(&collab_history::ReadQuery::RootTexts)
                        .unwrap();
                assert_eq!(
                    *request,
                    collab_ws::ReadRequest::Query {
                        query_bytes: expected_query_bytes.clone(),
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::read_query(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        expected_query_bytes,
                    )
                );
            }
            ("read-response", collab_ws::FramePayload::ReadResponse(response)) => {
                assert_eq!(
                    *response,
                    collab_ws::ReadResponse {
                        state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
                        view_bytes: encode(&CborValue::Array(vec![CborValue::Bytes(
                            [4; 16].to_vec()
                        )]))
                        .unwrap(),
                        ingest_cursor: None,
                        log_id: None,
                        global_feed_cursor: None,
                    }
                );
            }
            ("patch-push", collab_ws::FramePayload::PatchPush(push)) => {
                assert_eq!(
                    *push,
                    collab_ws::PatchPush {
                        change_ids: vec![ChangeId::from_bytes([11; 32])],
                        state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
                        patches: collab_types::Patch::encode_list_v1(&[]).unwrap(),
                    }
                );
            }
            ("version-summary", collab_ws::FramePayload::VersionSummary(summary)) => {
                assert_eq!(
                    *summary,
                    collab_ws::VersionSummary {
                        mode: collab_ws::CatchUpMode::Auto,
                        actor_max: vec![(ActorId::from_bytes([3; 16]), 1)],
                        heads: vec![ChangeId::from_bytes([11; 32])],
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::version_summary(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        collab_ws::CatchUpMode::Auto,
                        vec![(ActorId::from_bytes([3; 16]), 1)],
                        vec![ChangeId::from_bytes([11; 32])],
                    )
                );
            }
            ("catch-up-batch", collab_ws::FramePayload::CatchUpBatch(batch)) => {
                assert_eq!(
                    *batch,
                    collab_ws::CatchUpBatch {
                        changes: Vec::new(),
                        done: true,
                        state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::catch_up_batch(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        Vec::new(),
                        true,
                        collab_types::KernelStateHash::from_bytes([10; 32]),
                    )
                );
            }
            ("snapshot-start", collab_ws::FramePayload::SnapshotStart(start)) => {
                assert_eq!(
                    *start,
                    collab_ws::SnapshotStart {
                        generation: 1,
                        snapshot_blob_hash: collab_types::SnapshotBlobHash::from_bytes([12; 32]),
                        total_bytes: 64,
                        state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::snapshot_start(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        1,
                        collab_types::SnapshotBlobHash::from_bytes([12; 32]),
                        64,
                        collab_types::KernelStateHash::from_bytes([10; 32]),
                    )
                );
            }
            ("snapshot-chunk", collab_ws::FramePayload::SnapshotChunk(chunk)) => {
                assert_eq!(
                    *chunk,
                    collab_ws::SnapshotChunk {
                        offset: 0,
                        data: b"chunk".to_vec(),
                        done: true,
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::snapshot_chunk(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        0,
                        b"chunk".to_vec(),
                        true,
                    )
                );
            }
            ("seal-request", collab_ws::FramePayload::SealRequest(request)) => {
                assert_eq!(
                    *request,
                    collab_ws::SealRequest {
                        successor_document_id: collab_types::DocumentId::from_bytes([13; 16]),
                        successor_scope_id: collab_types::ScopeId::from_bytes([14; 16]),
                        expected_state_hash: None,
                        expected_cursor: None,
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::seal_request(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        collab_types::DocumentId::from_bytes([13; 16]),
                        collab_types::ScopeId::from_bytes([14; 16]),
                    )
                );
            }
            ("lineage-request", collab_ws::FramePayload::LineageRequest) => {
                assert_eq!(
                    *frame,
                    WireFrame::lineage_request(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                    )
                );
            }
            ("scope-lineage", collab_ws::FramePayload::ScopeLineage(lineage)) => {
                let expected_predecessor = collab_types::PredecessorLink {
                    predecessor_document_id: collab_types::DocumentId::from_bytes([15; 16]),
                    predecessor_scope_id: collab_types::ScopeId::from_bytes([16; 16]),
                    predecessor_state_hash: collab_types::KernelStateHash::from_bytes([17; 32]),
                    predecessor_heads: BTreeSet::from([ChangeId::from_bytes([18; 32])]),
                };
                let expected_seal = collab_types::DocumentSeal {
                    successor_document_id: collab_types::DocumentId::from_bytes([13; 16]),
                    successor_scope_id: collab_types::ScopeId::from_bytes([14; 16]),
                    sealed_state_hash: collab_types::KernelStateHash::from_bytes([10; 32]),
                    sealed_heads: BTreeSet::from([
                        ChangeId::from_bytes([11; 32]),
                        ChangeId::from_bytes([19; 32]),
                    ]),
                };
                assert_eq!(
                    *lineage,
                    collab_ws::ScopeLineage {
                        predecessor: Some(expected_predecessor.clone()),
                        seal: Some(expected_seal.clone()),
                        successor_id_map: None,
                    }
                );
                assert_eq!(
                    *frame,
                    WireFrame::scope_lineage(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        Some(1),
                        Some(expected_predecessor),
                        Some(expected_seal),
                    )
                );
            }
            ("plan-reapply-request", collab_ws::FramePayload::PlanReapplyRequest(request)) => {
                let (expected_change_bytes, _) =
                    crate::regenerate::contract_reapply_fixtures().unwrap();
                assert_eq!(
                    *request,
                    collab_ws::PlanReapplyRequest::Changes(vec![expected_change_bytes.clone()])
                );
                assert_eq!(
                    *frame,
                    WireFrame::plan_reapply_changes(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        vec![expected_change_bytes],
                    )
                );
                // Also verify the Commands variant [1, [* bstr]] against the CDDL frame rule.
                let cmd_bytes =
                    collab_history::encode_host_step(&collab_types::Command::CreateRootText)
                        .unwrap();
                let commands_frame = WireFrame::plan_reapply_commands(
                    ActorId::from_bytes([9; 16]),
                    collab_types::DocumentId::from_bytes([1; 16]),
                    collab_types::ScopeId::from_bytes([2; 16]),
                    1,
                    vec![cmd_bytes],
                )
                .encode()
                .unwrap();
                cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &commands_frame).unwrap();
            }
            ("plan-reapply-response", collab_ws::FramePayload::PlanReapplyResponse(response)) => {
                let (_, expected_plan_bytes) =
                    crate::regenerate::contract_reapply_fixtures().unwrap();
                assert_eq!(
                    *response,
                    collab_ws::PlanReapplyResponse {
                        plan_bytes: expected_plan_bytes.clone(),
                    }
                );
                cddl_cat::validate_cbor_bytes(
                    "successor-reapply-plan",
                    CONTRACT_CDDL,
                    &response.plan_bytes,
                )
                .unwrap();
                let decoded_plan =
                    collab_history::decode_successor_reapply_plan(&response.plan_bytes).unwrap();
                assert_eq!(
                    collab_history::encode_successor_reapply_plan(&decoded_plan).unwrap(),
                    expected_plan_bytes
                );
                assert_eq!(
                    *frame,
                    WireFrame::plan_reapply_response(
                        ActorId::from_bytes([9; 16]),
                        collab_types::DocumentId::from_bytes([1; 16]),
                        collab_types::ScopeId::from_bytes([2; 16]),
                        1,
                        expected_plan_bytes.clone(),
                    )
                );
                // Also verify CommandRequest::ExecuteReapplyPlan [4, ...] against the CDDL frame rule.
                let exec_plan_frame = WireFrame::command_execute_reapply_plan(
                    ActorId::from_bytes([9; 16]),
                    collab_types::DocumentId::from_bytes([1; 16]),
                    collab_types::ScopeId::from_bytes([2; 16]),
                    1,
                    expected_plan_bytes,
                    true,
                    Some("reapply".into()),
                )
                .encode()
                .unwrap();
                cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &exec_plan_frame).unwrap();
            }
            _ => panic!("vector {id} does not match its expected frame payload"),
        }
    }

    #[test]
    fn replication_vectors_pass() {
        let root: Value = serde_json::from_str(REPLICATION_VECTORS).unwrap();
        for case in root["cases"].as_array().unwrap() {
            match case["id"].as_str().unwrap() {
                "child-before-parent" => child_before_parent(),
                "duplicate-change" => duplicate_change(),
                "actor-fork-deterministic-winner" => actor_fork_deterministic_winner(),
                "three-concurrent-change-permutations" => three_concurrent_change_permutations(),
                "merge-barrier-collapses-frontier" => merge_barrier_collapses_frontier(),
                other => panic!("unhandled replication vector {other}"),
            }
        }
    }

    #[test]
    fn text_vectors_pass() {
        let root: Value = serde_json::from_str(TEXT_VECTORS).unwrap();
        for case in root["cases"].as_array().unwrap() {
            run_text_case(case);
        }
    }

    /// Thin wrapper over the crate-root golden document builder; the golden
    /// loops below assert on the resulting `Snapshot`.
    #[test]
    fn populated_golden_document_has_expected_visible_text() {
        // Sanity check that the golden builder produces the intended document
        // (two runs minus a two-scalar deletion).
        let document = build_populated_golden_document();
        let text_id = populated_text_id(&document);
        assert_eq!(document.visible_text(text_id), "XYcd");
    }

    #[test]
    fn binary_golden_vectors_pass() {
        let root: Value = serde_json::from_str(BINARY_GOLDENS).unwrap();
        for item in root["codec"].as_array().unwrap() {
            let value = cbor_from_json(&item["value"]);
            let expected = hex_to_bytes(item["canonical_cbor_hex"].as_str().unwrap());
            assert_eq!(encode(&value).unwrap(), expected, "codec {}", item["id"]);
            assert_eq!(
                decode_canonical(&expected).unwrap(),
                value,
                "codec {}",
                item["id"]
            );
        }
        for item in root["codec_rejections"].as_array().unwrap() {
            let bytes = hex_to_bytes(item["cbor_hex"].as_str().unwrap());
            let error = decode_canonical(&bytes).unwrap_err();
            assert!(
                format!("{error:?}").contains(item["expected_error"].as_str().unwrap()),
                "codec rejection {} returned {error:?}",
                item["id"]
            );
        }
        for item in root["changes"].as_array().unwrap() {
            let bytes = hex_to_bytes(item["canonical_cbor_hex"].as_str().unwrap());
            let change = ValidatedChange::decode(&bytes).unwrap();
            assert_eq!(change.canonical_bytes(), bytes.as_slice());
            assert_eq!(
                change.id().to_hex(),
                item["change_id"].as_str().unwrap(),
                "change {}",
                item["id"]
            );
        }
        for item in root["change_sets"].as_array().unwrap() {
            let ids = item["change_ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| ChangeId::from_hex(id.as_str().unwrap()).unwrap())
                .collect::<Vec<_>>();
            let mut sorted_ids = ids.clone();
            sorted_ids.sort();
            sorted_ids.dedup();
            assert_eq!(
                encode(&CborValue::Array(
                    sorted_ids
                        .iter()
                        .map(|id| CborValue::Bytes(id.as_bytes().to_vec()))
                        .collect(),
                ))
                .unwrap(),
                hex_to_bytes(item["canonical_ids_cbor_hex"].as_str().unwrap()),
                "change set {}",
                item["id"]
            );
            assert_eq!(
                change_set_hash_for_ids(ids).unwrap().to_hex(),
                item["change_set_hash"].as_str().unwrap(),
                "change set {}",
                item["id"]
            );
        }
        for item in root["snapshots"].as_array().unwrap() {
            let bytes = hex_to_bytes(item["snapshot_blob_hex"].as_str().unwrap());
            let snapshot = Snapshot::decode_canonical(&bytes).unwrap();
            assert_eq!(
                snapshot.snapshot_blob_bytes().unwrap(),
                bytes,
                "snapshot {}",
                item["id"]
            );
            assert_eq!(
                snapshot.state_hash().unwrap().to_hex(),
                item["kernel_state_hash"].as_str().unwrap()
            );
            assert_eq!(
                snapshot.view_hash().unwrap().to_hex(),
                item["view_hash"].as_str().unwrap()
            );
            assert_eq!(
                snapshot.frontier_hash().unwrap().to_hex(),
                item["frontier_hash"].as_str().unwrap()
            );
            assert_eq!(
                snapshot.snapshot_blob_hash().unwrap().to_hex(),
                item["snapshot_blob_hash"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn kernel_literal_snapshots_match_cddl_and_hashes() {
        let vectors: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        for case in vectors["cases"].as_array().unwrap() {
            let state = hex_to_bytes(case["canonical_state_hex"].as_str().unwrap());
            let bytes = hex_to_bytes(case["snapshot_blob_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("canonical-state", CONTRACT_CDDL, &state)
                .unwrap_or_else(|error| panic!("{} state: {error}", case["id"]));
            cddl_cat::validate_cbor_bytes("snapshot", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{} blob: {error}", case["id"]));
            let snapshot = Snapshot::decode_canonical(&bytes).unwrap();
            assert_eq!(
                (snapshot.format_version(), snapshot.canonical_state_epoch()),
                (4, 4)
            );
            assert_eq!(snapshot.canonical_state_bytes().unwrap(), state);
            assert_eq!(snapshot.snapshot_blob_bytes().unwrap(), bytes);
            assert_eq!(
                snapshot.state_hash().unwrap().to_hex(),
                case["kernel_state_hash"]
            );
            assert_eq!(
                snapshot.snapshot_blob_hash().unwrap().to_hex(),
                case["snapshot_blob_hash"]
            );
            assert_eq!(
                snapshot
                    .component_kernel()
                    .registry()
                    .canonical_bytes()
                    .unwrap(),
                hex_to_bytes(case["registry_hex"].as_str().unwrap())
            );
            cddl_cat::validate_cbor_bytes(
                "component-registry-state",
                CONTRACT_CDDL,
                &hex_to_bytes(case["registry_hex"].as_str().unwrap()),
            )
            .unwrap();
            // Only the cases built with an operation 131 pin a registry beyond the official one:
            // the supported-profile alias case, the multi-head case (two appends, RM4.4 run 6),
            // since RM4.5 R2b the placed hierarchy (it appends the example container that
            // replaces the removed heading slots), and since RM4.6 P2 the two placement cases that
            // append the table, column, and row definitions (slot family and root_placeable).
            // Each is admitted and preserved exactly.
            if !matches!(
                case["id"].as_str(),
                Some(
                    "supported-profile-aliases-v4"
                        | "multi-head-v4"
                        | "placed-hierarchy-and-lifecycle-v4"
                        | "placed-restore-cascade-families-v4"
                        | "placed-root-placeable-refusal-v4"
                )
            ) {
                assert_eq!(
                    snapshot.component_kernel().registry(),
                    &collab_snapshot::kernel::ComponentRegistry::official()
                );
            }
        }
    }

    #[test]
    fn kernel_literal_changes_and_frames_match_cddl_and_both_encoders() {
        let vectors: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        for case in vectors["changes"].as_array().unwrap() {
            let bytes = hex_to_bytes(case["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("change-body", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{} change: {error}", case["id"]));
            let change = ValidatedChange::decode(&bytes).unwrap();
            assert_eq!(change.body().format_version(), 2);
            assert_eq!(change.canonical_bytes(), bytes.as_slice());
            assert_eq!(
                change.id().to_hex(),
                case["change_id"].as_str().unwrap(),
                "{}",
                case["id"]
            );
        }
        for case in vectors["frames"].as_array().unwrap() {
            let bytes = hex_to_bytes(case["canonical_cbor_hex"].as_str().unwrap());
            cddl_cat::validate_cbor_bytes("frame", CONTRACT_CDDL, &bytes)
                .unwrap_or_else(|error| panic!("{} frame: {error}", case["id"]));
            let frame = WireFrame::decode(&bytes).unwrap();
            assert_eq!(frame.protocol_version, 4);
            assert_eq!(frame.encode().unwrap(), bytes);
            assert_eq!(frame.into_encoded().unwrap(), bytes);
        }
    }

    /// RM4.5 R2b, ruling K1: every block-kernel case is an explicit change history executed through
    /// the reference runtime. The file must equal what the histories produce, so a change to a
    /// history description or to the runtime shows up here before it shows up in a hash somewhere
    /// else, and no case can hold an identity that no operation derived.
    #[test]
    fn kernel_cases_equal_their_history_descriptions() {
        let vectors: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        let rebuilt = crate::regenerate::build_kernel().unwrap();
        let cases = vectors["cases"].as_array().unwrap();
        assert_eq!(cases.len(), rebuilt.cases.len(), "one case per description");
        for built in &rebuilt.cases {
            let case = cases
                .iter()
                .find(|case| case["id"] == built.id)
                .unwrap_or_else(|| panic!("no golden case {}", built.id));
            assert_eq!(
                case["canonical_state_hex"].as_str().unwrap(),
                built
                    .state
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
                "{} canonical state",
                built.id
            );
            assert_eq!(
                hex_to_bytes(case["snapshot_blob_hex"].as_str().unwrap()),
                built.blob,
                "{} snapshot blob",
                built.id
            );
            // RM4.7 T3a: the expected projection of each text is the Rust reference's answer.
            assert_eq!(
                case["text_projections"], built.text_projections,
                "{} text projections",
                built.id
            );
        }
    }

    /// The placement and creation vectors are changes of one actor's history: replaying the
    /// description gives the file's bytes and identities, and applying every change in order to a
    /// fresh replica reaches the lifecycle the step names promise.
    #[test]
    fn placement_change_vectors_replay_from_the_history_description() {
        use crate::regenerate::histories::{execute, placement_vectors};
        use collab_types::{ComponentLifecycleState, PlacementTarget};
        let vectors: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        let history = placement_vectors().unwrap();
        let executed = execute(&history).unwrap();
        for (id, step, tag) in crate::regenerate::PLACEMENT_VECTORS {
            let entry = vectors["changes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|change| change["id"] == id)
                .unwrap_or_else(|| panic!("no vector {id}"));
            assert_eq!(entry["tag"], tag, "{id} tag");
            assert_eq!(
                hex_to_bytes(entry["canonical_cbor_hex"].as_str().unwrap()),
                executed.change(step).unwrap(),
                "{id} bytes"
            );
            assert_eq!(
                entry["change_id"].as_str().unwrap(),
                executed.change_id(step).unwrap().to_hex(),
                "{id} change id"
            );
            if tag == 129 {
                let label = if step == "create-paragraph" {
                    "child"
                } else {
                    "heading"
                };
                assert_eq!(
                    entry["derived"]["component_id_hex"].as_str().unwrap(),
                    executed
                        .component(label)
                        .unwrap()
                        .as_bytes()
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>(),
                    "{id} derived component identity"
                );
            }
        }
        // Replaying the whole history on a fresh replica: the child ends attached at the root
        // after its detach, tombstone, and restore, and nothing in the chain is refused.
        let mut replica = runtime_for_actor(ActorId::from_bytes([0x09; 16]));
        let mut fresh = DocumentRuntime::new(
            DocumentId::from_bytes(history.document),
            ScopeId::from_bytes(history.scope),
            ActorId::from_bytes([0x09; 16]),
        );
        for step in &history.steps {
            fresh
                .apply_change(executed.change(step.label).unwrap())
                .unwrap();
        }
        let state = fresh.component_state().unwrap();
        let child = executed.component("child").unwrap();
        assert!(
            matches!(
                state.lifecycle(child),
                Some(ComponentLifecycleState::Attached {
                    target: PlacementTarget::ScopeRoot,
                    ..
                })
            ),
            "the restored child is attached at the scope root"
        );
        assert_eq!(
            state.lifecycle(executed.component("heading").unwrap()),
            Some(&ComponentLifecycleState::Detached),
            "the created heading was never placed"
        );
        // Under the other document identity the same changes are not applicable: the vectors are
        // bound to the document and scope of the description.
        assert!(replica
            .apply_change(executed.change("setup").unwrap())
            .is_err());
    }

    #[test]
    fn kernel_literal_rejections_remain_inspectable_and_non_mutable() {
        let vectors: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        for case in vectors["rejections"].as_array().unwrap() {
            let bytes = hex_to_bytes(case["snapshot_blob_hex"].as_str().unwrap());
            let error = Snapshot::decode_canonical(&bytes).unwrap_err();
            assert_eq!(
                error.code(),
                case["error"].as_str().unwrap(),
                "{}",
                case["id"]
            );
            let inspection = collab_snapshot::SnapshotInspection::decode(&bytes).unwrap();
            assert_eq!(inspection.bytes(), bytes);
            assert_eq!(inspection.admit().unwrap_err(), error);
        }
    }

    #[test]
    fn kernel_permutation_and_cycle_oracles_converge() {
        use collab_types::{
            BlockRef, ComponentLifecycleState, PlacementConflictReason, PlacementTarget,
            ReferenceResolutionState,
        };
        let doc_id = DocumentId::from_bytes([0x11; 16]);
        let scope_id = ScopeId::from_bytes([0x22; 16]);
        let actor_0 = ActorId::from_bytes([0x01; 16]);
        let actor_1 = ActorId::from_bytes([0x02; 16]);
        let actor_2 = ActorId::from_bytes([0x03; 16]);
        let actor_3 = ActorId::from_bytes([0x04; 16]);

        // RM4.5 R2b, ruling K2: the three sections are containers of the example definition that the
        // removed heading slots become (children: core.chart-view@1, core.dataset@1,
        // core.heading@1, core.paragraph@1, core.table-view@1, and the container itself, min 0,
        // max unbounded; aside: core.chart-view@1, core.paragraph@1, core.table-view@1, max 1).
        // Operation 131 introduces the definition, operation 129 creates each container with a
        // derived identity, and an explicit operation 128 places it, so the test reads the
        // identities from the commit results instead of choosing them.
        let created_components = |created: &[collab_types::CreatedIdentity]| -> Vec<ComponentId> {
            created
                .iter()
                .filter_map(|identity| match identity {
                    collab_types::CreatedIdentity::Component(id) => Some(*id),
                    collab_types::CreatedIdentity::Text(_)
                    | collab_types::CreatedIdentity::Comment(_)
                    | collab_types::CreatedIdentity::RootText(_) => None,
                })
                .collect()
        };
        let container = crate::regenerate::histories::container_definition().unwrap();
        let container_key = crate::regenerate::histories::custom_key(&container).unwrap();
        let create_container = || Command::CreateComponent {
            definition: container_key.clone(),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        };
        let mut base = DocumentRuntime::new(doc_id, scope_id, actor_0);
        let sections = base
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[
                    Command::AppendRegistryDefinitions {
                        definitions: vec![container],
                    },
                    create_container(),
                    create_container(),
                    create_container(),
                ],
            )
            .unwrap();
        let [sec_a, sec_b, sec_c] = created_components(&sections.created)[..] else {
            panic!("three containers were created");
        };
        let place_at_root = |component_id, before| Command::AttachComponent {
            component_id,
            target: PlacementTarget::ScopeRoot,
            before,
            after: BlockRef::End,
        };
        // One transaction, executed step by step: the table names the dataset by the identity that
        // the step result reports (RM4.5 R2c).
        let handle = base
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let mut created_here: Vec<collab_types::CreatedIdentity> = Vec::new();
        let mut placer = collab_runtime::sugar::BlockPlacer::new(&base).unwrap();
        for command in [
            VectorCommand::Host(place_at_root(sec_a, BlockRef::Start)),
            VectorCommand::Host(place_at_root(sec_b, BlockRef::Component(sec_a))),
            VectorCommand::Host(place_at_root(sec_c, BlockRef::Component(sec_b))),
            VectorCommand::TextBlock {
                kind: TextBlockKind::Paragraph,
                block_index: 0,
            },
            VectorCommand::TextBlock {
                kind: TextBlockKind::Paragraph,
                block_index: 1,
            },
        ] {
            created_here.extend(
                execute_vector(&mut base, handle, &mut placer, &command)
                    .unwrap()
                    .created,
            );
        }
        let dataset = created_components(
            &execute_vector(
                &mut base,
                handle,
                &mut placer,
                &VectorCommand::Dataset {
                    fields: vec![DatasetField {
                        field_id: "value".into(),
                        field_type: DatasetFieldType::Int,
                    }],
                },
            )
            .unwrap()
            .created,
        )[0];
        let table = created_components(
            &execute_vector(
                &mut base,
                handle,
                &mut placer,
                &VectorCommand::TableView {
                    dataset_id: dataset,
                },
            )
            .unwrap()
            .created,
        )[0];
        base.commit_deferred_hash(handle).unwrap();
        let [para_1, para_2] = created_components(&created_here)[..] else {
            panic!("two paragraphs were created");
        };

        // 4 concurrent operations from 4 actors:
        // 0: actor_0 moves sec_a into sec_b/children
        // 1: actor_1 moves sec_b into sec_c/children
        // 2: actor_2 moves sec_c into sec_a/children (creates 3-cycle A -> B -> C -> A when combined with 0 and 1!)
        // 3: actor_3 detaches para_1, tombstones dataset, and moves para_2 into sec_a/children
        let mut r0 = base.clone();
        r0.set_actor(actor_0);
        let c0 = r0
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: sec_a,
                    target: PlacementTarget::ComponentSlot {
                        parent: sec_b,
                        slot: "children".into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap()
            .outbound_change;

        let mut r1 = base.clone();
        r1.set_actor(actor_1);
        let c1 = r1
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: sec_b,
                    target: PlacementTarget::ComponentSlot {
                        parent: sec_c,
                        slot: "children".into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap()
            .outbound_change;

        let mut r2 = base.clone();
        r2.set_actor(actor_2);
        let c2 = r2
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: sec_c,
                    target: PlacementTarget::ComponentSlot {
                        parent: sec_a,
                        slot: "children".into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap()
            .outbound_change;

        let mut r3 = base.clone();
        r3.set_actor(actor_3);
        let c3 = r3
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[
                    Command::DetachComponent {
                        component_id: para_1,
                    },
                    Command::TombstoneComponent {
                        component_id: dataset,
                    },
                    Command::MoveComponent {
                        component_id: para_2,
                        target: PlacementTarget::ComponentSlot {
                            parent: sec_a,
                            slot: "children".into(),
                        },
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                ],
            )
            .unwrap()
            .outbound_change;

        let changes = [c0, c1, c2, c3];
        let mut perms = Vec::new();
        for i in 0..4 {
            for j in 0..4 {
                if j == i {
                    continue;
                }
                for k in 0..4 {
                    if k == i || k == j {
                        continue;
                    }
                    for l in 0..4 {
                        if l == i || l == j || l == k {
                            continue;
                        }
                        perms.push([i, j, k, l]);
                    }
                }
            }
        }
        assert_eq!(perms.len(), 24);

        let mut expected_blob: Option<Vec<u8>> = None;
        let mut expected_hash = None;
        for perm in perms {
            let mut replica = base.clone();
            for idx in perm {
                replica.apply_change_deferred_hash(&changes[idx]).unwrap();
            }
            let snap = replica.current_snapshot();
            let blob = snap.snapshot_blob_bytes().unwrap();
            let hash = snap.state_hash().unwrap();
            let state = snap.component_state().unwrap();

            // c0 (actor_0) attaches sec_a under sec_b; c1 (actor_1) attaches sec_b under sec_c;
            // c2 (actor_2) tries to attach sec_c under sec_a, which is skipped with CycleDetected!
            assert_eq!(
                state.lifecycle(sec_c),
                Some(&ComponentLifecycleState::Attached {
                    target: PlacementTarget::ScopeRoot,
                    index: 0,
                })
            );
            assert_eq!(
                state.lifecycle(sec_b),
                Some(&ComponentLifecycleState::Attached {
                    target: PlacementTarget::ComponentSlot {
                        parent: sec_c,
                        slot: "children".into(),
                    },
                    index: 0,
                })
            );
            assert_eq!(
                state.lifecycle(sec_a),
                Some(&ComponentLifecycleState::Attached {
                    target: PlacementTarget::ComponentSlot {
                        parent: sec_b,
                        slot: "children".into(),
                    },
                    index: 0,
                })
            );
            assert_eq!(
                state.lifecycle(para_2),
                Some(&ComponentLifecycleState::Attached {
                    target: PlacementTarget::ComponentSlot {
                        parent: sec_a,
                        slot: "children".into(),
                    },
                    index: 0,
                })
            );
            assert_eq!(
                state.lifecycle(para_1),
                Some(&ComponentLifecycleState::Detached)
            );
            assert_eq!(
                state.lifecycle(dataset),
                Some(&ComponentLifecycleState::Tombstoned)
            );
            assert_eq!(
                state.resolve_reference(replica.component_registry(), table, "source"),
                Some(ReferenceResolutionState::Tombstoned)
            );
            assert_eq!(state.placement_diagnostics().len(), 1);
            assert_eq!(state.placement_diagnostics()[0].component_id, sec_c);
            assert_eq!(
                state.placement_diagnostics()[0].reason,
                PlacementConflictReason::CycleDetected
            );

            // Roundtrip through decode_canonical and DocumentRuntime::from_snapshot
            let decoded = Snapshot::decode_canonical(&blob).unwrap();
            let restored = DocumentRuntime::from_snapshot(decoded, actor_0).unwrap();
            assert_eq!(
                restored.current_snapshot().snapshot_blob_bytes().unwrap(),
                blob
            );

            if let Some(ref exp) = expected_blob {
                assert_eq!(&blob, exp, "permutation {perm:?} diverged");
                assert_eq!(Some(hash), expected_hash);
            } else {
                expected_blob = Some(blob);
                expected_hash = Some(hash);
            }
        }
    }

    #[test]
    fn kernel_rejects_missing_extra_self_and_cyclic_placement_and_wrong_reference() {
        use collab_types::ComponentKernelError;
        fn fields(value: CborValue) -> BTreeMap<String, CborValue> {
            let CborValue::Map(values) = value else {
                panic!()
            };
            values
                .into_iter()
                .map(|(key, value)| {
                    let CborValue::Text(key) = key else { panic!() };
                    (key, value)
                })
                .collect()
        }
        fn to_map(values: BTreeMap<String, CborValue>) -> CborValue {
            collab_codec::canonical_map(
                values
                    .into_iter()
                    .map(|(key, value)| (CborValue::Text(key), value)),
            )
            .unwrap()
        }
        let mut runtime = DocumentRuntime::new(
            DocumentId::default(),
            ScopeId::default(),
            ActorId::from_bytes([91; 16]),
        );
        let handle = runtime
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let mut placer = collab_runtime::sugar::BlockPlacer::new(&runtime).unwrap();
        for command in [
            VectorCommand::TextBlock {
                kind: TextBlockKind::Paragraph,
                block_index: 0,
            },
            VectorCommand::TextBlock {
                kind: TextBlockKind::Paragraph,
                block_index: 1,
            },
        ] {
            execute_vector(&mut runtime, handle, &mut placer, &command).unwrap();
        }
        let dataset_id = match execute_vector(
            &mut runtime,
            handle,
            &mut placer,
            &VectorCommand::Dataset {
                fields: vec![DatasetField {
                    field_id: "value".into(),
                    field_type: DatasetFieldType::Int,
                }],
            },
        )
        .unwrap()
        .created
        .first()
        {
            Some(collab_types::CreatedIdentity::Component(id)) => *id,
            other => panic!("a dataset creation reports its component, got {other:?}"),
        };
        execute_vector(
            &mut runtime,
            handle,
            &mut placer,
            &VectorCommand::TableView { dataset_id },
        )
        .unwrap();
        runtime.commit_deferred_hash(handle).unwrap();
        let bytes = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
        for mutation in ["missing", "extra", "self", "cycle", "inverted", "reference"] {
            let mut wrapper = fields(decode_canonical(&bytes).unwrap());
            let CborValue::Bytes(state) = wrapper.remove("canonical_state").unwrap() else {
                panic!()
            };
            let mut state = fields(decode_canonical(&state).unwrap());
            if mutation == "reference" {
                let CborValue::Array(components) = state.get_mut("components").unwrap() else {
                    panic!()
                };
                // The envelope of the table view (components are ordered by their derived
                // identities, so it is found by its definition).
                let CborValue::Array(table) = components
                    .iter_mut()
                    .find(|component| {
                        matches!(component, CborValue::Array(envelope)
                            if envelope[2] == CborValue::Text("core.table-view".into()))
                    })
                    .expect("the table view envelope")
                else {
                    panic!()
                };
                table[9] = collab_codec::canonical_map(vec![(
                    CborValue::Text("source".into()),
                    CborValue::Array(vec![
                        CborValue::Bytes(vec![0; 16]),
                        CborValue::Bytes(vec![1; 16]),
                    ]),
                )])
                .unwrap();
            } else {
                // `component_placement = [packed-placement-log, states, packed-placement-diagnostics]`.
                let CborValue::Array(placement) = state.get_mut("component_placement").unwrap()
                else {
                    panic!()
                };
                let mut log = crate::regenerate::unpack_placement_log(&placement[0]).unwrap();
                // The component identities of the first two placements (derived identities).
                let first_component = log[0].comp_id;
                let second_component = log[1].comp_id;
                match mutation {
                    "missing" => {
                        log.remove(0);
                    }
                    "extra" => {
                        let mut entry = log[0].clone();
                        entry.comp_id = [255; 16];
                        log.push(entry);
                    }
                    "inverted" => {
                        log[0].before = crate::regenerate::UnpackedBlockRef::End;
                        log[0].after = crate::regenerate::UnpackedBlockRef::Start;
                    }
                    "self" | "cycle" => {
                        log[0].before =
                            crate::regenerate::UnpackedBlockRef::Component(if mutation == "self" {
                                first_component
                            } else {
                                second_component
                            });
                        if mutation == "cycle" {
                            log[1].before =
                                crate::regenerate::UnpackedBlockRef::Component(first_component);
                        }
                    }
                    _ => unreachable!(),
                }
                placement[0] = crate::regenerate::pack_placement_log(&log);
            }
            wrapper.insert(
                "canonical_state".into(),
                CborValue::Bytes(encode(&to_map(state)).unwrap()),
            );
            let invalid = encode(&to_map(wrapper)).unwrap();
            let expected = if mutation == "reference" {
                ComponentKernelError::InvalidComponentReference
            } else {
                ComponentKernelError::InvalidPlacement
            };
            assert_eq!(
                Snapshot::decode_canonical(&invalid).unwrap_err(),
                CollabError::ComponentKernel(expected),
                "{mutation}"
            );
        }
    }

    #[test]
    fn snapshot_literal_rejections_fail_closed() {
        // RM4.5 R3: the mutations are shared with the regeneration command
        // (`regenerate::snapshot_rejection_bytes`), so the file and this test cannot disagree on
        // what a mutation does. The classes in the file are produced by the regenerator from the
        // reference behavior (see snapshot_rejection_classes_are_derived_from_the_reference).
        let goldens: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        let rejections: Value = serde_json::from_str(SNAPSHOT_REJECTIONS).unwrap();
        for case in rejections["cases"].as_array().unwrap() {
            let base_id = case["base_case"]
                .as_str()
                .or_else(|| rejections["base_case"].as_str())
                .unwrap();
            let base = goldens["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|golden| golden["id"] == base_id)
                .unwrap();
            let base_bytes = hex_to_bytes(base["snapshot_blob_hex"].as_str().unwrap());
            let mutation = case["mutation"].as_str().unwrap();
            let bytes = crate::regenerate::snapshot_rejection_bytes(&base_bytes, mutation).unwrap();
            let error = Snapshot::decode_canonical(&bytes).unwrap_err();
            assert_eq!(
                error.code(),
                case["expected_error"].as_str().unwrap(),
                "{} returned {error:?}",
                case["id"],
            );
            if let Some(expected_invariant) = case["expected_invariant"].as_str() {
                let CollabError::InvalidSnapshot { invariant } = &error else {
                    panic!("{} returned {error:?}", case["id"]);
                };
                assert_eq!(
                    invariant.registry_name(),
                    expected_invariant,
                    "{} returned {error:?}",
                    case["id"],
                );
            } else {
                assert!(
                    !matches!(error, CollabError::InvalidSnapshot { .. }),
                    "{} names no invariant but returned {error:?}",
                    case["id"],
                );
            }
        }
    }

    #[test]
    fn raw_delivery_permutations_match_batch_oracle() {
        let mut base = runtime_for_actor(actor("00000000000000000000000000000001"));
        let (text_id, seed) = create_text_with(&mut base, "m");
        let mut a = base.clone();
        a.set_actor(actor("0000000000000000000000000000000a"));
        let ca = a
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 1,
                    text: "A".into(),
                }],
            )
            .unwrap();
        let mut b = base.clone();
        b.set_actor(actor("0000000000000000000000000000000b"));
        let cb = b
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 1,
                    text: "B".into(),
                }],
            )
            .unwrap();
        let mut c = base.clone();
        c.set_actor(actor("0000000000000000000000000000000c"));
        let cc = c
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 1,
                    text: "C".into(),
                }],
            )
            .unwrap();
        let changes = vec![
            seed.outbound_change,
            ca.outbound_change,
            cb.outbound_change,
            cc.outbound_change,
        ];
        let expected = batch_snapshot_for_changes(&changes).unwrap();
        let expected_hash = expected.state_hash().unwrap();

        for order in permutations(vec![0usize, 1, 2, 3]) {
            let mut runtime = runtime_for_actor(actor("000000000000000000000000000000ff"));
            for index in order {
                runtime.apply_change(&changes[index]).unwrap();
            }
            assert_eq!(runtime.visible_text(text_id), "mABC");
            assert_eq!(runtime.state_hash().unwrap(), expected_hash);
        }
    }

    #[test]
    fn dataset_and_view_permutations_match_independent_batch_oracle() {
        let mut base = runtime_for_actor(actor("00000000000000000000000000000001"));
        // One transaction, executed step by step: the views name the dataset by the identity that
        // its step result reports (RM4.5 R2c).
        let handle = base
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let created_id = |result: collab_types::CommandResult| match result.created.first() {
            Some(collab_types::CreatedIdentity::Component(id)) => *id,
            other => panic!("a creating command reports its component first, got {other:?}"),
        };
        let mut placer = collab_runtime::sugar::BlockPlacer::new(&base).unwrap();
        let dataset_id = created_id(
            execute_vector(
                &mut base,
                handle,
                &mut placer,
                &VectorCommand::Dataset {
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
            )
            .unwrap(),
        );
        let table_id = created_id(
            execute_vector(
                &mut base,
                handle,
                &mut placer,
                &VectorCommand::TableView { dataset_id },
            )
            .unwrap(),
        );
        let chart_id = created_id(
            execute_vector(
                &mut base,
                handle,
                &mut placer,
                &VectorCommand::ChartView {
                    dataset_id,
                    label_field_id: "name".into(),
                    value_field_id: "score".into(),
                },
            )
            .unwrap(),
        );
        let base_change = base.commit(handle).unwrap().outbound_change;
        let score = |value: i64| {
            collab_runtime::sugar::set_dataset_cell_command(
                dataset_id,
                "row",
                "score",
                &DatasetCellValue::Int(value),
            )
            .unwrap()
        };
        let mut writer_a = base.clone();
        writer_a.set_actor(actor("000000000000000000000000000000fa"));
        let change_a = writer_a
            .transact(TransactionMetadata::default(), &[score(1)])
            .unwrap()
            .outbound_change;
        let mut writer_b = base.clone();
        writer_b.apply_change(&change_a).unwrap();
        writer_b.set_actor(actor("00000000000000000000000000000001"));
        let change_b = writer_b
            .transact(TransactionMetadata::default(), &[score(2)])
            .unwrap()
            .outbound_change;
        let mut writer_c = base.clone();
        writer_c.set_actor(actor("00000000000000000000000000000080"));
        let change_c = writer_c
            .transact(TransactionMetadata::default(), &[score(3)])
            .unwrap()
            .outbound_change;
        let mut writer_d = base.clone();
        writer_d.apply_change(&change_a).unwrap();
        writer_d.apply_change(&change_b).unwrap();
        writer_d.apply_change(&change_c).unwrap();
        writer_d.set_actor(actor("00000000000000000000000000000070"));
        let change_d = writer_d
            .transact(TransactionMetadata::default(), &[score(4)])
            .unwrap()
            .outbound_change;

        for changes in [
            vec![base_change.clone(), change_a.clone(), change_c.clone()],
            vec![
                base_change.clone(),
                change_a.clone(),
                change_b.clone(),
                change_c.clone(),
            ],
            vec![
                base_change.clone(),
                change_a.clone(),
                change_b.clone(),
                change_c.clone(),
                change_d.clone(),
            ],
        ] {
            let (expected, oracle) = batch_oracle_for_changes(&changes).unwrap();
            let expected_table = oracle_table_projection(&expected, &oracle, table_id);
            let expected_chart = oracle_chart_projection(&expected, &oracle, chart_id);
            for order in permutations((0..changes.len()).collect()) {
                let mut replica = runtime_for_actor(actor("000000000000000000000000000000ee"));
                for index in order {
                    replica.apply_change(&changes[index]).unwrap();
                }
                assert_eq!(
                    replica.state_hash().unwrap(),
                    expected.state_hash().unwrap()
                );
                assert_eq!(
                    replica.dataset(dataset_id).unwrap().visible_rows(),
                    oracle.visible_rows(dataset_id),
                );
                assert_eq!(
                    replica
                        .dataset(dataset_id)
                        .unwrap()
                        .candidate_count("row", "score"),
                    oracle.candidate_count(dataset_id, "row", "score"),
                );
                assert_eq!(replica.table_projection(table_id).unwrap(), expected_table);
                assert_eq!(replica.chart_projection(chart_id).unwrap(), expected_chart);
            }
        }

        let mut same_change_writer = base.clone();
        same_change_writer.set_actor(actor("00000000000000000000000000000060"));
        let same_change = same_change_writer
            .transact(
                TransactionMetadata::default(),
                &[
                    collab_runtime::sugar::set_dataset_cell_command(
                        dataset_id,
                        "same-change",
                        "score",
                        &DatasetCellValue::Int(5),
                    )
                    .unwrap(),
                    collab_runtime::sugar::set_dataset_cell_command(
                        dataset_id,
                        "same-change",
                        "score",
                        &DatasetCellValue::Int(6),
                    )
                    .unwrap(),
                ],
            )
            .unwrap()
            .outbound_change;
        let same_change_input = vec![base_change.clone(), same_change.clone()];
        let expected = batch_snapshot_for_changes(&same_change_input).unwrap();
        let mut duplicate_replica = runtime_for_actor(actor("000000000000000000000000000000ef"));
        duplicate_replica.apply_change(&base_change).unwrap();
        duplicate_replica.apply_change(&same_change).unwrap();
        duplicate_replica.apply_change(&same_change).unwrap();
        assert_eq!(
            duplicate_replica.state_hash().unwrap(),
            expected.state_hash().unwrap()
        );
        let register = duplicate_replica
            .dataset(dataset_id)
            .unwrap()
            .cell_register("same-change", "score")
            .unwrap();
        assert_eq!(register.candidate_count(), 1);
        assert_eq!(register.visible_value(), Some(&CanonicalValue::Int(6)));

        let mut rng = 42u64;
        for trace in 0..100u64 {
            let mut generated = Vec::new();
            let mut frontier = base.clone();
            for index in 0..32u64 {
                let mut writer = if index % 3 == 0 {
                    base.clone()
                } else {
                    frontier.clone()
                };
                let mut actor_bytes = [0u8; 16];
                actor_bytes[..8].copy_from_slice(&(trace + 1).to_be_bytes());
                actor_bytes[8..].copy_from_slice(&(index + 1).to_be_bytes());
                writer.set_actor(ActorId::from_bytes(actor_bytes));
                let command = if index % 5 == 0 {
                    collab_runtime::sugar::set_dataset_cell_command(
                        dataset_id,
                        &format!("row-{}", index % 4),
                        "name",
                        &DatasetCellValue::Text(format!("trace-{trace}-{index}")),
                    )
                    .unwrap()
                } else {
                    collab_runtime::sugar::set_dataset_cell_command(
                        dataset_id,
                        &format!("row-{}", index % 4),
                        "score",
                        &DatasetCellValue::Int((trace * 100 + index) as i64),
                    )
                    .unwrap()
                };
                let change = writer
                    .transact(TransactionMetadata::default(), &[command])
                    .unwrap()
                    .outbound_change;
                frontier.apply_change(&change).unwrap();
                generated.push(change);
            }
            let mut oracle_input = vec![base_change.clone()];
            oracle_input.extend(generated.iter().cloned());
            let (expected, oracle) = batch_oracle_for_changes(&oracle_input).unwrap();
            let expected_table = oracle_table_projection(&expected, &oracle, table_id);
            let expected_chart = oracle_chart_projection(&expected, &oracle, chart_id);
            let mut order = (0..generated.len()).collect::<Vec<_>>();
            for upper in (1..order.len()).rev() {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                order.swap(upper, (rng as usize) % (upper + 1));
            }
            let mut replica = base.clone();
            for index in order {
                replica.apply_change(&generated[index]).unwrap();
            }
            assert_eq!(
                replica.state_hash().unwrap(),
                expected.state_hash().unwrap()
            );
            assert_eq!(
                replica.dataset(dataset_id).unwrap().visible_rows(),
                oracle.visible_rows(dataset_id)
            );
            assert_eq!(replica.table_projection(table_id).unwrap(), expected_table);
            assert_eq!(replica.chart_projection(chart_id).unwrap(), expected_chart);
        }
    }

    #[test]
    fn batch_oracle_rejects_invalid_actor_streams() {
        let actor_id = actor("0000000000000000000000000000000a");
        let second_without_previous = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id,
            actor_sequence: 2,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap()
        .canonical_bytes()
        .unwrap();
        assert!(matches!(
            batch_snapshot_for_changes(&[second_without_previous]),
            Err(CollabError::Structural(_))
        ));

        let first = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata {
                intent_label: Some("first".into()),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap()
        .canonical_bytes()
        .unwrap();
        let fork = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata {
                intent_label: Some("fork".into()),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap()
        .canonical_bytes()
        .unwrap();
        assert!(matches!(
            batch_snapshot_for_changes(&[first, fork]),
            Err(CollabError::Structural(_))
        ));
    }

    fn child_before_parent() {
        let config = RuntimeConfig::default();
        let actor = actor("00000000000000000000000000000001");
        let parent = record(actor, 1, Vec::new(), "a1");
        let child = record(actor, 2, vec![parent.change_id().unwrap()], "a2");
        let mut graph = ChangeGraph::default();
        assert!(matches!(
            graph.ingest_local_body(child, &config).unwrap(),
            collab_history::IngestStatus::Pending
        ));
        assert!(matches!(
            graph.ingest_local_body(parent, &config).unwrap(),
            collab_history::IngestStatus::Accepted { .. }
        ));
        assert!(graph.pending().is_empty());
        assert_eq!(graph.version().actor_max.get(&actor).copied(), Some(2));
    }

    fn duplicate_change() {
        let config = RuntimeConfig::default();
        let actor = actor("00000000000000000000000000000001");
        let body = record(actor, 1, Vec::new(), "a1");
        let bytes = body.canonical_bytes().unwrap();
        let mut graph = ChangeGraph::default();
        assert!(matches!(
            graph.ingest_canonical_bytes(&bytes, &config).unwrap(),
            collab_history::IngestStatus::Accepted { .. }
        ));
        assert_eq!(
            graph.ingest_canonical_bytes(&bytes, &config).unwrap(),
            collab_history::IngestStatus::Duplicate
        );
        assert_eq!(graph.accepted().len(), 1);
    }

    fn actor_fork_deterministic_winner() {
        let config = RuntimeConfig::default();
        let actor = actor("00000000000000000000000000000001");
        let first = record(actor, 1, Vec::new(), "low-or-high-a");
        let second = record(actor, 1, Vec::new(), "low-or-high-b");
        let (low, high) = if first.change_id().unwrap() < second.change_id().unwrap() {
            (first, second)
        } else {
            (second, first)
        };
        for order in [[low.clone(), high.clone()], [high.clone(), low.clone()]] {
            let mut graph = ChangeGraph::default();
            for body in order {
                let _ = graph.ingest_local_body(body, &config).unwrap();
            }
            assert!(graph.accepted().contains_key(&low.change_id().unwrap()));
            assert!(graph.quarantined().contains(&high.change_id().unwrap()));
        }
    }

    fn three_concurrent_change_permutations() {
        let config = RuntimeConfig::default();
        let changes = [
            record(
                actor("00000000000000000000000000000001"),
                1,
                Vec::new(),
                "a1",
            ),
            record(
                actor("00000000000000000000000000000002"),
                1,
                Vec::new(),
                "b1",
            ),
            record(
                actor("00000000000000000000000000000003"),
                1,
                Vec::new(),
                "c1",
            ),
        ];
        let mut hashes = BTreeSet::new();
        for order in permutations(vec![0usize, 1, 2]) {
            let mut graph = ChangeGraph::default();
            for index in order {
                graph
                    .ingest_local_body(changes[index].clone(), &config)
                    .unwrap();
            }
            hashes.insert(format!("{:?}", graph.version()));
            assert_eq!(graph.version().heads.len(), 3);
        }
        assert_eq!(hashes.len(), 1);
    }

    fn merge_barrier_collapses_frontier() {
        let config = RuntimeConfig::default();
        let changes = [
            record(
                actor("00000000000000000000000000000001"),
                1,
                Vec::new(),
                "a1",
            ),
            record(
                actor("00000000000000000000000000000002"),
                1,
                Vec::new(),
                "b1",
            ),
            record(
                actor("00000000000000000000000000000003"),
                1,
                Vec::new(),
                "c1",
            ),
        ];
        let mut graph = ChangeGraph::default();
        let mut deps = Vec::new();
        for change in changes {
            deps.push(change.change_id().unwrap());
            graph.ingest_local_body(change, &config).unwrap();
        }
        let barrier = record(
            actor("00000000000000000000000000000004"),
            1,
            deps,
            "barrier",
        );
        let barrier_id = barrier.change_id().unwrap();
        graph.ingest_local_body(barrier, &config).unwrap();
        assert_eq!(graph.version().heads, BTreeSet::from([barrier_id]));
    }

    fn record(actor_id: ActorId, sequence: u64, deps: Vec<ChangeId>, label: &str) -> ChangeBody {
        let metadata = ChangeMetadata {
            intent_label: Some(label.to_string()),
            ..ChangeMetadata::default()
        };
        ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id,
            actor_sequence: sequence,
            dependencies: deps,
            transaction_id: TransactionId::default(),
            metadata,
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap()
    }

    fn run_text_case(case: &Value) {
        let id = case["id"].as_str().unwrap();
        if id == "unicode-index-conversion" {
            assert_unicode_case(case);
            return;
        }

        let base_actor = actor("00000000000000000000000000000001");
        let mut base = runtime_for_actor(base_actor);
        let initial = case["initial"].as_str().unwrap_or("");
        let (text_id, _) = create_text_with(&mut base, initial);

        if let Some(setup) = case["setup"].as_array() {
            for step in setup {
                if let Some(mark) = step.get("mark") {
                    base.transact(
                        TransactionMetadata::default(),
                        &[mark_command(text_id, mark)],
                    )
                    .unwrap();
                }
            }
        }

        let anchors = capture_anchors(text_id, &base, case.get("anchors"));
        let branches = case["branches"].as_array().cloned().unwrap_or_default();
        let mut branch_changes = Vec::new();
        for branch in branches {
            let mut runtime = base.clone();
            runtime.set_actor(actor(branch["actor"].as_str().unwrap()));
            let commands = branch["commands"]
                .as_array()
                .unwrap()
                .iter()
                .map(|command| vector_command(text_id, command))
                .collect::<Vec<_>>();
            let result = runtime
                .transact(TransactionMetadata::default(), &commands)
                .unwrap();
            branch_changes.push(result.outbound_change);
        }

        let deliveries = deliveries_for_case(case, branch_changes.len());
        let mut expected_hash = None;
        for delivery in deliveries {
            let mut runtime = base.clone();
            let mut projection = base.visible_text(text_id);
            let mut accepted_count = 0usize;
            for index in delivery {
                let result = runtime.apply_change(&branch_changes[index]).unwrap();
                accepted_count += result.accepted_changes;
                projection = apply_text_patches(projection, &result.patches);
                assert_eq!(
                    projection,
                    runtime.visible_text(text_id),
                    "case {id} patch projection diverged"
                );
            }
            assert_text_expectations(case, text_id, &runtime, &anchors, accepted_count);
            let hash = runtime.state_hash().unwrap();
            if let Some(expected) = expected_hash {
                assert_eq!(expected, hash, "case {id} diverged across delivery order");
            } else {
                expected_hash = Some(hash);
            }
        }
    }

    fn apply_text_patches(mut text: String, patches: &[Patch]) -> String {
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

    fn byte_index_for_utf16_offset(text: &str, offset: usize) -> usize {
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

    fn vector_command(text_id: TextId, command: &Value) -> Command {
        if let Some(insert) = command.get("insert") {
            return Command::InsertText {
                text_id,
                scalar_index: insert["scalar_index"].as_u64().unwrap() as usize,
                text: insert["text"].as_str().unwrap().to_string(),
            };
        }
        if let Some(delete) = command.get("delete") {
            return Command::DeleteText {
                text_id,
                start_scalar: delete["start_scalar"].as_u64().unwrap() as usize,
                end_scalar: delete["end_scalar"].as_u64().unwrap() as usize,
            };
        }
        panic!("unknown vector command: {command}");
    }

    fn mark_command(text_id: TextId, mark: &Value) -> Command {
        Command::SetMark {
            text_id,
            start_scalar: mark["start_scalar"].as_u64().unwrap() as usize,
            end_scalar: mark["end_scalar"].as_u64().unwrap() as usize,
            key: mark["key"].as_str().unwrap().to_string(),
            value: CanonicalValue::Bool(mark["value"].as_bool().unwrap()),
            boundary_mode: match mark["boundary_mode"].as_str().unwrap() {
                "Fixed" => MarkBoundaryMode::Fixed,
                "Expanding" => MarkBoundaryMode::Expanding,
                other => panic!("unsupported boundary mode {other}"),
            },
        }
    }

    fn capture_anchors(
        text_id: TextId,
        runtime: &DocumentRuntime,
        anchors: Option<&Value>,
    ) -> BTreeMap<String, collab_types::TextAnchor> {
        let mut out = BTreeMap::new();
        let Some(anchors) = anchors.and_then(Value::as_array) else {
            return out;
        };
        let text = runtime.text(text_id).unwrap();
        for anchor in anchors {
            let association = match anchor["association"].as_str().unwrap() {
                "BeforeConcurrent" => AnchorAssociation::BeforeConcurrent,
                "AfterConcurrent" => AnchorAssociation::AfterConcurrent,
                other => panic!("unsupported anchor association {other}"),
            };
            out.insert(
                anchor["name"].as_str().unwrap().to_string(),
                text.anchor_at(
                    anchor["scalar_index"].as_u64().unwrap() as usize,
                    association,
                )
                .unwrap(),
            );
        }
        out
    }

    fn deliveries_for_case(case: &Value, branch_count: usize) -> Vec<Vec<usize>> {
        match case.get("deliveries") {
            Some(Value::String(value)) if value == "all_permutations" => {
                permutations((0..branch_count).collect())
            }
            Some(Value::Array(deliveries)) => deliveries
                .iter()
                .map(|delivery| {
                    delivery
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|index| index.as_u64().unwrap() as usize)
                        .collect()
                })
                .collect(),
            _ => vec![(0..branch_count).collect()],
        }
    }

    fn assert_text_expectations(
        case: &Value,
        text_id: TextId,
        runtime: &DocumentRuntime,
        anchors: &BTreeMap<String, collab_types::TextAnchor>,
        accepted_count: usize,
    ) {
        let expected = &case["expected"];
        if let Some(visible_text) = expected.get("visible_text").and_then(Value::as_str) {
            assert_eq!(
                runtime.visible_text(text_id),
                visible_text,
                "case {}",
                case["id"]
            );
        }
        if let Some(forbidden) = expected
            .get("forbidden_substrings")
            .and_then(Value::as_array)
        {
            let visible = runtime.visible_text(text_id);
            for item in forbidden {
                assert!(!visible.contains(item.as_str().unwrap()));
            }
        }
        if let Some(contiguous) = expected.get("contiguous_runs").and_then(Value::as_array) {
            let visible = runtime.visible_text(text_id);
            for item in contiguous {
                assert!(visible.contains(item.as_str().unwrap()));
            }
        }
        if let Some(indexes) = expected
            .get("resolved_scalar_indexes")
            .and_then(Value::as_object)
        {
            let text = runtime.text(text_id).unwrap();
            for (name, value) in indexes {
                let anchor = anchors.get(name).unwrap();
                assert_eq!(
                    text.resolve_anchor_scalar(anchor).unwrap(),
                    value.as_u64().unwrap() as usize
                );
            }
        }
        if let Some(ranges) = expected
            .get("bold_ranges_scalars")
            .and_then(Value::as_array)
        {
            let actual = runtime
                .projected_mark_ranges(text_id, "core.bold")
                .unwrap()
                .into_iter()
                .map(|(start, end, _)| vec![start, end])
                .collect::<Vec<_>>();
            let expected = ranges
                .iter()
                .map(|range| {
                    range
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|value| value.as_u64().unwrap() as usize)
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            assert_eq!(actual, expected);
        }
        if let Some(applied) = expected.get("change_applied_count").and_then(Value::as_u64) {
            assert_eq!(accepted_count, applied as usize);
        }
    }

    fn assert_unicode_case(case: &Value) {
        let initial = case["initial"].as_str().unwrap();
        let expected = &case["expected"];
        assert_eq!(
            initial.len(),
            expected["utf8_bytes"].as_u64().unwrap() as usize
        );
        assert_eq!(
            initial.encode_utf16().count(),
            expected["utf16_code_units"].as_u64().unwrap() as usize
        );
        assert_eq!(
            initial.chars().count(),
            expected["unicode_scalars"].as_u64().unwrap() as usize
        );
        let actual = scalar_boundaries(initial);
        let expected_boundaries = expected["scalar_boundaries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["scalar"].as_u64().unwrap() as usize,
                    item["utf8"].as_u64().unwrap() as usize,
                    item["utf16"].as_u64().unwrap() as usize,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected_boundaries);
    }

    fn cbor_from_json(value: &Value) -> CborValue {
        if let Some(number) = value.get("uint").and_then(Value::as_str) {
            return CborValue::Int(number.parse::<i128>().unwrap());
        }
        if let Some(number) = value.get("int").and_then(Value::as_str) {
            return CborValue::Int(number.parse::<i128>().unwrap());
        }
        if let Some(bytes) = value.get("bytes_hex").and_then(Value::as_str) {
            return CborValue::Bytes(hex_to_bytes(bytes));
        }
        if let Some(text) = value.get("text").and_then(Value::as_str) {
            return CborValue::Text(text.to_string());
        }
        if let Some(items) = value.get("array").and_then(Value::as_array) {
            return CborValue::Array(items.iter().map(cbor_from_json).collect());
        }
        if let Some(items) = value.get("map").and_then(Value::as_array) {
            return CborValue::Map(
                items
                    .iter()
                    .map(|pair| {
                        let pair = pair.as_array().unwrap();
                        (cbor_from_json(&pair[0]), cbor_from_json(&pair[1]))
                    })
                    .collect(),
            );
        }
        panic!("unsupported CBOR fixture value: {value}");
    }

    /// The independent reducer of dataset cells: for each dataset (found by its creating operation
    /// 129) the candidates of each cell, kept as the antichain of causal maxima by an explicit pairwise
    /// happens-before test, with the greatest OperationId visible (ADR-0013, ADR-0022 rules R2 and
    /// R3). It shares nothing with the runtime's register code, so a disagreement is a finding.
    #[derive(Default)]
    struct OracleDatasets {
        datasets: BTreeMap<ComponentId, OracleDataset>,
    }

    struct OracleDataset {
        fields: Vec<DatasetField>,
        candidates: BTreeMap<(String, String), BTreeMap<OperationId, DatasetCellValue>>,
    }

    impl OracleDatasets {
        /// The visible cells of one dataset by row, then field (the greatest candidate OperationId).
        fn visible_rows(
            &self,
            dataset_id: ComponentId,
        ) -> BTreeMap<String, BTreeMap<String, DatasetCellValue>> {
            let mut rows: BTreeMap<String, BTreeMap<String, DatasetCellValue>> = BTreeMap::new();
            for ((row, field), candidates) in &self.datasets[&dataset_id].candidates {
                let (_, value) = candidates.iter().next_back().expect("a non-empty register");
                rows.entry(row.clone())
                    .or_default()
                    .insert(field.clone(), value.clone());
            }
            rows
        }

        fn candidate_count(&self, dataset_id: ComponentId, row: &str, field: &str) -> usize {
            self.datasets[&dataset_id]
                .candidates
                .get(&(row.to_owned(), field.to_owned()))
                .map_or(0, BTreeMap::len)
        }
    }

    fn oracle_table_projection(
        snapshot: &Snapshot,
        oracle: &OracleDatasets,
        component_id: ComponentId,
    ) -> TableProjection {
        let view = snapshot
            .component_kernel()
            .derived_view(component_id)
            .expect("the table view of the oracle");
        let dataset = &oracle.datasets[&view.dataset_id];
        TableProjection {
            component_id,
            dataset_id: view.dataset_id,
            fields: dataset.fields.clone(),
            rows: oracle
                .visible_rows(view.dataset_id)
                .iter()
                .map(|(row_id, cells)| TableProjectionRow {
                    row_id: row_id.clone(),
                    cells: dataset
                        .fields
                        .iter()
                        .map(|field| (field.field_id.clone(), cells.get(&field.field_id).cloned()))
                        .collect(),
                })
                .collect(),
        }
    }

    fn oracle_chart_projection(
        snapshot: &Snapshot,
        oracle: &OracleDatasets,
        component_id: ComponentId,
    ) -> ChartProjection {
        let view = snapshot
            .component_kernel()
            .derived_view(component_id)
            .expect("the chart view of the oracle");
        let collab_snapshot::kernel::DerivedViewKind::Chart {
            label_field,
            value_field,
        } = view.kind
        else {
            panic!("a chart view")
        };
        ChartProjection {
            component_id,
            dataset_id: view.dataset_id,
            label_field_id: label_field.clone(),
            value_field_id: value_field.clone(),
            points: oracle
                .visible_rows(view.dataset_id)
                .iter()
                .filter_map(|(row_id, cells)| {
                    let DatasetCellValue::Text(label) = cells.get(&label_field)? else {
                        return None;
                    };
                    let DatasetCellValue::Int(value) = cells.get(&value_field)? else {
                        return None;
                    };
                    Some(ChartPoint {
                        row_id: row_id.clone(),
                        label: label.clone(),
                        value: *value,
                    })
                })
                .collect(),
        }
    }

    fn batch_snapshot_for_changes(changes: &[Vec<u8>]) -> Result<Snapshot> {
        batch_oracle_for_changes(changes).map(|(snapshot, _)| snapshot)
    }

    /// The snapshot and the independent dataset state of a batch of changes, applied in the
    /// causal reference order (not in a delivery order).
    fn batch_oracle_for_changes(changes: &[Vec<u8>]) -> Result<(Snapshot, OracleDatasets)> {
        let mut records = BTreeMap::new();
        for bytes in changes {
            let record = ValidatedChange::decode(bytes)?;
            records.insert(record.id(), record);
        }
        let order = reference_replay_order(records.values());
        if order.len() != records.len() {
            return Err(CollabError::Structural(
                "batch oracle input is not causally closed".into(),
            ));
        }
        validate_batch_actor_streams(&records)?;
        let first = records
            .values()
            .next()
            .ok_or_else(|| CollabError::Structural("empty batch oracle input".into()))?;
        let document_id = first.body().document_id();
        let scope_id = first.body().scope_id();
        let causal = BatchCausalContext::new(&records)?;
        let mut texts = BTreeMap::new();
        let mut oracle = OracleDatasets::default();
        let mut component_kernel = collab_snapshot::kernel::ComponentKernelMetadata::default();
        let mut actor_max: BTreeMap<ActorId, u64> = BTreeMap::new();
        let mut actor_clock = BTreeMap::new();
        let mut heads = BTreeSet::new();

        for id in order {
            let record = records.get(&id).ok_or(CollabError::UnknownChange)?;
            if record.body().document_id() != document_id || record.body().scope_id() != scope_id {
                return Err(CollabError::Structural(
                    "batch oracle input crosses document or scope".into(),
                ));
            }
            actor_max
                .entry(record.body().actor_id())
                .and_modify(|max| *max = (*max).max(record.body().actor_sequence()))
                .or_insert(record.body().actor_sequence());
            actor_clock.insert(
                (record.body().actor_id(), record.body().actor_sequence()),
                id,
            );
            for dependency in record.body().dependencies() {
                heads.remove(dependency);
            }
            heads.insert(id);
            for (index, operation) in record.body().operations().iter().enumerate() {
                let operation_id = record.body().operation_id(index)?;
                if let Operation::ComponentPlacement(placement) = operation {
                    component_kernel.record_placement(collab_snapshot::kernel::PlacementLogEntry {
                        operation_id,
                        component_id: placement.component_id,
                        action: placement.action.clone(),
                    });
                }
                if let Operation::RegistryAppend(append) = operation {
                    component_kernel.append_registry_definitions(
                        &append.definitions,
                        operation_id,
                        &causal,
                    )?;
                }
                batch_apply_operation(
                    &mut texts,
                    &mut oracle,
                    &mut component_kernel,
                    scope_id,
                    operation_id,
                    operation,
                    &causal,
                )?;
            }
        }

        let actor_dependencies = records
            .iter()
            .map(|(id, record)| (*id, record.body().dependencies().iter().copied().collect()))
            .collect();
        let graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
            Version { actor_max, heads },
            actor_clock,
            actor_dependencies,
            std::iter::empty(),
        )?;
        let comments = BTreeMap::new();
        // The materialized store holds `Arc` entries (RM4.6 P3).
        let shared_texts: BTreeMap<TextId, collab_snapshot::TextEntry> = texts
            .into_iter()
            .map(|(id, text)| (id, std::sync::Arc::new(text)))
            .collect();
        let snapshot = Snapshot::from_parts(
            document_id,
            scope_id,
            &graph,
            collab_snapshot::SnapshotMaterializedRefs {
                texts: &shared_texts,
                comments: &comments,
            },
            component_kernel,
        );
        Ok((snapshot, oracle))
    }

    fn batch_apply_operation(
        texts: &mut BTreeMap<TextId, ProductionTextState>,
        oracle: &mut OracleDatasets,
        component_kernel: &mut collab_snapshot::kernel::ComponentKernelMetadata,
        scope_id: ScopeId,
        operation_id: OperationId,
        operation: &Operation,
        causal: &impl CausalContext,
    ) -> Result<()> {
        let text_id = match operation {
            Operation::TextInsertRun(insert) => Some(insert.text_id),
            Operation::TextInsertInline(insert) => Some(insert.text_id),
            Operation::TextDeleteAtoms(delete) => Some(delete.text_id),
            Operation::TextMarkSpan(mark) => Some(mark.text_id),
            Operation::CommentCreate(_) => None,
            Operation::CommentAppendMessage(_) => None,
            Operation::CommentSetStatus(_) => None,
            Operation::ComponentPlacement(_) => None,
            Operation::RegistryAppend(_) => None,
            Operation::ScopePolicySet(_) => None,
            Operation::MergeBarrier => None,
            // ADR-0022 decision 2.3: the root text is recorded in the kernel store and gets its
            // fresh state; the batch oracle never creates a text implicitly.
            Operation::RootTextCreate => {
                let text_id = component_kernel.create_root_text(operation_id)?;
                texts.insert(text_id, ProductionTextState::new(text_id));
                return Ok(());
            }
            // Generic components: the kernel store creates them and writes their registers (the
            // dataset registers are also reduced independently by `OracleDatasets`).
            Operation::ComponentCreate(create) => {
                let created =
                    component_kernel.create_generic(create, operation_id, scope_id, causal)?;
                for (_, text_id) in created.owned_texts {
                    texts
                        .entry(text_id)
                        .or_insert_with(|| ProductionTextState::new(text_id));
                }
                if create.definition.type_id == "core.dataset" {
                    let Some(CanonicalValue::Array(columns)) = create.initial_fields.get("columns")
                    else {
                        return Err(CollabError::Structural("a dataset has columns".into()));
                    };
                    let mut fields = Vec::new();
                    for column in columns {
                        let CanonicalValue::Map(entries) = column else {
                            return Err(CollabError::Structural("a column is a record".into()));
                        };
                        let get = |name: &str| {
                            entries.iter().find_map(|(key, value)| match (key, value) {
                                (CanonicalValue::Text(key), CanonicalValue::Text(value))
                                    if key == name =>
                                {
                                    Some(value.clone())
                                }
                                _ => None,
                            })
                        };
                        fields.push(DatasetField {
                            field_id: get("field_id").ok_or(CollabError::InvalidRange)?,
                            field_type: match get("type").as_deref() {
                                Some("text") => DatasetFieldType::Text,
                                Some("int") => DatasetFieldType::Int,
                                _ => return Err(CollabError::InvalidRange),
                            },
                        });
                    }
                    oracle.datasets.insert(
                        collab_history::component_id_for_create(operation_id)?,
                        OracleDataset {
                            fields,
                            candidates: BTreeMap::new(),
                        },
                    );
                }
                return Ok(());
            }
            Operation::ComponentSetField(write) => {
                component_kernel.set_generic_field(write, operation_id, causal)?;
                let Some(dataset) = oracle.datasets.get_mut(&write.component_id) else {
                    return Ok(());
                };
                if write.field != "cells" {
                    return Ok(());
                }
                let key = write.key.as_deref().ok_or(CollabError::InvalidRange)?;
                let (row, field) = collab_snapshot::kernel::parse_dataset_cell_key(key)?;
                let collab_types::MarkValue::Set(value) = &write.value else {
                    return Err(CollabError::InvalidRange);
                };
                let value = match value {
                    CanonicalValue::Text(text) => DatasetCellValue::Text(text.clone()),
                    CanonicalValue::Int(number) => DatasetCellValue::Int(
                        i64::try_from(*number).map_err(|_| CollabError::InvalidRange)?,
                    ),
                    _ => return Err(CollabError::InvalidRange),
                };
                let candidates = dataset.candidates.entry((row, field)).or_default();
                if candidates
                    .keys()
                    .any(|candidate| causal.operation_happens_before(operation_id, *candidate))
                {
                    return Ok(());
                }
                candidates.retain(|candidate, _| {
                    !causal.operation_happens_before(*candidate, operation_id)
                });
                if let Some(existing) = candidates.insert(operation_id, value.clone()) {
                    if existing != value {
                        return Err(CollabError::Structural(
                            "oracle dataset operation identity collision".into(),
                        ));
                    }
                }
                return Ok(());
            }
        };
        let Some(text_id) = text_id else {
            return Ok(());
        };
        // The causal text-creator rule (ADR-0022 decision 2.3): the creator of the text is in the
        // causal past of the operation. A text that no creator made is refused.
        component_kernel.require_text_creation_before(text_id, operation_id, causal)?;
        let state = texts.get_mut(&text_id).ok_or_else(|| {
            CollabError::Structural("the text of a created identity has no state".into())
        })?;
        state.apply_operation(operation_id, operation, causal)
    }

    fn validate_batch_actor_streams(records: &BTreeMap<ChangeId, ChangeRecord>) -> Result<()> {
        let mut actor_sequences: BTreeMap<ActorId, BTreeMap<u64, ChangeId>> = BTreeMap::new();
        for (id, record) in records {
            if actor_sequences
                .entry(record.body().actor_id())
                .or_default()
                .insert(record.body().actor_sequence(), *id)
                .is_some()
            {
                return Err(CollabError::Structural(
                    "batch oracle input contains an actor clock fork".into(),
                ));
            }
        }

        for (actor_id, sequences) in &actor_sequences {
            let Some(max_sequence) = sequences.keys().next_back().copied() else {
                continue;
            };
            for sequence in 1..=max_sequence {
                let Some(change_id) = sequences.get(&sequence).copied() else {
                    return Err(CollabError::Structural(
                        "batch oracle input has an actor sequence gap".into(),
                    ));
                };
                if sequence == 1 {
                    continue;
                }
                let previous_id = sequences.get(&(sequence - 1)).copied().ok_or_else(|| {
                    CollabError::Structural("missing previous actor sequence".into())
                })?;
                let record = records.get(&change_id).ok_or(CollabError::UnknownChange)?;
                if !record.body().dependencies().contains(&previous_id) {
                    return Err(CollabError::Structural(format!(
                        "actor {actor_id} sequence {sequence} does not depend on previous actor change"
                    )));
                }
            }
        }
        Ok(())
    }

    struct BatchCausalContext {
        actor_index: BTreeMap<(ActorId, u64), ChangeId>,
        dependencies: BTreeMap<ChangeId, Vec<ChangeId>>,
    }

    impl BatchCausalContext {
        fn new(records: &BTreeMap<ChangeId, ChangeRecord>) -> Result<Self> {
            let mut actor_index = BTreeMap::new();
            for record in records.values() {
                if actor_index
                    .insert(
                        (record.body().actor_id(), record.body().actor_sequence()),
                        record.id(),
                    )
                    .is_some()
                {
                    return Err(CollabError::Structural(
                        "batch oracle input contains an actor clock fork".into(),
                    ));
                }
            }
            Ok(Self {
                actor_index,
                dependencies: records
                    .iter()
                    .map(|(id, record)| (*id, record.body().dependencies().to_vec()))
                    .collect(),
            })
        }

        fn happens_before(&self, ancestor: ChangeId, descendant: ChangeId) -> bool {
            if ancestor == descendant {
                return false;
            }
            let mut stack = VecDeque::from([descendant]);
            let mut seen = BTreeSet::new();
            while let Some(id) = stack.pop_front() {
                if !seen.insert(id) {
                    continue;
                }
                let Some(dependencies) = self.dependencies.get(&id) else {
                    continue;
                };
                for dependency in dependencies {
                    if *dependency == ancestor {
                        return true;
                    }
                    stack.push_back(*dependency);
                }
            }
            false
        }
    }

    impl CausalContext for BatchCausalContext {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            if candidate.actor_id == current.actor_id
                && candidate.actor_sequence == current.actor_sequence
            {
                return candidate.operation_index < current.operation_index;
            }
            let Some(candidate_change) = self
                .actor_index
                .get(&(candidate.actor_id, candidate.actor_sequence))
                .copied()
            else {
                return false;
            };
            let Some(current_change) = self
                .actor_index
                .get(&(current.actor_id, current.actor_sequence))
                .copied()
            else {
                return false;
            };
            self.happens_before(candidate_change, current_change)
        }
    }

    fn permutations(items: Vec<usize>) -> Vec<Vec<usize>> {
        if items.len() <= 1 {
            return vec![items];
        }
        let mut out = Vec::new();
        for index in 0..items.len() {
            let mut rest = items.clone();
            let head = rest.remove(index);
            for mut tail in permutations(rest) {
                let mut item = vec![head];
                item.append(&mut tail);
                out.push(item);
            }
        }
        out
    }

    #[test]
    fn binary_v1_semantic_boundary_goldens() {
        let suite = command_vectors_golden();
        assert_eq!(suite.cases.len(), 10);
        let base_snap =
            Snapshot::decode_canonical(&suite.base_snapshot_blob_bytes).expect("decode base snap");
        let base_rt =
            DocumentRuntime::from_snapshot(base_snap, actor(&suite.actor_id)).expect("base rt");
        assert_eq!(
            base_rt.state_hash().unwrap().to_hex(),
            suite.base_kernel_state_hash
        );

        for case in &suite.cases {
            let snap = Snapshot::decode_canonical(&suite.base_snapshot_blob_bytes).unwrap();
            let mut rt = DocumentRuntime::from_snapshot(snap, actor(&suite.actor_id)).unwrap();
            let cmd = command_for_golden_id(&case.id, &rt);
            let res = transact_vectors(&mut rt, TransactionMetadata::default(), &[cmd])
                .unwrap_or_else(|err| panic!("command golden {} failed: {err}", case.id));
            assert_eq!(res.change_id.to_hex(), case.change_id, "case {}", case.id);
            assert_eq!(
                res.outbound_change, case.outbound_change_bytes,
                "case {}",
                case.id
            );
            assert_eq!(
                res.state_hash.to_hex(),
                case.post_kernel_state_hash,
                "case {}",
                case.id
            );
            let encoded_patches = Patch::encode_list_v1(&res.patches).unwrap();
            assert_eq!(encoded_patches, case.patches_bytes, "case {}", case.id);
            let decoded_patches = Patch::decode_list_v1(&case.patches_bytes).unwrap();
            assert_eq!(decoded_patches, res.patches, "case {}", case.id);

            // Also verify applying the frozen outbound_change_bytes to a fresh replica from base_snapshot converges.
            let peer_snap = Snapshot::decode_canonical(&suite.base_snapshot_blob_bytes).unwrap();
            let mut peer = DocumentRuntime::from_snapshot(
                peer_snap,
                actor("00000000000000000000000000000003"),
            )
            .unwrap();
            let applied = peer.apply_change(&case.outbound_change_bytes).unwrap();
            assert_eq!(applied.state_hash.to_hex(), case.post_kernel_state_hash);
            assert!(!applied.patches.is_empty(), "case {}", case.id);
        }

        // Transaction lifecycle golden
        let tx_golden = transaction_lifecycle_golden("multi-command-with-failed-step-and-abort-v1");
        let mut tx_rt = runtime_for_actor(actor(&tx_golden.actor_id));
        assert_eq!(
            tx_rt.state_hash().unwrap().to_hex(),
            tx_golden.initial_kernel_state_hash
        );
        let tx = tx_rt
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        // Step 0 creates the root text and reports its identity (ADR-0022 decision 2.3); the
        // heading's component and owned text are derived by the runtime (RM4.5 R2b), and the later
        // steps write the root text.
        let created = tx_rt.execute(tx, Command::CreateRootText).unwrap();
        let text_id = match created.created.as_slice() {
            [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
            other => panic!("a root text creation reports one root text, got {other:?}"),
        };
        assert_eq!(text_id, TextId::from_hex(&tx_golden.text_id).unwrap());
        let mut tx_placer = collab_runtime::sugar::BlockPlacer::new(&tx_rt).unwrap();
        let step1 = execute_vector(
            &mut tx_rt,
            tx,
            &mut tx_placer,
            &VectorCommand::TextBlock {
                kind: TextBlockKind::Heading { level: 1 },
                block_index: 0,
            },
        )
        .unwrap();
        assert_eq!(
            Patch::encode_list_v1(&step1.patches).unwrap(),
            tx_golden.step_1_patches_bytes
        );
        let step2 = tx_rt
            .execute(
                tx,
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "Hi🌍!".into(),
                },
            )
            .unwrap();
        assert_eq!(
            Patch::encode_list_v1(&step2.patches).unwrap(),
            tx_golden.step_2_patches_bytes
        );
        let step3_err = tx_rt
            .execute(
                tx,
                Command::DeleteText {
                    text_id,
                    start_scalar: 2,
                    end_scalar: 99,
                },
            )
            .unwrap_err();
        assert_eq!(step3_err, CollabError::InvalidRange);
        let step4 = tx_rt
            .execute(
                tx,
                Command::SetMark {
                    text_id,
                    start_scalar: 0,
                    end_scalar: 3,
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Fixed,
                },
            )
            .unwrap();
        assert_eq!(
            Patch::encode_list_v1(&step4.patches).unwrap(),
            tx_golden.step_4_patches_bytes
        );
        // Committed state must remain untouched before commit.
        assert_eq!(
            tx_rt.state_hash().unwrap().to_hex(),
            tx_golden.initial_kernel_state_hash
        );
        let committed = tx_rt.commit(tx).unwrap();
        assert_eq!(committed.change_id.to_hex(), tx_golden.committed_change_id);
        assert_eq!(
            committed.outbound_change,
            tx_golden.committed_outbound_change_bytes
        );
        assert_eq!(
            Patch::encode_list_v1(&committed.patches).unwrap(),
            tx_golden.committed_patches_bytes
        );
        assert_eq!(
            committed.state_hash.to_hex(),
            tx_golden.post_commit_kernel_state_hash
        );
        assert_eq!(
            tx_rt.visible_text(text_id),
            tx_golden.post_commit_visible_text
        );
        // Failed multi-command transact must not advance sequence or mutate committed state.
        let failed = tx_rt.transact(
            TransactionMetadata::default(),
            &[
                Command::InsertText {
                    text_id,
                    scalar_index: 4,
                    text: " NO".into(),
                },
                Command::DeleteText {
                    text_id,
                    start_scalar: 0,
                    end_scalar: 99,
                },
            ],
        );
        assert_eq!(failed.unwrap_err(), CollabError::InvalidRange);
        assert_eq!(
            tx_rt.state_hash().unwrap().to_hex(),
            tx_golden.post_commit_kernel_state_hash
        );
        let followup = tx_rt
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 4,
                    text: "?".into(),
                }],
            )
            .unwrap();
        assert_eq!(followup.change_id.to_hex(), tx_golden.followup_change_id);
        assert_eq!(
            followup.outbound_change,
            tx_golden.followup_outbound_change_bytes
        );
        assert_eq!(
            Patch::encode_list_v1(&followup.patches).unwrap(),
            tx_golden.followup_patches_bytes
        );
        assert_eq!(
            followup.state_hash.to_hex(),
            tx_golden.post_followup_kernel_state_hash
        );
        assert_eq!(
            tx_rt.visible_text(text_id),
            tx_golden.post_followup_visible_text
        );

        // Anchor vector golden
        let anchor_golden = anchor_vector_golden("text-anchor-v1-concurrent-edits");
        let a_text_id = TextId::from_hex(&anchor_golden.text_id).unwrap();
        let mut a1 = runtime_for_actor(actor(&anchor_golden.actor_1_id));
        let mut a2 = runtime_for_actor(actor(&anchor_golden.actor_2_id));
        // The base change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
        let a_base = a1
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::CreateRootText,
                    Command::InsertText {
                        text_id: a_text_id,
                        scalar_index: 0,
                        text: "ab👋cd".into(),
                    },
                ],
            )
            .unwrap();
        assert_eq!(
            a_base.created,
            vec![collab_types::CreatedIdentity::RootText(a_text_id)]
        );
        assert_eq!(a_base.change_id.to_hex(), anchor_golden.base_change_id);
        assert_eq!(a_base.outbound_change, anchor_golden.base_change_bytes);
        assert_eq!(
            Patch::encode_list_v1(&a_base.patches).unwrap(),
            anchor_golden.base_patches_bytes
        );
        assert_eq!(
            a_base.state_hash.to_hex(),
            anchor_golden.base_kernel_state_hash
        );
        a2.apply_change(&anchor_golden.base_change_bytes).unwrap();

        let start_anchor = a1
            .anchor_at(a_text_id, 0, AnchorAssociation::AfterConcurrent)
            .unwrap();
        let gap_before_anchor = a1
            .anchor_at(a_text_id, 3, AnchorAssociation::BeforeConcurrent)
            .unwrap();
        let gap_after_anchor = a1
            .anchor_at(a_text_id, 3, AnchorAssociation::AfterConcurrent)
            .unwrap();
        let end_anchor = a1
            .anchor_at(a_text_id, 5, AnchorAssociation::BeforeConcurrent)
            .unwrap();
        assert_eq!(
            encode_text_anchor_v1(&start_anchor).unwrap(),
            anchor_golden.start_anchor_bytes
        );
        assert_eq!(
            encode_text_anchor_v1(&gap_before_anchor).unwrap(),
            anchor_golden.gap_before_anchor_bytes
        );
        assert_eq!(
            encode_text_anchor_v1(&gap_after_anchor).unwrap(),
            anchor_golden.gap_after_anchor_bytes
        );
        assert_eq!(
            encode_text_anchor_v1(&end_anchor).unwrap(),
            anchor_golden.end_anchor_bytes
        );
        let decoded_anchors = [
            decode_text_anchor(
                u64::from(collab_history::TEXT_ANCHOR_FORMAT_VERSION),
                &anchor_golden.start_anchor_bytes,
            )
            .unwrap(),
            decode_text_anchor(
                u64::from(collab_history::TEXT_ANCHOR_FORMAT_VERSION),
                &anchor_golden.gap_before_anchor_bytes,
            )
            .unwrap(),
            decode_text_anchor(
                u64::from(collab_history::TEXT_ANCHOR_FORMAT_VERSION),
                &anchor_golden.gap_after_anchor_bytes,
            )
            .unwrap(),
            decode_text_anchor(
                u64::from(collab_history::TEXT_ANCHOR_FORMAT_VERSION),
                &anchor_golden.end_anchor_bytes,
            )
            .unwrap(),
        ];
        assert_eq!(
            decoded_anchors.map(|ref a| a1.resolve_anchor(a).unwrap()),
            anchor_golden.initial_resolved
        );

        let ins_apply = a1
            .apply_change(&anchor_golden.concurrent_insert_change_bytes)
            .unwrap();
        assert_eq!(
            Patch::encode_list_v1(&ins_apply.patches).unwrap(),
            anchor_golden.concurrent_insert_apply_patches_bytes
        );
        assert_eq!(
            ins_apply.state_hash.to_hex(),
            anchor_golden.post_insert_kernel_state_hash
        );
        assert_eq!(
            a1.visible_text(a_text_id),
            anchor_golden.post_insert_visible_text
        );
        assert_eq!(
            decoded_anchors.map(|ref a| a1.resolve_anchor(a).unwrap()),
            anchor_golden.post_insert_resolved
        );

        let del_apply = a1
            .apply_change(&anchor_golden.concurrent_delete_change_bytes)
            .unwrap();
        assert_eq!(
            Patch::encode_list_v1(&del_apply.patches).unwrap(),
            anchor_golden.concurrent_delete_apply_patches_bytes
        );
        assert_eq!(
            del_apply.state_hash.to_hex(),
            anchor_golden.post_delete_kernel_state_hash
        );
        assert_eq!(
            a1.visible_text(a_text_id),
            anchor_golden.post_delete_visible_text
        );
        assert_eq!(
            decoded_anchors.map(|ref a| a1.resolve_anchor(a).unwrap()),
            anchor_golden.post_delete_resolved
        );

        // Undo vector golden
        let undo_golden = undo_vector_golden("selective-insertion-undo-and-rejections-v1");
        let u_text_id = TextId::from_hex(&undo_golden.text_id).unwrap();
        let mut u_rt = runtime_for_actor(actor(&undo_golden.actor_id));
        // The first change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
        let u1 = u_rt
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::CreateRootText,
                    Command::InsertText {
                        text_id: u_text_id,
                        scalar_index: 0,
                        text: "Hello ".into(),
                    },
                ],
            )
            .unwrap();
        assert_eq!(
            u1.created,
            vec![collab_types::CreatedIdentity::RootText(u_text_id)]
        );
        assert_eq!(u1.change_id.to_hex(), undo_golden.setup_insert.change_id);
        assert_eq!(
            u1.outbound_change,
            undo_golden.setup_insert.outbound_change_bytes
        );
        assert_eq!(
            Patch::encode_list_v1(&u1.patches).unwrap(),
            undo_golden.setup_insert.patches_bytes
        );
        assert_eq!(
            u1.state_hash.to_hex(),
            undo_golden.setup_insert.post_kernel_state_hash
        );

        let u2 = u_rt
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: u_text_id,
                    scalar_index: 6,
                    text: "brave ".into(),
                }],
            )
            .unwrap();
        assert_eq!(u2.change_id.to_hex(), undo_golden.target_insert.change_id);
        assert_eq!(
            u2.outbound_change,
            undo_golden.target_insert.outbound_change_bytes
        );

        let u3 = u_rt
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: u_text_id,
                    scalar_index: 12,
                    text: "world".into(),
                }],
            )
            .unwrap();
        assert_eq!(u3.change_id.to_hex(), undo_golden.later_insert.change_id);
        assert_eq!(
            u3.outbound_change,
            undo_golden.later_insert.outbound_change_bytes
        );

        let target_cid = ChangeId::from_hex(&undo_golden.undo_target_change_id).unwrap();
        let undo_res = u_rt
            .undo_change(target_cid, TransactionMetadata::default())
            .unwrap();
        assert_eq!(undo_res.change_id.to_hex(), undo_golden.undo_change_id);
        assert_eq!(
            undo_res.outbound_change,
            undo_golden.undo_outbound_change_bytes
        );
        assert_eq!(
            Patch::encode_list_v1(&undo_res.patches).unwrap(),
            undo_golden.undo_patches_bytes
        );
        assert_eq!(
            undo_res.state_hash.to_hex(),
            undo_golden.undo_post_kernel_state_hash
        );
        assert_eq!(
            u_rt.visible_text(u_text_id),
            undo_golden.undo_post_visible_text
        );

        let u_del = u_rt
            .transact(
                TransactionMetadata::default(),
                &[Command::DeleteText {
                    text_id: u_text_id,
                    start_scalar: 5,
                    end_scalar: 11,
                }],
            )
            .unwrap();
        assert_eq!(
            u_del.change_id.to_hex(),
            undo_golden.unsupported_delete_target.change_id
        );
        assert_eq!(
            u_del.outbound_change,
            undo_golden.unsupported_delete_target.outbound_change_bytes
        );
        assert_eq!(
            u_del.state_hash.to_hex(),
            undo_golden.unsupported_delete_target.post_kernel_state_hash
        );
        let undo_del_err = u_rt
            .undo_change(u_del.change_id, TransactionMetadata::default())
            .unwrap_err();
        assert!(matches!(undo_del_err, CollabError::UnsupportedUndo(_)));
    }

    #[test]
    fn f1_connector_conformance_vector_runner_produces_canonical_digests() {
        let digests = run_connector_conformance_suite();
        assert_eq!(digests.len(), 29);
        assert_eq!(
            digests,
            pinned_connector_digests(),
            "Rust digests must equal the frozen connector-digests-v1.json pin by value"
        );
        assert_eq!(
            digests.iter().filter(|d| d.kind == "text-v1").count(),
            9,
            "9 text-v1 vectors"
        );
        assert_eq!(
            digests
                .iter()
                .filter(|d| d.kind == "replication-v1")
                .count(),
            5,
            "5 replication-v1 vectors"
        );
        assert_eq!(
            digests
                .iter()
                .filter(|d| d.kind.starts_with("binary-v1-"))
                .count(),
            15,
            "15 binary-v1 golden vectors"
        );
        // Verify fixed-mark-boundaries vs expanding-mark-boundaries produce distinct canonical hashes
        let fixed_mark = digests
            .iter()
            .find(|d| d.id == "fixed-mark-boundaries")
            .unwrap();
        let expanding_mark = digests
            .iter()
            .find(|d| d.id == "expanding-mark-boundaries")
            .unwrap();
        assert_eq!(fixed_mark.visible_text, "LabR");
        assert_eq!(expanding_mark.visible_text, "LabR");
        assert_ne!(fixed_mark.state_hash_hex, expanding_mark.state_hash_hex);
        if std::env::var_os("ARCANINE_PRINT_CONNECTOR_DIGESTS").is_some() {
            let items: Vec<serde_json::Value> = digests
                .iter()
                .map(|d| {
                    serde_json::json!({
                        "id": d.id,
                        "kind": d.kind,
                        "visibleText": d.visible_text,
                        "stateHashHex": d.state_hash_hex,
                    })
                })
                .collect();
            println!(
                "ARCANINE_CONNECTOR_DIGESTS_JSON={}",
                serde_json::to_string(&items).unwrap()
            );
        }
    }
    /// RM4.4 run 6: the multi-head golden stores its heads in the order of the frontier preimage,
    /// the frontier hash matches them, and a swapped-head canonical state is refused.
    #[test]
    fn multi_head_golden_frontier_order_is_checked() {
        let vectors: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        let case = vectors["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "multi-head-v4")
            .expect("multi-head-v4 case");
        let heads: Vec<Vec<u8>> = case["heads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|head| hex_to_bytes(head.as_str().unwrap()))
            .collect();
        assert!(heads.len() >= 2, "the golden has more than one head");
        assert!(
            heads.windows(2).all(|pair| pair[0] < pair[1]),
            "the stored heads are sorted and distinct"
        );
        let bytes = hex_to_bytes(case["snapshot_blob_hex"].as_str().unwrap());
        let snapshot = Snapshot::decode_canonical(&bytes).unwrap();
        assert_eq!(
            snapshot.frontier_hash().unwrap().to_hex(),
            case["frontier_hash"].as_str().unwrap()
        );
        let CborValue::Map(blob) = decode_canonical(&bytes).unwrap() else {
            panic!("snapshot blob is a map")
        };
        let state_bytes = match blob
            .iter()
            .find(|(key, _)| key == &CborValue::Text("canonical_state".into()))
        {
            Some((_, CborValue::Bytes(state))) => state.clone(),
            _ => panic!("blob has canonical_state"),
        };
        let mut state = decode_canonical(&state_bytes).unwrap();
        let CborValue::Map(fields) = &mut state else {
            panic!("state is a map")
        };
        let (_, value) = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("heads".into()))
            .expect("state has heads");
        let CborValue::Array(items) = value else {
            panic!("heads is an array")
        };
        assert!(items.len() >= 2);
        items.swap(0, 1);
        let swapped_state = collab_codec::encode(&state).unwrap();
        let mutated = crate::regenerate::replace_snapshot_state(&bytes, &swapped_state).unwrap();
        assert!(
            Snapshot::decode_canonical(&mutated).is_err(),
            "a swapped-head multi-head state is refused"
        );
    }

    /// RM4.4 run 6: the placed-base rejections keep the classes that HEAD a5718f6 gives for the
    /// same mutations (malformed_clock_error_classes_match_head_for_every_golden_mutation).
    #[test]
    fn placed_base_rejections_keep_the_head_classes() {
        let vectors: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        for (id, class) in [
            (
                "uncovered-dependency-placed-v4",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            // RM4.6 P2 (planner ruling 6): a dependency cycle is the wrapper's ActorClock before
            // any kernel reduction, so the placed base reports the class of an unplaced one. The
            // interim ComponentKernel(InvalidPlacement) pin of RM4.2 is replaced.
            (
                "self-dependency-cycle-placed-v4",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
        ] {
            let case = vectors["rejections"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["id"] == id)
                .unwrap_or_else(|| panic!("rejection {id}"));
            let bytes = hex_to_bytes(case["snapshot_blob_hex"].as_str().unwrap());
            let error = Snapshot::decode_canonical(&bytes).unwrap_err();
            assert_eq!(format!("{error:?}"), class, "{id}");
        }
    }

    #[test]
    fn b2_decode_effective_registry_view_validates_manifest_shape_and_sha256() {
        let rt = runtime_for_actor(actor("00000000000000000000000000000001"));
        let query_bytes =
            collab_history::encode_read_query(&collab_history::ReadQuery::EffectiveRegistry)
                .expect("encode query 8");
        let valid_view_bytes = rt.read(&query_bytes).expect("read effective registry");
        let decoded_valid = collab_history::decode_effective_registry_view(&valid_view_bytes)
            .expect("valid effective-registry-view must decode");
        assert_eq!(decoded_valid.len(), 24);

        let CborValue::Array(valid_items) =
            decode_canonical(&valid_view_bytes).expect("decode canonical view")
        else {
            panic!("effective-registry-view is a CBOR array");
        };
        let para_manifest_cbor = valid_items
            .into_iter()
            .find_map(|item| {
                let CborValue::Array(pair) = item else {
                    return None;
                };
                let CborValue::Map(entries) = &pair[1] else {
                    return None;
                };
                let is_para = entries.iter().any(|(k, v)| {
                    k == &CborValue::Text("type_id".into())
                        && v == &CborValue::Text("core.paragraph".into())
                });
                is_para.then(|| pair[1].clone())
            })
            .expect("core.paragraph manifest in effective-registry-view");

        let non_manifest_bytes =
            collab_codec::encode(&CborValue::Array(vec![CborValue::Array(vec![
                CborValue::Bytes(vec![0xaa; 32]),
                CborValue::Int(0),
            ])]))
            .expect("encode non-manifest entry");
        let non_manifest_err =
            collab_history::decode_effective_registry_view(&non_manifest_bytes).unwrap_err();
        assert!(
            matches!(non_manifest_err, CollabError::Structural(_)),
            "expected Structural error for non-manifest value, got {non_manifest_err:?}"
        );

        let forged_hash_bytes =
            collab_codec::encode(&CborValue::Array(vec![CborValue::Array(vec![
                CborValue::Bytes(vec![0xaa; 32]),
                para_manifest_cbor,
            ])]))
            .expect("encode forged-hash entry");
        let forged_hash_err =
            collab_history::decode_effective_registry_view(&forged_hash_bytes).unwrap_err();
        assert!(
            matches!(forged_hash_err, CollabError::Structural(_)),
            "expected Structural error for forged definition-hash, got {forged_hash_err:?}"
        );
    }

    #[test]
    fn b4_verify_wire_frame_round_trip_matches_collab_ws_and_rejects_mutations() {
        let kernel: Value = serde_json::from_str(KERNEL_V4_GOLDENS).unwrap();
        let kernel_frames = kernel["frames"].as_array().unwrap();
        assert_eq!(kernel_frames.len(), 9);
        for entry in kernel_frames {
            let id = entry["id"].as_str().unwrap();
            let raw = hex_to_bytes(entry["canonical_cbor_hex"].as_str().unwrap());
            let ws_frame = collab_ws::WireFrame::decode(&raw)
                .unwrap_or_else(|err| panic!("collab_ws failed on {id}: {err:?}"));
            assert_eq!(ws_frame.encode().unwrap(), raw, "collab_ws re-encode {id}");
            let tag = crate::verify_wire_frame_round_trip(&raw)
                .unwrap_or_else(|err| panic!("verify_wire_frame_round_trip failed on {id}: {err}"));
            assert_eq!(tag, ws_frame.frame_type.tag(), "tag mismatch on {id}");
        }

        let kernel_changes = kernel["changes"].as_array().unwrap();
        assert_eq!(kernel_changes.len(), 7);
        for ch in kernel_changes {
            let id = ch["id"].as_str().unwrap();
            let raw = hex_to_bytes(ch["canonical_cbor_hex"].as_str().unwrap());
            assert_eq!(
                crate::compute_change_id_hex(&raw),
                ch["change_id"].as_str().unwrap(),
                "change_id mismatch on {id}"
            );
        }

        let contract_goldens: Value = serde_json::from_str(include_str!(
            "../../../../tests/conformance/vectors/contract-goldens.json"
        ))
        .unwrap();
        let contract_frames = contract_goldens["frames"].as_array().unwrap();
        assert_eq!(contract_frames.len(), 25);
        for entry in contract_frames {
            let id = entry["id"].as_str().unwrap();
            let expected_tag = entry["tag"].as_u64().unwrap();
            let raw = hex_to_bytes(entry["canonical_cbor_hex"].as_str().unwrap());
            let ws_frame = collab_ws::WireFrame::decode(&raw)
                .unwrap_or_else(|err| panic!("collab_ws failed on {id}: {err:?}"));
            assert_eq!(ws_frame.encode().unwrap(), raw);
            let tag = crate::verify_wire_frame_round_trip(&raw)
                .unwrap_or_else(|err| panic!("verify_wire_frame_round_trip failed on {id}: {err}"));
            assert_eq!(tag, expected_tag, "contract-goldens tag mismatch on {id}");
        }

        // Negative checks: non-canonical trailing byte, wrong protocol version, unknown frame tag, non-null Ping payload.
        let mut trailing = hex_to_bytes(kernel_frames[6]["canonical_cbor_hex"].as_str().unwrap());
        trailing.push(0x00);
        assert!(crate::verify_wire_frame_round_trip(&trailing).is_err());

        let bad_version = collab_codec::encode(
            &collab_codec::canonical_map(vec![
                (
                    CborValue::Text("protocol_version".into()),
                    CborValue::Int(3),
                ),
                (CborValue::Text("frame_type".into()), CborValue::Int(11)),
                (
                    CborValue::Text("session_id".into()),
                    CborValue::Bytes(vec![1; 16]),
                ),
                (
                    CborValue::Text("document_id".into()),
                    CborValue::Bytes(vec![0; 16]),
                ),
                (CborValue::Text("scope_id".into()), CborValue::Null),
                (CborValue::Text("request_id".into()), CborValue::Null),
                (CborValue::Text("payload".into()), CborValue::Null),
                (CborValue::Text("checksum".into()), CborValue::Null),
            ])
            .unwrap(),
        )
        .unwrap();
        assert!(crate::verify_wire_frame_round_trip(&bad_version).is_err());

        let bad_ping_payload = collab_codec::encode(
            &collab_codec::canonical_map(vec![
                (
                    CborValue::Text("protocol_version".into()),
                    CborValue::Int(4),
                ),
                (CborValue::Text("frame_type".into()), CborValue::Int(11)),
                (
                    CborValue::Text("session_id".into()),
                    CborValue::Bytes(vec![1; 16]),
                ),
                (
                    CborValue::Text("document_id".into()),
                    CborValue::Bytes(vec![0; 16]),
                ),
                (CborValue::Text("scope_id".into()), CborValue::Null),
                (CborValue::Text("request_id".into()), CborValue::Null),
                (CborValue::Text("payload".into()), CborValue::Array(vec![])),
                (CborValue::Text("checksum".into()), CborValue::Null),
            ])
            .unwrap(),
        )
        .unwrap();
        assert!(crate::verify_wire_frame_round_trip(&bad_ping_payload).is_err());

        let bad_feed_entry_zero_seq = collab_codec::encode(
            &collab_codec::canonical_map(vec![
                (
                    CborValue::Text("protocol_version".into()),
                    CborValue::Int(4),
                ),
                (CborValue::Text("frame_type".into()), CborValue::Int(28)),
                (
                    CborValue::Text("session_id".into()),
                    CborValue::Bytes(vec![1; 16]),
                ),
                (
                    CborValue::Text("document_id".into()),
                    CborValue::Bytes(vec![2; 16]),
                ),
                (
                    CborValue::Text("scope_id".into()),
                    CborValue::Bytes(vec![3; 16]),
                ),
                (CborValue::Text("request_id".into()), CborValue::Int(1)),
                (
                    CborValue::Text("payload".into()),
                    CborValue::Array(vec![
                        CborValue::Array(vec![CborValue::Array(vec![
                            CborValue::Int(1),
                            CborValue::Bytes(vec![0x11; 32]),
                            CborValue::Bytes(vec![0x22; 16]),
                            CborValue::Int(0),
                            CborValue::Bytes(vec![0x33; 16]),
                            CborValue::Null,
                        ])]),
                        CborValue::Int(1),
                        CborValue::Bool(true),
                        CborValue::Bytes(vec![0x44; 32]),
                    ]),
                ),
                (CborValue::Text("checksum".into()), CborValue::Null),
            ])
            .unwrap(),
        )
        .unwrap();
        assert!(
            crate::verify_wire_frame_round_trip(&bad_feed_entry_zero_seq).is_err(),
            "verify_wire_frame_round_trip must reject feed-entry with actor_sequence == 0"
        );
    }

    #[test]
    fn catalog_parity_v1_goldens_converge_under_every_permutation() {
        let file = crate::catalog_parity_v1_goldens();
        assert_eq!(file.format_version, 1, "format_version must be 1");
        assert_eq!(file.families.len(), 51, "expected exactly 51 families");
        assert!(
            file.families.windows(2).all(|w| w[0].id < w[1].id),
            "families must be strictly sorted by id"
        );
        let observer = ActorId::from_bytes([0xee; 16]);
        let mut total_permutations = 0usize;

        let verify_runtime =
            |rt: &DocumentRuntime, family: &crate::CatalogParityFamily, ctx: &str| {
                assert_eq!(
                    rt.state_hash().unwrap().to_hex(),
                    family.kernel_state_hash,
                    "{} ({ctx}): kernel_state_hash mismatch",
                    family.id
                );
                let snap = rt.current_snapshot();
                assert_eq!(
                    snap.canonical_state_bytes().unwrap(),
                    family.canonical_state_bytes,
                    "{} ({ctx}): canonical_state_bytes mismatch",
                    family.id
                );
                assert_eq!(
                    snap.snapshot_blob_bytes().unwrap(),
                    family.snapshot_blob_bytes,
                    "{} ({ctx}): snapshot_blob_bytes mismatch",
                    family.id
                );
                assert_eq!(
                    snap.snapshot_blob_hash().unwrap().to_hex(),
                    family.snapshot_blob_hash,
                    "{} ({ctx}): snapshot_blob_hash mismatch",
                    family.id
                );
                for rd in &family.reads {
                    let actual = rt
                        .read(&rd.query_cbor_bytes)
                        .unwrap_or_else(|e| panic!("{} ({ctx}) read {}: {e:?}", family.id, rd.id));
                    assert_eq!(
                        actual, rd.view_cbor_bytes,
                        "{} ({ctx}) read {} bytes mismatch",
                        family.id, rd.id
                    );
                }
                for tp in &family.table_projections {
                    let actual = rt
                        .table_projection(tp.component_id)
                        .unwrap_or_else(|e| panic!("{} ({ctx}) table_projection: {e:?}", family.id))
                        .encode_v1()
                        .unwrap();
                    assert_eq!(
                        actual, tp.projection_cbor_bytes,
                        "{} ({ctx}) table_projection bytes mismatch",
                        family.id
                    );
                }
                for cp in &family.chart_projections {
                    let actual = rt
                        .chart_projection(cp.component_id)
                        .unwrap_or_else(|e| panic!("{} ({ctx}) chart_projection: {e:?}", family.id))
                        .encode_v1()
                        .unwrap();
                    assert_eq!(
                        actual, cp.projection_cbor_bytes,
                        "{} ({ctx}) chart_projection bytes mismatch",
                        family.id
                    );
                }
                for cpe in &family.chart_projection_errors {
                    let err = rt
                        .chart_projection(cpe.component_id)
                        .expect_err("expected chart_projection error");
                    assert_eq!(
                        err.code(),
                        cpe.expected_error,
                        "{} ({ctx}) chart_projection_error code mismatch",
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
                    crate::compute_change_id_hex(&ch.canonical_cbor_bytes),
                    ch.change_id,
                    "{}/{}: change_id mismatch",
                    family.id,
                    ch.id
                );
            }
            let perms = crate::permutations_of_indices(family.changes.len());
            let mut saw_pending = false;
            for (perm_idx, order) in perms.iter().enumerate() {
                let mut rt = DocumentRuntime::new(family.document_id, family.scope_id, observer);
                let mut last_pending = usize::MAX;
                for &idx in order {
                    let applied = rt
                        .apply_change(&family.changes[idx].canonical_cbor_bytes)
                        .unwrap_or_else(|e| {
                            panic!(
                                "{} perm {perm_idx} change {}: {e:?}",
                                family.id, family.changes[idx].id
                            )
                        });
                    if applied.pending_changes > 0 {
                        saw_pending = true;
                    }
                    last_pending = applied.pending_changes;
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
                let mut rt = DocumentRuntime::new(family.document_id, family.scope_id, observer);
                let batch: Vec<&[u8]> = if reversed {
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
                let applied = rt
                    .apply_changes(&batch)
                    .unwrap_or_else(|e| panic!("{} ({label}): {e:?}", family.id));
                assert_eq!(
                    applied.pending_changes, 0,
                    "{} ({label}): pending != 0",
                    family.id
                );
                verify_runtime(&rt, family, label);
            }

            // Snapshot restore check
            let snap = Snapshot::decode_canonical(&family.snapshot_blob_bytes)
                .unwrap_or_else(|e| panic!("{} snapshot decode: {e:?}", family.id));
            let restored = DocumentRuntime::from_snapshot(snap, observer)
                .unwrap_or_else(|e| panic!("{} from_snapshot: {e:?}", family.id));
            verify_runtime(&restored, family, "from_snapshot");
        }
        assert_eq!(total_permutations, 648);
    }
}
