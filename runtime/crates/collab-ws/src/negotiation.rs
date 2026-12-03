//! Hello and Nack payloads of the single sync protocol (ADR-0021, ADR-0022 decision 7):
//! exact artifact-tuple negotiation, the official registry SHA-256 (rule R-a), and the
//! state profiles a peer executes (rules H1 to H5).
use super::*;
use collab_types::identifier_cbor::CborId;
use collab_types::{ComponentRegistryHash, ComponentRegistryIdentity};

/// The executable artifact tuple `(change-body, canonical-state, snapshot-blob)`.
pub const EXECUTABLE_ARTIFACT_TUPLE: (u16, u16, u16) = (
    collab_types::CHANGE_FORMAT_VERSION,
    collab_snapshot::CANONICAL_STATE_EPOCH,
    collab_snapshot::SNAPSHOT_FORMAT_VERSION,
);

/// The state profiles of this build, sorted (ADR-0022 rule H1).
pub fn supported_state_profiles() -> Vec<String> {
    collab_snapshot::kernel::STATE_PROFILE_IDS
        .iter()
        .map(|id| (*id).to_owned())
        .collect()
}

/// The state-profile-id grammar of the wire (ADR-0022 decision 6). The set of profiles this
/// build executes is enforced at admission, not by the codec (RM4.4 run 7 planner ruling).
fn grammatical_state_profile(value: &str) -> bool {
    collab_snapshot::kernel::is_state_profile_identifier(value)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    pub max_frame_bytes: u64,
    pub presence: bool,
    pub change_body_versions: Vec<u16>,
    pub canonical_state_epochs: Vec<u16>,
    pub snapshot_blob_versions: Vec<u16>,
    /// official-registry-sha256 of the client (rule H1).
    pub official_registry: ComponentRegistryIdentity,
    /// The state profiles the client executes, sorted and unique (rule H1).
    pub state_profiles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHello {
    pub max_frame_bytes: u64,
    pub presence: bool,
    pub change_body_version: u16,
    pub canonical_state_epoch: u16,
    pub snapshot_blob_version: u16,
    pub state_hash: KernelStateHash,
    /// official-registry-sha256 of the room (rule H5).
    pub official_registry: ComponentRegistryIdentity,
    /// The state profiles the room uses, sorted and unique (rule H5).
    pub state_profiles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nack {
    pub code: String,
    pub diagnostic: String,
    pub artifact: Option<ArtifactKind>,
    pub offered_versions: Vec<u16>,
    pub supported_versions: Vec<u16>,
    /// Profiles the room needs and the client lacks (rule H3).
    pub required_state_profiles: Vec<String>,
    /// The room's official registry SHA-256 (rule H2).
    pub required_official_registry: Option<ComponentRegistryIdentity>,
}

impl Nack {
    pub fn new(code: &str, diagnostic: &str) -> Self {
        Self {
            code: code.into(),
            diagnostic: diagnostic.into(),
            artifact: None,
            offered_versions: Vec::new(),
            supported_versions: Vec::new(),
            required_state_profiles: Vec::new(),
            required_official_registry: None,
        }
    }
}

/// official-registry-sha256 = id32 (ADR-0022 decision 7, H1). Its single field is the
/// SHA-256 of the official registry file.
fn registry_to_cbor(registry: ComponentRegistryIdentity) -> CborValue {
    registry.hash.to_cbor()
}

fn registry_from_cbor(value: CborValue) -> WsResult<ComponentRegistryIdentity> {
    Ok(ComponentRegistryIdentity {
        hash: ComponentRegistryHash::try_from_slice(&expect_bytes(value, "registry-hash")?)?,
    })
}

fn optional_registry_to_cbor(registry: Option<ComponentRegistryIdentity>) -> CborValue {
    registry.map(registry_to_cbor).unwrap_or(CborValue::Null)
}

fn optional_registry_from_cbor(value: CborValue) -> WsResult<Option<ComponentRegistryIdentity>> {
    if value == CborValue::Null {
        Ok(None)
    } else {
        registry_from_cbor(value).map(Some)
    }
}

/// state-profile-id-set (`[+ state-profile-id]` or `[* state-profile-id]`): sorted,
/// unique, and each member matches the state-profile-id grammar.
fn canonical_state_profiles(
    values: &[String],
    allow_empty: bool,
    shape: &'static str,
) -> WsResult<()> {
    if (!allow_empty && values.is_empty())
        || values.windows(2).any(|pair| pair[0] >= pair[1])
        || values.iter().any(|value| !grammatical_state_profile(value))
    {
        return Err(WsRelayError::Protocol(format!(
            "{shape} must be a canonical sorted set of state profile identifiers"
        )));
    }
    Ok(())
}

fn state_profiles_to_cbor(
    values: &[String],
    allow_empty: bool,
    shape: &'static str,
) -> WsResult<CborValue> {
    canonical_state_profiles(values, allow_empty, shape)?;
    Ok(CborValue::Array(
        values
            .iter()
            .map(|value| CborValue::Text(value.clone()))
            .collect(),
    ))
}

fn state_profiles_from_cbor(
    value: CborValue,
    allow_empty: bool,
    shape: &'static str,
) -> WsResult<Vec<String>> {
    let values = expect_array_any(value, shape)?
        .into_iter()
        .map(|value| {
            expect_text(value, shape).map_err(|error| WsRelayError::Codec(error.to_string()))
        })
        .collect::<WsResult<Vec<_>>>()?;
    canonical_state_profiles(&values, allow_empty, shape)?;
    Ok(values)
}

fn version_from_cbor(value: CborValue, shape: &'static str) -> WsResult<u16> {
    u16::try_from(expect_u64(value, shape)?)
        .map_err(|_| WsRelayError::Protocol(format!("{shape} exceeds uint16")))
}

/// Nack pairing rules (ADR-0022 decision 7, the CDDL comment of nack-frame):
/// UnsupportedStateProfile carries profiles and no registry; ComponentRegistryMismatch
/// carries the room's official SHA-256 and no profiles; every other code carries neither.
fn validate_nack(nack: &Nack) -> WsResult<()> {
    let unsupported = nack.code == "UnsupportedArtifactVersion";
    if unsupported != nack.artifact.is_some()
        || unsupported == nack.offered_versions.is_empty()
        || unsupported == nack.supported_versions.is_empty()
    {
        return Err(WsRelayError::Protocol(
            "Nack artifact fields do not match its code".into(),
        ));
    }
    canonical_versions(&nack.offered_versions, !unsupported, "offered-versions")?;
    canonical_versions(&nack.supported_versions, !unsupported, "supported-versions")?;
    canonical_state_profiles(
        &nack.required_state_profiles,
        true,
        "required-state-profiles",
    )?;
    let pairing_valid = match nack.code.as_str() {
        "ComponentRegistryMismatch" => {
            nack.required_official_registry.is_some() && nack.required_state_profiles.is_empty()
        }
        "UnsupportedStateProfile" => {
            nack.required_official_registry.is_none() && !nack.required_state_profiles.is_empty()
        }
        _ => nack.required_official_registry.is_none() && nack.required_state_profiles.is_empty(),
    };
    if !pairing_valid {
        return Err(WsRelayError::Protocol(
            "Nack registry and profile fields do not match its code".into(),
        ));
    }
    Ok(())
}

pub(super) fn client_hello_to_cbor(hello: &ClientHello) -> WsResult<CborValue> {
    canonical_versions(&hello.change_body_versions, false, "change-body-versions")?;
    canonical_versions(
        &hello.canonical_state_epochs,
        false,
        "canonical-state-epochs",
    )?;
    canonical_versions(
        &hello.snapshot_blob_versions,
        false,
        "snapshot-blob-versions",
    )?;
    Ok(CborValue::Array(vec![
        CborValue::Int(hello.max_frame_bytes as i128),
        CborValue::Bool(hello.presence),
        versions_to_cbor(&hello.change_body_versions),
        versions_to_cbor(&hello.canonical_state_epochs),
        versions_to_cbor(&hello.snapshot_blob_versions),
        registry_to_cbor(hello.official_registry),
        state_profiles_to_cbor(&hello.state_profiles, false, "state-profiles")?,
    ]))
}

pub(super) fn client_hello_from_cbor(value: CborValue) -> WsResult<ClientHello> {
    let mut items = expect_array(value, 7, "client-hello")?.into_iter();
    let mut next = || items.next().expect("fixed length checked");
    Ok(ClientHello {
        max_frame_bytes: expect_u64(next(), "max-frame-bytes")?,
        presence: expect_bool(next(), "presence")?,
        change_body_versions: versions_from_cbor(next(), false, "change-body-versions")?,
        canonical_state_epochs: versions_from_cbor(next(), false, "canonical-state-epochs")?,
        snapshot_blob_versions: versions_from_cbor(next(), false, "snapshot-blob-versions")?,
        official_registry: registry_from_cbor(next())?,
        state_profiles: state_profiles_from_cbor(next(), false, "state-profiles")?,
    })
}

pub(super) fn server_hello_to_cbor(hello: &ServerHello) -> WsResult<CborValue> {
    Ok(CborValue::Array(vec![
        CborValue::Int(hello.max_frame_bytes as i128),
        CborValue::Bool(hello.presence),
        CborValue::Int(hello.change_body_version as i128),
        CborValue::Int(hello.canonical_state_epoch as i128),
        CborValue::Int(hello.snapshot_blob_version as i128),
        hello.state_hash.to_cbor(),
        registry_to_cbor(hello.official_registry),
        state_profiles_to_cbor(&hello.state_profiles, false, "state-profiles")?,
    ]))
}

pub(super) fn server_hello_from_cbor(value: CborValue) -> WsResult<ServerHello> {
    let mut items = expect_array(value, 8, "server-hello")?.into_iter();
    let mut next = || items.next().expect("fixed length checked");
    Ok(ServerHello {
        max_frame_bytes: expect_u64(next(), "max-frame-bytes")?,
        presence: expect_bool(next(), "presence")?,
        change_body_version: version_from_cbor(next(), "change-body version")?,
        canonical_state_epoch: version_from_cbor(next(), "canonical-state epoch")?,
        snapshot_blob_version: version_from_cbor(next(), "snapshot-blob version")?,
        state_hash: KernelStateHash::try_from_slice(expect_bytes(next(), "state-hash")?.as_slice())
            .map_err(|error| WsRelayError::Protocol(error.to_string()))?,
        official_registry: registry_from_cbor(next())?,
        state_profiles: state_profiles_from_cbor(next(), false, "state-profiles")?,
    })
}

pub(super) fn nack_to_cbor(nack: &Nack) -> WsResult<CborValue> {
    validate_nack(nack)?;
    Ok(CborValue::Array(vec![
        CborValue::Text(nack.code.clone()),
        CborValue::Text(nack.diagnostic.clone()),
        nack.artifact
            .map(artifact_kind_to_wire)
            .transpose()?
            .map(|value| CborValue::Int(value as i128))
            .unwrap_or(CborValue::Null),
        versions_to_cbor(&nack.offered_versions),
        versions_to_cbor(&nack.supported_versions),
        state_profiles_to_cbor(
            &nack.required_state_profiles,
            true,
            "required-state-profiles",
        )?,
        optional_registry_to_cbor(nack.required_official_registry),
    ]))
}

pub(super) fn nack_from_cbor(value: CborValue) -> WsResult<Nack> {
    let mut items = expect_array(value, 7, "nack")?.into_iter();
    let mut next = || items.next().expect("fixed length checked");
    let code = expect_text(next(), "nack-code")?;
    let diagnostic = expect_text(next(), "nack-diagnostic")?;
    let artifact = match next() {
        CborValue::Null => None,
        value => Some(artifact_kind_from_wire(expect_u64(
            value,
            "artifact-kind",
        )?)?),
    };
    let nack = Nack {
        code,
        diagnostic,
        artifact,
        offered_versions: versions_from_cbor(next(), true, "offered-versions")?,
        supported_versions: versions_from_cbor(next(), true, "supported-versions")?,
        required_state_profiles: state_profiles_from_cbor(next(), true, "required-state-profiles")?,
        required_official_registry: optional_registry_from_cbor(next())?,
    };
    validate_nack(&nack)?;
    Ok(nack)
}

impl WireFrame {
    /// A ClientHello for `registry`, the client's official registry SHA-256. The client
    /// advertises every state profile of this build (rule H1).
    pub fn client_hello(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        max_frame_bytes: u64,
        registry: ComponentRegistryIdentity,
    ) -> Self {
        let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ClientHello,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: None,
            payload: FramePayload::ClientHello(ClientHello {
                max_frame_bytes,
                presence: true,
                change_body_versions: vec![change_body],
                canonical_state_epochs: vec![canonical_state],
                snapshot_blob_versions: vec![snapshot_blob],
                official_registry: registry,
                state_profiles: supported_state_profiles(),
            }),
            checksum: None,
        }
    }

    /// Validates a ServerHello against the ClientHello it answers: identical headers,
    /// the executable artifact tuple offered by the client, the same official registry
    /// (rule H5), and a room profile set that is a subset of the client's (rules H3, H5).
    pub fn validate_server_hello(&self, client: &WireFrame) -> WsResult<()> {
        let FramePayload::ClientHello(offered) = &client.payload else {
            return Err(WsRelayError::Protocol("ClientHello required".into()));
        };
        let FramePayload::ServerHello(selected) = &self.payload else {
            return Err(WsRelayError::Protocol("ServerHello required".into()));
        };
        let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
        if self.protocol_version != WIRE_PROTOCOL_VERSION
            || client.protocol_version != WIRE_PROTOCOL_VERSION
            || self.frame_type != FrameType::ServerHello
            || client.frame_type != FrameType::ClientHello
            || self.session_id != client.session_id
            || self.document_id != client.document_id
            || self.scope_id != client.scope_id
            || self.request_id != client.request_id
            || (
                selected.change_body_version,
                selected.canonical_state_epoch,
                selected.snapshot_blob_version,
            ) != EXECUTABLE_ARTIFACT_TUPLE
            || !offered.change_body_versions.contains(&change_body)
            || !offered.canonical_state_epochs.contains(&canonical_state)
            || !offered.snapshot_blob_versions.contains(&snapshot_blob)
        {
            return Err(WsRelayError::Protocol(
                "server selected an unoffered or non-executable artifact tuple".into(),
            ));
        }
        if offered.official_registry != selected.official_registry {
            return Err(WsRelayError::ComponentRegistryMismatch {
                offered: offered.official_registry,
                required: selected.official_registry,
            });
        }
        let missing: Vec<String> = selected
            .state_profiles
            .iter()
            .filter(|profile| !offered.state_profiles.contains(profile))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(WsRelayError::UnsupportedStateProfile { required: missing });
        }
        Ok(())
    }
}
