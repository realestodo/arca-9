pub mod auth;
mod negotiation;
pub use auth::{
    extract_ws_upgrade_ticket, sign_room_ticket_ed25519, sign_room_ticket_hs256, AuthError,
    AuthenticatedTicket, RoomTicketClaims, RoomTicketVerifier, TicketAlgorithm, TicketPermissions,
    VerificationKey, ARCANINE_TICKET_SUBPROTOCOL_PREFIX, ARCANINE_WS_SUBPROTOCOL,
    DEFAULT_CLOCK_SKEW_SECS, MAX_CLOCK_SKEW_SECS,
};
pub use negotiation::{
    supported_state_profiles, ClientHello, Nack, ServerHello, EXECUTABLE_ARTIFACT_TUPLE,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as SyncMutex};
use std::time::Duration;

#[cfg(test)]
use collab_codec::decode_canonical;
use collab_codec::{
    canonical_map, decode_canonical_with_limits, encode, expect_array, expect_bytes, expect_text,
    expect_u64, CborValue, DecodeLimits,
};
use collab_provider::{DurableDocumentStore, ProviderError};
use collab_relay::{RelayError, RelayRoom, RelayRoomConfig};
use collab_types::identifier_cbor::CborId;
use collab_types::{
    ActorId, ArtifactKind, ChangeId, CollabError, ComponentRegistryIdentity, DocumentId,
    KernelStateHash, LimitKind, ScopeId, SnapshotBlobHash,
};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, watch, Mutex, Notify, RwLock, Semaphore};
use tokio_tungstenite::tungstenite::handshake::server::{
    Callback as WsUpgradeCallback, ErrorResponse as WsErrorResponse, Request as WsUpgradeRequest,
    Response as WsUpgradeResponse,
};
use tokio_tungstenite::tungstenite::http::header::{CONTENT_TYPE, SEC_WEBSOCKET_PROTOCOL};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

pub const WIRE_PROTOCOL_VERSION: u16 = collab_types::SYNC_PROTOCOL_FRAME_VERSION;
pub const SUPPORTED_WIRE_PROTOCOL_VERSIONS: &[u64] = &[WIRE_PROTOCOL_VERSION as u64];
pub const WIRE_PROTOCOL_FRAME_TAGS: &[u64] = &[
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
];
pub const MAX_SNAPSHOT_CHUNK_DATA_BYTES: usize = 16 * 1024 * 1024;

/// Default bound of the per-session outbound frame queue. SPEC-007
/// (Backpressure) requires bounded outbound queues; a session that keeps the
/// queue full receives a structured `SlowConsumer` Nack plus Close and is
/// dropped, so durable changes are never silently discarded — the peer
/// reconnects and recovers from the provider cursor.
pub const DEFAULT_OUTBOUND_QUEUE_FRAMES: usize = 256;
pub const DEFAULT_OUTBOUND_QUEUE_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_MAX_FRAME_BYTES: usize = 1024 * 1024;
pub const MIN_PEER_MAX_FRAME_BYTES: u64 = 512;
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
pub const DEFAULT_PRESENCE_BURST: u32 = 16;
pub const DEFAULT_PRESENCE_PER_SECOND: u32 = 20;
pub const DEFAULT_CATCH_UP_SNAPSHOT_THRESHOLD_BYTES: usize = 256 * 1024;
// Upper bound on concurrent relay submissions occupying blocking-pool
// threads across every session of this relay (and of every relay sharing the
// semaphore). When exhausted, a submission is rejected with the typed
// BlockingCapacityExhausted Nack instead of queueing unboundedly.
pub const DEFAULT_BLOCKING_PERMITS: usize = 64;
pub const DEFAULT_MAX_LOADED_ROOMS: usize = 256;
pub const DEFAULT_MAX_CONCURRENT_SESSIONS: usize = 4096;

pub type WsResult<T> = std::result::Result<T, WsRelayError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsRelayError {
    ComponentRegistryMismatch {
        offered: ComponentRegistryIdentity,
        required: ComponentRegistryIdentity,
    },
    /// The room uses state profiles that the peer does not execute (rules H3 and H5).
    UnsupportedStateProfile {
        required: Vec<String>,
    },
    Codec(String),
    Artifact(CollabError),
    Protocol(String),
    Relay(RelayError),
    Transport(String),
}

impl std::fmt::Display for WsRelayError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ComponentRegistryMismatch { offered, required } => write!(
                formatter,
                "component registry mismatch: offered {}, required {}",
                offered.hash.to_hex(),
                required.hash.to_hex()
            ),
            Self::UnsupportedStateProfile { required } => write!(
                formatter,
                "unsupported state profile: required {}",
                required.join(",")
            ),
            Self::Codec(message) => write!(formatter, "codec error: {message}"),
            Self::Artifact(error) => {
                write!(formatter, "{}", sanitize_collab_error_diagnostic(error))
            }
            Self::Protocol(message) => write!(formatter, "protocol error: {message}"),
            Self::Relay(error) => write!(formatter, "relay error: {}", relay_error_nack(error).1),
            Self::Transport(message) => write!(formatter, "transport error: {message}"),
        }
    }
}

impl std::error::Error for WsRelayError {}

impl From<collab_codec::CodecError> for WsRelayError {
    fn from(error: collab_codec::CodecError) -> Self {
        match error {
            collab_codec::CodecError::LimitExceeded { .. }
            | collab_codec::CodecError::AllocationFailed { .. } => {
                Self::Artifact(CollabError::from(error))
            }
            other => Self::Codec(other.to_string()),
        }
    }
}

impl From<CollabError> for WsRelayError {
    fn from(error: CollabError) -> Self {
        Self::Artifact(error)
    }
}

impl From<RelayError> for WsRelayError {
    fn from(error: RelayError) -> Self {
        Self::Relay(error)
    }
}

impl From<tokio_tungstenite::tungstenite::Error> for WsRelayError {
    fn from(error: tokio_tungstenite::tungstenite::Error) -> Self {
        Self::Transport(error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientOpen {
    pub max_frame_bytes: u64,
    pub presence: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerOpen {
    pub max_frame_bytes: u64,
    pub presence: bool,
    pub state_hash: KernelStateHash,
    pub registry_keys: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandRequest {
    Execute {
        command_bytes: Vec<u8>,
        undoable: bool,
        undo_group: Option<String>,
    },
    Undo,
    Redo,
    CloseUndoGroup,
    ExecuteReapplyPlan {
        plan_bytes: Vec<u8>,
        undoable: bool,
        undo_group: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResponse {
    pub change_id: Option<ChangeId>,
    pub state_hash: KernelStateHash,
    pub patches: Vec<u8>,
    pub created: Vec<u8>,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadRequest {
    Query { query_bytes: Vec<u8> },
    RegistryKeys,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadResponse {
    pub state_hash: KernelStateHash,
    pub view_bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchPush {
    pub change_ids: Vec<ChangeId>,
    pub state_hash: KernelStateHash,
    pub patches: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchUpMode {
    Auto,
    Snapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSummary {
    pub mode: CatchUpMode,
    pub actor_max: Vec<(ActorId, u64)>,
    pub heads: Vec<ChangeId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatchUpBatch {
    pub changes: Vec<Vec<u8>>,
    pub done: bool,
    pub state_hash: KernelStateHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotStart {
    pub generation: u64,
    pub snapshot_blob_hash: SnapshotBlobHash,
    pub total_bytes: u64,
    pub state_hash: KernelStateHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotChunk {
    pub offset: u64,
    pub data: Vec<u8>,
    pub done: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SealRequest {
    pub successor_document_id: DocumentId,
    pub successor_scope_id: ScopeId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeLineage {
    pub predecessor: Option<collab_types::PredecessorLink>,
    pub seal: Option<collab_types::DocumentSeal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanReapplyRequest {
    Changes(Vec<Vec<u8>>),
    Commands(Vec<Vec<u8>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanReapplyResponse {
    pub plan_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FrameType {
    ClientHello,
    ServerHello,
    VersionSummary,
    CatchUpBatch,
    ChangeBatch,
    SnapshotStart,
    SnapshotChunk,
    Ack,
    Nack,
    PresenceUpdate,
    Ping,
    Pong,
    Close,
    ClientOpen,
    ServerOpen,
    CommandRequest,
    CommandResponse,
    ReadRequest,
    ReadResponse,
    PatchPush,
    SealRequest,
    LineageRequest,
    ScopeLineage,
    PlanReapplyRequest,
    PlanReapplyResponse,
}

impl FrameType {
    pub const fn tag(self) -> u64 {
        match self {
            Self::ClientHello => 1,
            Self::ServerHello => 2,
            Self::VersionSummary => 3,
            Self::CatchUpBatch => 4,
            Self::ChangeBatch => 5,
            Self::SnapshotStart => 6,
            Self::SnapshotChunk => 7,
            Self::Ack => 8,
            Self::Nack => 9,
            Self::PresenceUpdate => 10,
            Self::Ping => 11,
            Self::Pong => 12,
            Self::Close => 13,
            Self::ClientOpen => 14,
            Self::ServerOpen => 15,
            Self::CommandRequest => 16,
            Self::CommandResponse => 17,
            Self::ReadRequest => 18,
            Self::ReadResponse => 19,
            Self::PatchPush => 20,
            Self::SealRequest => 21,
            Self::LineageRequest => 22,
            Self::ScopeLineage => 23,
            Self::PlanReapplyRequest => 24,
            Self::PlanReapplyResponse => 25,
        }
    }

    fn from_tag(tag: u64) -> WsResult<Self> {
        match tag {
            1 => Ok(Self::ClientHello),
            2 => Ok(Self::ServerHello),
            3 => Ok(Self::VersionSummary),
            4 => Ok(Self::CatchUpBatch),
            5 => Ok(Self::ChangeBatch),
            6 => Ok(Self::SnapshotStart),
            7 => Ok(Self::SnapshotChunk),
            8 => Ok(Self::Ack),
            9 => Ok(Self::Nack),
            10 => Ok(Self::PresenceUpdate),
            11 => Ok(Self::Ping),
            12 => Ok(Self::Pong),
            13 => Ok(Self::Close),
            14 => Ok(Self::ClientOpen),
            15 => Ok(Self::ServerOpen),
            16 => Ok(Self::CommandRequest),
            17 => Ok(Self::CommandResponse),
            18 => Ok(Self::ReadRequest),
            19 => Ok(Self::ReadResponse),
            20 => Ok(Self::PatchPush),
            21 => Ok(Self::SealRequest),
            22 => Ok(Self::LineageRequest),
            23 => Ok(Self::ScopeLineage),
            24 => Ok(Self::PlanReapplyRequest),
            25 => Ok(Self::PlanReapplyResponse),
            _ => Err(WsRelayError::Protocol(format!(
                "unsupported frame type tag {tag}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FramePayload {
    ClientHello(ClientHello),
    ServerHello(ServerHello),
    VersionSummary(VersionSummary),
    CatchUpBatch(CatchUpBatch),
    ChangeBatch {
        changes: Vec<Vec<u8>>,
    },
    SnapshotStart(SnapshotStart),
    SnapshotChunk(SnapshotChunk),
    Ack {
        durable_ids: Vec<ChangeId>,
        existing_ids: Vec<ChangeId>,
    },
    Nack(Nack),
    PresenceUpdate {
        sequence: u64,
        body: Vec<u8>,
    },
    Ping,
    Pong,
    Close,
    ClientOpen(ClientOpen),
    ServerOpen(ServerOpen),
    CommandRequest(CommandRequest),
    CommandResponse(CommandResponse),
    ReadRequest(ReadRequest),
    ReadResponse(ReadResponse),
    PatchPush(PatchPush),
    SealRequest(SealRequest),
    LineageRequest,
    ScopeLineage(ScopeLineage),
    PlanReapplyRequest(PlanReapplyRequest),
    PlanReapplyResponse(PlanReapplyResponse),
}

impl FramePayload {
    fn frame_type(&self) -> FrameType {
        match self {
            Self::ClientHello(_) => FrameType::ClientHello,
            Self::ServerHello(_) => FrameType::ServerHello,
            Self::VersionSummary(_) => FrameType::VersionSummary,
            Self::CatchUpBatch(_) => FrameType::CatchUpBatch,
            Self::ChangeBatch { .. } => FrameType::ChangeBatch,
            Self::SnapshotStart(_) => FrameType::SnapshotStart,
            Self::SnapshotChunk(_) => FrameType::SnapshotChunk,
            Self::Ack { .. } => FrameType::Ack,
            Self::Nack(_) => FrameType::Nack,
            Self::PresenceUpdate { .. } => FrameType::PresenceUpdate,
            Self::Ping => FrameType::Ping,
            Self::Pong => FrameType::Pong,
            Self::Close => FrameType::Close,
            Self::ClientOpen(_) => FrameType::ClientOpen,
            Self::ServerOpen(_) => FrameType::ServerOpen,
            Self::CommandRequest(_) => FrameType::CommandRequest,
            Self::CommandResponse(_) => FrameType::CommandResponse,
            Self::ReadRequest(_) => FrameType::ReadRequest,
            Self::ReadResponse(_) => FrameType::ReadResponse,
            Self::PatchPush(_) => FrameType::PatchPush,
            Self::SealRequest(_) => FrameType::SealRequest,
            Self::LineageRequest => FrameType::LineageRequest,
            Self::ScopeLineage(_) => FrameType::ScopeLineage,
            Self::PlanReapplyRequest(_) => FrameType::PlanReapplyRequest,
            Self::PlanReapplyResponse(_) => FrameType::PlanReapplyResponse,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireFrame {
    pub protocol_version: u16,
    pub frame_type: FrameType,
    pub session_id: ActorId,
    pub document_id: DocumentId,
    pub scope_id: Option<ScopeId>,
    pub request_id: Option<u64>,
    pub payload: FramePayload,
    pub checksum: Option<Vec<u8>>,
}

impl WireFrame {
    pub fn client_open(
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        max_frame_bytes: u64,
        presence: bool,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ClientOpen,
            session_id: ActorId::from_bytes([0; 16]),
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::ClientOpen(ClientOpen {
                max_frame_bytes,
                presence,
            }),
            checksum: None,
        }
    }

    pub fn command_execute(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        command_bytes: Vec<u8>,
        undoable: bool,
        undo_group: Option<String>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::CommandRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::CommandRequest(CommandRequest::Execute {
                command_bytes,
                undoable,
                undo_group,
            }),
            checksum: None,
        }
    }

    pub fn command_undo(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::CommandRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::CommandRequest(CommandRequest::Undo),
            checksum: None,
        }
    }

    pub fn command_redo(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::CommandRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::CommandRequest(CommandRequest::Redo),
            checksum: None,
        }
    }

    pub fn command_close_undo_group(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::CommandRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::CommandRequest(CommandRequest::CloseUndoGroup),
            checksum: None,
        }
    }

    pub fn command_execute_reapply_plan(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        plan_bytes: Vec<u8>,
        undoable: bool,
        undo_group: Option<String>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::CommandRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::CommandRequest(CommandRequest::ExecuteReapplyPlan {
                plan_bytes,
                undoable,
                undo_group,
            }),
            checksum: None,
        }
    }

    pub fn seal_request(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::SealRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::SealRequest(SealRequest {
                successor_document_id,
                successor_scope_id,
            }),
            checksum: None,
        }
    }

    pub fn lineage_request(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::LineageRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::LineageRequest,
            checksum: None,
        }
    }

    pub fn scope_lineage(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: Option<u64>,
        predecessor: Option<collab_types::PredecessorLink>,
        seal: Option<collab_types::DocumentSeal>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ScopeLineage,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id,
            payload: FramePayload::ScopeLineage(ScopeLineage { predecessor, seal }),
            checksum: None,
        }
    }

    pub fn plan_reapply_changes(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        changes: Vec<Vec<u8>>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::PlanReapplyRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::PlanReapplyRequest(PlanReapplyRequest::Changes(changes)),
            checksum: None,
        }
    }

    pub fn plan_reapply_commands(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        commands: Vec<Vec<u8>>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::PlanReapplyRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::PlanReapplyRequest(PlanReapplyRequest::Commands(commands)),
            checksum: None,
        }
    }

    pub fn plan_reapply_response(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        plan_bytes: Vec<u8>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::PlanReapplyResponse,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::PlanReapplyResponse(PlanReapplyResponse { plan_bytes }),
            checksum: None,
        }
    }

    pub fn read_query(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        query_bytes: Vec<u8>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ReadRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::ReadRequest(ReadRequest::Query { query_bytes }),
            checksum: None,
        }
    }

    pub fn read_registry_keys(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ReadRequest,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::ReadRequest(ReadRequest::RegistryKeys),
            checksum: None,
        }
    }

    pub fn change_batch(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        changes: Vec<Vec<u8>>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ChangeBatch,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::ChangeBatch { changes },
            checksum: None,
        }
    }

    pub fn presence_update(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        sequence: u64,
        body: Vec<u8>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::PresenceUpdate,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: None,
            payload: FramePayload::PresenceUpdate { sequence, body },
            checksum: None,
        }
    }

    pub fn ping(session_id: ActorId, document_id: DocumentId, scope_id: ScopeId) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::Ping,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: None,
            payload: FramePayload::Ping,
            checksum: None,
        }
    }

    pub fn close(session_id: ActorId, document_id: DocumentId, scope_id: ScopeId) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::Close,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: None,
            payload: FramePayload::Close,
            checksum: None,
        }
    }

    pub fn version_summary(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        mode: CatchUpMode,
        actor_max: Vec<(ActorId, u64)>,
        heads: Vec<ChangeId>,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::VersionSummary,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::VersionSummary(VersionSummary {
                mode,
                actor_max,
                heads,
            }),
            checksum: None,
        }
    }

    pub fn catch_up_batch(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        changes: Vec<Vec<u8>>,
        done: bool,
        state_hash: KernelStateHash,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::CatchUpBatch,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::CatchUpBatch(CatchUpBatch {
                changes,
                done,
                state_hash,
            }),
            checksum: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn snapshot_start(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        generation: u64,
        snapshot_blob_hash: SnapshotBlobHash,
        total_bytes: u64,
        state_hash: KernelStateHash,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::SnapshotStart,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::SnapshotStart(SnapshotStart {
                generation,
                snapshot_blob_hash,
                total_bytes,
                state_hash,
            }),
            checksum: None,
        }
    }

    pub fn snapshot_chunk(
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
        request_id: u64,
        offset: u64,
        data: Vec<u8>,
        done: bool,
    ) -> Self {
        Self {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::SnapshotChunk,
            session_id,
            document_id,
            scope_id: Some(scope_id),
            request_id: Some(request_id),
            payload: FramePayload::SnapshotChunk(SnapshotChunk { offset, data, done }),
            checksum: None,
        }
    }

    pub fn encode(&self) -> WsResult<Vec<u8>> {
        encode(&self.to_cbor()?).map_err(WsRelayError::from)
    }

    /// Byte-identical to [`WireFrame::encode`], but consumes the frame so the
    /// payload moves into the encoder instead of being cloned.
    pub fn into_encoded(self) -> WsResult<Vec<u8>> {
        encode(&self.into_cbor()?).map_err(WsRelayError::from)
    }

    pub fn decode(bytes: &[u8]) -> WsResult<Self> {
        Self::decode_with_max_bytes(bytes, DEFAULT_MAX_FRAME_BYTES)
    }

    pub fn decode_with_max_bytes(bytes: &[u8], max_frame_bytes: usize) -> WsResult<Self> {
        // `decode_canonical` already enforces CBOR-level canonicality (shortest
        // integers, sorted/unique map keys, definite lengths) and `from_cbor`
        // rejects unknown fields and out-of-shape payloads, including a strict
        // null payload for Ping/Pong/Close. Those checks make the decode<->encode
        // round-trip total, so re-encoding to compare bytes is redundant work on
        // every inbound frame.
        let value = decode_canonical_with_limits(bytes, DecodeLimits::frame(max_frame_bytes))?;
        Self::from_cbor(value)
    }

    fn to_cbor(&self) -> WsResult<CborValue> {
        self.guard_encodable()?;
        self.assemble_cbor(payload_to_cbor(&self.payload)?)
    }

    /// Encode by moving the payload out of the frame instead of copying it.
    /// The fan-out path owns its frame, and a `ChangeBatch` payload would
    /// otherwise be copied once into the CBOR tree before `encode` copies it
    /// again into the output buffer.
    fn into_cbor(mut self) -> WsResult<CborValue> {
        self.guard_encodable()?;
        // The guard already proved frame_type matches the real payload; the
        // placeholder is never observed because assembly only reads headers.
        let payload = std::mem::replace(&mut self.payload, FramePayload::Ping);
        let payload = payload_into_cbor(payload)?;
        self.assemble_cbor(payload)
    }

    fn guard_encodable(&self) -> WsResult<()> {
        if self.protocol_version != WIRE_PROTOCOL_VERSION {
            return Err(CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::SyncProtocolFrame,
                requested: u64::from(self.protocol_version),
                supported: SUPPORTED_WIRE_PROTOCOL_VERSIONS,
            }
            .into());
        }
        if self.frame_type != self.payload.frame_type() {
            return Err(WsRelayError::Protocol(
                "frame type does not match payload type".into(),
            ));
        }
        Ok(())
    }

    fn assemble_cbor(&self, payload: CborValue) -> WsResult<CborValue> {
        canonical_map(vec![
            (
                CborValue::Text("protocol_version".into()),
                CborValue::Int(self.protocol_version as i128),
            ),
            (
                CborValue::Text("frame_type".into()),
                CborValue::Int(self.frame_type.tag() as i128),
            ),
            (
                CborValue::Text("session_id".into()),
                self.session_id.to_cbor(),
            ),
            (
                CborValue::Text("document_id".into()),
                self.document_id.to_cbor(),
            ),
            (
                CborValue::Text("scope_id".into()),
                optional_scope_to_cbor(self.scope_id),
            ),
            (
                CborValue::Text("request_id".into()),
                self.request_id
                    .map(|value| CborValue::Int(value as i128))
                    .unwrap_or(CborValue::Null),
            ),
            (CborValue::Text("payload".into()), payload),
            (
                CborValue::Text("checksum".into()),
                self.checksum
                    .as_ref()
                    .map(|bytes| CborValue::Bytes(bytes.clone()))
                    .unwrap_or(CborValue::Null),
            ),
        ])
        .map_err(WsRelayError::from)
    }

    fn from_cbor(value: CborValue) -> WsResult<Self> {
        let mut fields = map_fields(value)?;
        let requested_version =
            expect_u64(take_field(&mut fields, "protocol_version")?, "version")?;
        if !SUPPORTED_WIRE_PROTOCOL_VERSIONS.contains(&requested_version) {
            return Err(CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::SyncProtocolFrame,
                requested: requested_version,
                supported: SUPPORTED_WIRE_PROTOCOL_VERSIONS,
            }
            .into());
        }
        let protocol_version = requested_version as u16;
        let frame_type = FrameType::from_tag(expect_u64(
            take_field(&mut fields, "frame_type")?,
            "frame-type",
        )?)?;
        let session_id = ActorId::try_from_slice(
            expect_bytes(take_field(&mut fields, "session_id")?, "session-id")?.as_slice(),
        )
        .map_err(|error| WsRelayError::Protocol(error.to_string()))?;
        let document_id = DocumentId::try_from_slice(
            expect_bytes(take_field(&mut fields, "document_id")?, "document-id")?.as_slice(),
        )
        .map_err(|error| WsRelayError::Protocol(error.to_string()))?;
        let scope_id = optional_scope_from_cbor(take_field(&mut fields, "scope_id")?)?;
        let request_id = match take_field(&mut fields, "request_id")? {
            CborValue::Null => None,
            value => Some(expect_u64(value, "request-id")?),
        };
        let payload = payload_from_cbor(frame_type, take_field(&mut fields, "payload")?)?;
        let checksum = match take_field(&mut fields, "checksum")? {
            CborValue::Null => None,
            value => Some(expect_bytes(value, "checksum")?),
        };
        if !fields.is_empty() {
            return Err(WsRelayError::Codec(
                "wire frame contains unknown fields".into(),
            ));
        }
        Ok(Self {
            protocol_version,
            frame_type,
            session_id,
            document_id,
            scope_id,
            request_id,
            payload,
            checksum,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceState {
    pub session_id: ActorId,
    pub sequence: u64,
    pub body: Vec<u8>,
}

/// Frames travel the outbound queue pre-encoded and shared, so a fan-out
/// encodes once and every session writer reuses the same bytes.
type OutboundBytes = Arc<Vec<u8>>;

#[derive(Debug)]
enum WriterPayload {
    Binary(OutboundBytes),
    WsPong(Vec<u8>),
}

#[derive(Debug)]
struct QueuedByteLease {
    counter: Arc<AtomicUsize>,
    drained: Arc<Notify>,
    byte_len: usize,
}

impl Drop for QueuedByteLease {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.byte_len, Ordering::AcqRel);
        self.drained.notify_waiters();
    }
}

#[derive(Debug)]
struct QueuedItem {
    payload: WriterPayload,
    _lease: QueuedByteLease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnqueueError {
    Full,
    Closed,
}

#[derive(Debug, Clone)]
struct SessionSender {
    tx: mpsc::Sender<QueuedItem>,
    queued_bytes: Arc<AtomicUsize>,
    drained: Arc<Notify>,
    max_queue_bytes: usize,
    peer_max_frame_bytes: usize,
}

struct SessionReceiver {
    rx: mpsc::Receiver<QueuedItem>,
}

impl SessionSender {
    fn channel(
        frame_capacity: usize,
        max_queue_bytes: usize,
        peer_max_frame_bytes: usize,
    ) -> (Self, SessionReceiver) {
        let (tx, rx) = mpsc::channel(frame_capacity.max(1));
        (
            Self {
                tx,
                queued_bytes: Arc::new(AtomicUsize::new(0)),
                drained: Arc::new(Notify::new()),
                max_queue_bytes: max_queue_bytes.max(1),
                peer_max_frame_bytes,
            },
            SessionReceiver { rx },
        )
    }

    fn reserve_lease(&self, byte_len: usize) -> Option<QueuedByteLease> {
        self.queued_bytes
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                let next = current.checked_add(byte_len)?;
                (next <= self.max_queue_bytes).then_some(next)
            })
            .ok()
            .map(|_| QueuedByteLease {
                counter: Arc::clone(&self.queued_bytes),
                drained: Arc::clone(&self.drained),
                byte_len,
            })
    }

    fn try_send_binary(&self, bytes: OutboundBytes) -> std::result::Result<(), EnqueueError> {
        if self.tx.is_closed() {
            return Err(EnqueueError::Closed);
        }
        let Some(lease) = self.reserve_lease(bytes.len()) else {
            return Err(EnqueueError::Full);
        };
        let item = QueuedItem {
            payload: WriterPayload::Binary(bytes),
            _lease: lease,
        };
        match self.tx.try_send(item) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(EnqueueError::Full),
            Err(TrySendError::Closed(_)) => Err(EnqueueError::Closed),
        }
    }

    async fn send_binary_backpressured(
        &self,
        bytes: OutboundBytes,
        timeout: Duration,
    ) -> std::result::Result<(), EnqueueError> {
        if bytes.len() > self.max_queue_bytes {
            return Err(EnqueueError::Full);
        }
        let deadline = tokio::time::Instant::now() + timeout;
        let mpsc_permit = match tokio::time::timeout_at(deadline, self.tx.reserve()).await {
            Ok(Ok(permit)) => permit,
            Ok(Err(_)) => return Err(EnqueueError::Closed),
            Err(_) => return Err(EnqueueError::Full),
        };
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(lease) = self.reserve_lease(bytes.len()) {
                mpsc_permit.send(QueuedItem {
                    payload: WriterPayload::Binary(bytes),
                    _lease: lease,
                });
                return Ok(());
            }
            if self.tx.is_closed() {
                return Err(EnqueueError::Closed);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Err(EnqueueError::Full);
            }
        }
    }

    fn try_send_ws_pong(&self, payload: Vec<u8>) -> std::result::Result<(), EnqueueError> {
        if payload.len() > 125 {
            return Ok(());
        }
        if self.tx.is_closed() {
            return Err(EnqueueError::Closed);
        }
        let Some(lease) = self.reserve_lease(payload.len()) else {
            return Err(EnqueueError::Full);
        };
        let item = QueuedItem {
            payload: WriterPayload::WsPong(payload),
            _lease: lease,
        };
        match self.tx.try_send(item) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(EnqueueError::Full),
            Err(TrySendError::Closed(_)) => Err(EnqueueError::Closed),
        }
    }
}

impl SessionReceiver {
    async fn recv(&mut self) -> Option<QueuedItem> {
        self.rx.recv().await
    }

    #[cfg(test)]
    fn try_recv(&mut self) -> std::result::Result<OutboundBytes, mpsc::error::TryRecvError> {
        match self.rx.try_recv()? {
            QueuedItem {
                payload: WriterPayload::Binary(bytes),
                ..
            } => Ok(bytes),
            QueuedItem {
                payload: WriterPayload::WsPong(bytes),
                ..
            } => Ok(Arc::new(bytes)),
        }
    }
}

/// Terminal frames (e.g. `(Nack, Close)`) and optional RFC 6455 `CloseFrame`
/// delivered over a dedicated oneshot so they bypass a full outbound queue.
#[derive(Debug)]
enum PreparedControlSend {
    Sent,
    CloseLimitExceeded(String),
    CloseSlowConsumer,
}

#[derive(Debug)]
struct TerminalSignal {
    frames: Vec<OutboundBytes>,
    ws_close: Option<CloseFrame<'static>>,
}

fn lock_sync<T>(mutex: &SyncMutex<T>) -> WsResult<std::sync::MutexGuard<'_, T>> {
    mutex
        .lock()
        .map_err(|_| WsRelayError::Transport("internal relay lock poisoned".into()))
}

fn lock_sync_recover<T>(mutex: &SyncMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug)]
struct SessionCapacityLease {
    active_sessions: Arc<AtomicUsize>,
}

impl Drop for SessionCapacityLease {
    fn drop(&mut self) {
        self.active_sessions.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug, Clone)]
struct SessionCapacityLimiter {
    active: Arc<AtomicUsize>,
    max: usize,
}

impl SessionCapacityLimiter {
    fn new(max: usize) -> Self {
        Self {
            active: Arc::new(AtomicUsize::new(0)),
            max: max.max(1),
        }
    }

    fn try_acquire(&self) -> Option<SessionCapacityLease> {
        self.active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < self.max).then(|| current + 1)
            })
            .ok()
            .map(|_| SessionCapacityLease {
                active_sessions: Arc::clone(&self.active),
            })
    }
}

#[derive(Debug)]
struct SessionEntry {
    registration_id: u64,
    sender: SessionSender,
    terminal: Option<oneshot::Sender<TerminalSignal>>,
    cancel_reader: watch::Sender<bool>,
    accepts_presence: bool,
    is_thin: bool,
    _capacity_lease: SessionCapacityLease,
}

#[derive(Debug, Clone)]
struct RegisteredPresence {
    registration_id: u64,
    state: PresenceState,
}

struct ThinSessionOpenGuard<P>
where
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    room: Arc<RwLock<RelayRoom<P>>>,
    session_id: ActorId,
    armed: bool,
}

impl<P> Drop for ThinSessionOpenGuard<P>
where
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    fn drop(&mut self) {
        if self.armed {
            if let Ok(mut room) = self.room.try_write() {
                room.close_thin_session(self.session_id);
            } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let room = Arc::clone(&self.room);
                let session_id = self.session_id;
                handle.spawn(async move {
                    room.write().await.close_thin_session(session_id);
                });
            }
        }
    }
}

struct SessionGuard<P>
where
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    relay: WebSocketRelay<P>,
    session_id: ActorId,
    registration_id: u64,
    needs_thin_cleanup: bool,
    writer: Option<tokio::task::JoinHandle<WsResult<()>>>,
}

impl<P> Drop for SessionGuard<P>
where
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    fn drop(&mut self) {
        let owned_entry = self
            .relay
            .remove_session_and_presence_if_owner(self.session_id, self.registration_id);
        if let Some(writer) = self.writer.take() {
            writer.abort();
        }
        let should_close_thin = match owned_entry {
            Some(entry) => entry.is_thin,
            None => self.needs_thin_cleanup,
        };
        if should_close_thin {
            if let Ok(mut room) = self.relay.room.try_write() {
                room.close_thin_session(self.session_id);
            } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let room = Arc::clone(&self.relay.room);
                let session_id = self.session_id;
                handle.spawn(async move {
                    room.write().await.close_thin_session(session_id);
                });
            }
        }
    }
}

pub struct WebSocketRelay<P> {
    registry_identity: ComponentRegistryIdentity,
    /// The state profiles used by the room's effective registry, sorted (rules H3, H5).
    state_profiles: Vec<String>,
    document_id: DocumentId,
    scope_id: ScopeId,
    max_frame_bytes: usize,
    outbound_queue_frames: usize,
    outbound_queue_bytes: usize,
    handshake_timeout: Duration,
    heartbeat_interval: Duration,
    idle_timeout: Duration,
    presence_burst: u32,
    presence_per_second: u32,
    catch_up_snapshot_threshold_bytes: usize,
    session_limiter: SessionCapacityLimiter,
    room: Arc<RwLock<RelayRoom<P>>>,
    thin_order_lock: Arc<Mutex<()>>,
    sessions: Arc<SyncMutex<BTreeMap<ActorId, SessionEntry>>>,
    presence: Arc<SyncMutex<BTreeMap<ActorId, RegisteredPresence>>>,
    next_registration_id: Arc<AtomicU64>,
    blocking_permits: Arc<Semaphore>,
    multi_room_slots: Option<Arc<SyncMutex<RoomSlotMap<P>>>>,
    auth_verifier: Option<Arc<RoomTicketVerifier>>,
}

impl<P> Clone for WebSocketRelay<P> {
    fn clone(&self) -> Self {
        Self {
            registry_identity: self.registry_identity,
            state_profiles: self.state_profiles.clone(),
            document_id: self.document_id,
            scope_id: self.scope_id,
            max_frame_bytes: self.max_frame_bytes,
            outbound_queue_frames: self.outbound_queue_frames,
            outbound_queue_bytes: self.outbound_queue_bytes,
            handshake_timeout: self.handshake_timeout,
            heartbeat_interval: self.heartbeat_interval,
            idle_timeout: self.idle_timeout,
            presence_burst: self.presence_burst,
            presence_per_second: self.presence_per_second,
            catch_up_snapshot_threshold_bytes: self.catch_up_snapshot_threshold_bytes,
            session_limiter: self.session_limiter.clone(),
            room: self.room.clone(),
            thin_order_lock: self.thin_order_lock.clone(),
            sessions: self.sessions.clone(),
            presence: self.presence.clone(),
            next_registration_id: self.next_registration_id.clone(),
            blocking_permits: self.blocking_permits.clone(),
            multi_room_slots: self.multi_room_slots.clone(),
            auth_verifier: self.auth_verifier.clone(),
        }
    }
}

fn binary_payload(bytes: OutboundBytes) -> Vec<u8> {
    // Single-recipient frames hold the only reference and move without a
    // copy; fan-out recipients share the encoding and pay one memcpy each.
    Arc::try_unwrap(bytes).unwrap_or_else(|shared| (*shared).clone())
}

fn truncate_close_reason(reason: &str) -> String {
    const MAX_REASON_BYTES: usize = 120;
    if reason.len() <= MAX_REASON_BYTES {
        return reason.to_owned();
    }
    let mut end = MAX_REASON_BYTES;
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    reason[..end].to_owned()
}

fn close_frame_for_decode_error(error: &WsRelayError) -> CloseFrame<'static> {
    match error {
        WsRelayError::Artifact(CollabError::LimitExceeded {
            limit,
            actual,
            maximum,
        }) => CloseFrame {
            code: CloseCode::Policy,
            reason: truncate_close_reason(&format!(
                "LimitExceeded: {} actual={actual} maximum={maximum}",
                limit.registry_name()
            ))
            .into(),
        },
        other => CloseFrame {
            code: CloseCode::Protocol,
            reason: truncate_close_reason(&other.to_string()).into(),
        },
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct EnvelopeHints {
    session_id: Option<ActorId>,
    document_id: Option<DocumentId>,
    scope_id: Option<ScopeId>,
    request_id: Option<u64>,
}

fn extract_envelope_hints(bytes: &[u8], max_frame_bytes: usize) -> EnvelopeHints {
    let Ok(CborValue::Map(items)) =
        decode_canonical_with_limits(bytes, DecodeLimits::frame(max_frame_bytes))
    else {
        return EnvelopeHints::default();
    };
    let mut hints = EnvelopeHints::default();
    for (key, value) in items {
        if let CborValue::Text(name) = key {
            match (name.as_str(), value) {
                ("session_id", value) => {
                    hints.session_id = ActorId::from_cbor_as(value, "session-id").ok();
                }
                ("document_id", value) => {
                    hints.document_id = DocumentId::from_cbor_as(value, "document-id").ok();
                }
                ("scope_id", value) => {
                    hints.scope_id = ScopeId::from_cbor_as(value, "scope-id").ok();
                }
                ("request_id", CborValue::Int(raw)) => {
                    hints.request_id = u64::try_from(raw).ok();
                }
                _ => {}
            }
        }
    }
    hints
}

fn decode_binary_frame_with_max(bytes: &[u8], max_frame_bytes: usize) -> WsResult<WireFrame> {
    if bytes.len() > max_frame_bytes {
        return Err(CollabError::limit_exceeded(
            LimitKind::CborInputBytes,
            bytes.len(),
            max_frame_bytes,
        )
        .into());
    }
    WireFrame::decode_with_max_bytes(bytes, max_frame_bytes)
}

async fn send_session_capacity_rejection<S>(
    sink: &mut SplitSink<WebSocketStream<S>, Message>,
    first: &WireFrame,
    document_id: DocumentId,
    scope_id: Option<ScopeId>,
) -> WsResult<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let nack = nack_for_target(
        first,
        document_id,
        scope_id,
        "SessionCapacityExceeded",
        "maximum concurrent relay sessions reached",
    );
    let close = close_for_target(first.session_id, document_id, scope_id);
    let _ = sink.send(Message::Binary(nack.encode()?)).await;
    let _ = sink.send(Message::Binary(close.encode()?)).await;
    let _ = sink
        .send(Message::Close(Some(CloseFrame {
            code: CloseCode::Policy,
            reason: "maximum concurrent relay sessions reached".into(),
        })))
        .await;
    Ok(())
}

fn request_header_stub(frame: &WireFrame) -> WireFrame {
    WireFrame {
        protocol_version: frame.protocol_version,
        frame_type: frame.frame_type,
        session_id: frame.session_id,
        document_id: frame.document_id,
        scope_id: frame.scope_id,
        request_id: frame.request_id,
        payload: FramePayload::Ping,
        checksum: None,
    }
}

fn close_for_target(
    session_id: ActorId,
    document_id: DocumentId,
    scope_id: Option<ScopeId>,
) -> WireFrame {
    WireFrame {
        protocol_version: WIRE_PROTOCOL_VERSION,
        frame_type: FrameType::Close,
        session_id,
        document_id,
        scope_id,
        request_id: None,
        payload: FramePayload::Close,
        checksum: None,
    }
}

fn nack_for_target(
    request: &WireFrame,
    document_id: DocumentId,
    scope_id: Option<ScopeId>,
    code: &str,
    diagnostic: &str,
) -> WireFrame {
    let mut nack = Nack::new(code, diagnostic);
    if code == "UnsupportedArtifactVersion" {
        // Placeholder artifact fields; `relay_error_artifact_versions`
        // replaces them with the rejected change's exact versions.
        nack.artifact = Some(ArtifactKind::ChangeBody);
        nack.offered_versions = vec![collab_types::CHANGE_FORMAT_VERSION + 1];
        nack.supported_versions = vec![collab_types::CHANGE_FORMAT_VERSION];
    }
    WireFrame {
        protocol_version: WIRE_PROTOCOL_VERSION,
        frame_type: FrameType::Nack,
        session_id: request.session_id,
        document_id,
        scope_id,
        request_id: request.request_id,
        payload: FramePayload::Nack(nack),
        checksum: None,
    }
}

fn relay_error_nack_for_target(
    request: &WireFrame,
    document_id: DocumentId,
    scope_id: Option<ScopeId>,
    error: &RelayError,
) -> WireFrame {
    let (code, diagnostic) = relay_error_nack(error);
    let mut nack = nack_for_target(request, document_id, scope_id, code, &diagnostic);
    if let Some((artifact, offered, supported)) = relay_error_artifact_versions(error) {
        if let FramePayload::Nack(rejection) = &mut nack.payload {
            rejection.artifact = Some(artifact);
            rejection.offered_versions = offered;
            rejection.supported_versions = supported;
        }
    }
    nack
}

fn hello_rejection_for_target(
    request: &WireFrame,
    document_id: DocumentId,
    scope_id: Option<ScopeId>,
    error: &WsRelayError,
) -> WireFrame {
    let mut nack = Nack::new("InvalidHello", &error.to_string());
    match error {
        WsRelayError::ComponentRegistryMismatch { required, .. } => {
            nack.code = "ComponentRegistryMismatch".into();
            nack.required_official_registry = Some(*required);
        }
        WsRelayError::UnsupportedStateProfile { required } => {
            nack.code = "UnsupportedStateProfile".into();
            nack.required_state_profiles = required.clone();
        }
        _ => {
            if let FramePayload::ClientHello(hello) = &request.payload {
                let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
                for (artifact, values, expected) in [
                    (
                        ArtifactKind::ChangeBody,
                        &hello.change_body_versions,
                        change_body,
                    ),
                    (
                        ArtifactKind::CanonicalState,
                        &hello.canonical_state_epochs,
                        canonical_state,
                    ),
                    (
                        ArtifactKind::SnapshotBlob,
                        &hello.snapshot_blob_versions,
                        snapshot_blob,
                    ),
                ] {
                    if !values.contains(&expected) {
                        nack.code = "UnsupportedArtifactVersion".into();
                        nack.artifact = Some(artifact);
                        nack.offered_versions = values.clone();
                        nack.supported_versions = vec![expected];
                        break;
                    }
                }
            }
        }
    }
    WireFrame {
        protocol_version: WIRE_PROTOCOL_VERSION,
        frame_type: FrameType::Nack,
        session_id: request.session_id,
        document_id,
        scope_id,
        request_id: request.request_id,
        payload: FramePayload::Nack(nack),
        checksum: None,
    }
}

fn sync_protocol_version_rejection_for_target(
    document_id: DocumentId,
    scope_id: Option<ScopeId>,
    session_id: ActorId,
    request_id: Option<u64>,
    requested: u64,
) -> (WireFrame, WireFrame, CloseFrame<'static>) {
    let mut nack = Nack::new(
        "UnsupportedArtifactVersion",
        &format!(
            "artifact=sync-protocol-frame;requested={requested};supported={WIRE_PROTOCOL_VERSION}"
        ),
    );
    nack.artifact = Some(ArtifactKind::SyncProtocolFrame);
    nack.offered_versions = vec![u16::try_from(requested).unwrap_or(u16::MAX)];
    nack.supported_versions = vec![WIRE_PROTOCOL_VERSION];
    let nack_frame = WireFrame {
        protocol_version: WIRE_PROTOCOL_VERSION,
        frame_type: FrameType::Nack,
        session_id,
        document_id,
        scope_id,
        request_id,
        payload: FramePayload::Nack(nack),
        checksum: None,
    };
    let close_wire = close_for_target(session_id, document_id, scope_id);
    let ws_close = CloseFrame {
        code: CloseCode::Protocol,
        reason: truncate_close_reason(&format!(
            "UnsupportedArtifactVersion: sync-protocol-frame requested={requested} supported=[{WIRE_PROTOCOL_VERSION}]"
        ))
        .into(),
    };
    (nack_frame, close_wire, ws_close)
}

async fn read_first_handshake_frame<S>(
    sink: &mut SplitSink<WebSocketStream<S>, Message>,
    stream: &mut SplitStream<WebSocketStream<S>>,
    handshake_timeout: Duration,
    max_frame_bytes: usize,
    fixed_target: Option<(DocumentId, ScopeId)>,
) -> WsResult<Option<WireFrame>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let handshake_wait = tokio::time::timeout(handshake_timeout, async {
        loop {
            match stream.next().await {
                None => {
                    return Err(WsRelayError::Protocol(
                        "socket closed before client hello".into(),
                    ));
                }
                Some(Err(ws_err)) => return Err(WsRelayError::from(ws_err)),
                Some(Ok(Message::Ping(payload))) => {
                    if payload.len() <= 125 {
                        sink.send(Message::Pong(payload)).await?;
                    }
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) => {
                    return Err(WsRelayError::Protocol(
                        "socket closed before client hello".into(),
                    ));
                }
                Some(Ok(Message::Binary(bytes))) => return Ok(bytes),
                Some(Ok(_)) => {
                    let err = WsRelayError::Protocol(
                        "only binary WebSocket messages are accepted".into(),
                    );
                    let _ = sink
                        .send(Message::Close(Some(close_frame_for_decode_error(&err))))
                        .await;
                    return Err(err);
                }
            }
        }
    })
    .await;

    let first_bytes = match handshake_wait {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(err)) => return Err(err),
        Err(_) => {
            let _ = sink
                .send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Policy,
                    reason: "ClientHello handshake timed out".into(),
                })))
                .await;
            return Err(WsRelayError::Transport(
                "ClientHello handshake timed out".into(),
            ));
        }
    };

    match decode_binary_frame_with_max(&first_bytes, max_frame_bytes) {
        Ok(frame) => Ok(Some(frame)),
        Err(WsRelayError::Artifact(CollabError::UnsupportedArtifactVersion {
            artifact: ArtifactKind::SyncProtocolFrame,
            requested,
            ..
        })) => {
            let hints = extract_envelope_hints(&first_bytes, max_frame_bytes);
            let reply_session = hints
                .session_id
                .unwrap_or_else(|| ActorId::from_bytes([0; 16]));
            let (reply_doc, reply_scope) = match fixed_target {
                Some((doc, scope)) => (doc, Some(scope)),
                None => (
                    hints.document_id.unwrap_or_default(),
                    Some(hints.scope_id.unwrap_or_default()),
                ),
            };
            let (nack, close_wire, ws_close) = sync_protocol_version_rejection_for_target(
                reply_doc,
                reply_scope,
                reply_session,
                hints.request_id,
                requested,
            );
            let _ = sink.send(Message::Binary(nack.encode()?)).await;
            let _ = sink.send(Message::Binary(close_wire.encode()?)).await;
            let _ = sink.send(Message::Close(Some(ws_close))).await;
            Ok(None)
        }
        Err(error) => {
            let _ = sink
                .send(Message::Close(Some(close_frame_for_decode_error(&error))))
                .await;
            Err(error)
        }
    }
}

fn unauthorized_http_response() -> WsErrorResponse {
    tokio_tungstenite::tungstenite::http::Response::builder()
        .status(StatusCode::UNAUTHORIZED)
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Some(String::from("unauthorized")))
        .expect("static 401 response is valid")
}

struct AuthUpgradeCallback<'a> {
    verifier: Option<&'a RoomTicketVerifier>,
    verified_ticket: &'a mut Option<AuthenticatedTicket>,
}

impl WsUpgradeCallback for AuthUpgradeCallback<'_> {
    fn on_request(
        self,
        request: &WsUpgradeRequest,
        mut response: WsUpgradeResponse,
    ) -> Result<WsUpgradeResponse, WsErrorResponse> {
        if let Some(verifier) = self.verifier {
            let (maybe_ticket, negotiated_proto) =
                extract_ws_upgrade_ticket(request).map_err(|_| unauthorized_http_response())?;
            let Some(raw_ticket) = maybe_ticket else {
                return Err(unauthorized_http_response());
            };
            let authenticated = verifier
                .verify(&raw_ticket)
                .map_err(|_| unauthorized_http_response())?;
            *self.verified_ticket = Some(authenticated);
            if negotiated_proto == Some(ARCANINE_WS_SUBPROTOCOL) {
                response.headers_mut().insert(
                    SEC_WEBSOCKET_PROTOCOL,
                    HeaderValue::from_static(ARCANINE_WS_SUBPROTOCOL),
                );
            }
            Ok(response)
        } else {
            if auth::offered_arcanine_subprotocol(request) == Some(ARCANINE_WS_SUBPROTOCOL) {
                response.headers_mut().insert(
                    SEC_WEBSOCKET_PROTOCOL,
                    HeaderValue::from_static(ARCANINE_WS_SUBPROTOCOL),
                );
            }
            Ok(response)
        }
    }
}

async fn accept_ws_with_auth<S>(
    stream: S,
    ws_config: WebSocketConfig,
    handshake_timeout: Duration,
    auth_verifier: Option<&Arc<RoomTicketVerifier>>,
) -> WsResult<(WebSocketStream<S>, Option<AuthenticatedTicket>)>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut verified_ticket = None;
    let ws = tokio::time::timeout(
        handshake_timeout,
        tokio_tungstenite::accept_hdr_async_with_config(
            stream,
            AuthUpgradeCallback {
                verifier: auth_verifier.map(Arc::as_ref),
                verified_ticket: &mut verified_ticket,
            },
            Some(ws_config),
        ),
    )
    .await
    .map_err(|_| WsRelayError::Transport("WebSocket upgrade handshake timed out".into()))??;
    Ok((ws, verified_ticket))
}

fn authorize_handshake(
    frame: &WireFrame,
    ticket: &AuthenticatedTicket,
    clock_skew_secs: u64,
) -> Result<(), (&'static str, &'static str)> {
    if ticket.is_expired_at(auth::current_unix_secs(), clock_skew_secs) {
        return Err(("TokenExpired", "room ticket has expired"));
    }
    if frame.document_id != ticket.document_id || frame.scope_id != Some(ticket.scope_id) {
        return Err((
            "Forbidden",
            "ticket does not authorize requested document or scope",
        ));
    }
    if !ticket.permissions.read {
        return Err(("Forbidden", "ticket lacks read permission"));
    }
    Ok(())
}

fn is_comment_command(cmd: &collab_types::Command) -> bool {
    matches!(
        cmd,
        collab_types::Command::CreateTextComment { .. }
            | collab_types::Command::AppendComment { .. }
            | collab_types::Command::SetCommentStatus { .. }
    )
}

fn is_comment_only_command_bytes(command_bytes: &[u8]) -> bool {
    match collab_history::decode_host_command(command_bytes) {
        Ok(collab_history::HostCommand::Step(cmd)) => is_comment_command(&cmd),
        Ok(collab_history::HostCommand::Transaction(cmds)) => {
            !cmds.is_empty() && cmds.iter().all(is_comment_command)
        }
        Err(_) => false,
    }
}

fn authorize_command_request(
    req: &CommandRequest,
    ticket: &AuthenticatedTicket,
    clock_skew_secs: u64,
) -> Result<(), (&'static str, &'static str)> {
    let permitted = if ticket.permissions.write {
        true
    } else if ticket.permissions.comment {
        matches!(
            req,
            CommandRequest::Execute { command_bytes, .. }
                if is_comment_only_command_bytes(command_bytes)
        )
    } else {
        false
    };
    if !permitted {
        return Err(("Forbidden", "ticket lacks permission for command"));
    }
    if ticket.is_expired_at(auth::current_unix_secs(), clock_skew_secs) {
        return Err(("TokenExpired", "room ticket has expired"));
    }
    Ok(())
}

fn official_registry_identity() -> ComponentRegistryIdentity {
    ComponentRegistryIdentity {
        hash: collab_types::ComponentRegistryHash::from_bytes(
            collab_snapshot::kernel::official_registry_sha256(),
        ),
    }
}

fn validate_hello_stateless(frame: &WireFrame) -> WsResult<()> {
    if frame.frame_type != FrameType::ClientHello {
        return Err(WsRelayError::Protocol(
            "first frame must be ClientHello".into(),
        ));
    }
    if frame.session_id == ActorId::from_bytes([0; 16]) {
        return Err(WsRelayError::Protocol(
            "ClientHello session_id must be non-zero".into(),
        ));
    }
    let FramePayload::ClientHello(hello) = &frame.payload else {
        return Err(WsRelayError::Protocol(
            "ClientHello frame has the wrong payload".into(),
        ));
    };
    if hello.max_frame_bytes < MIN_PEER_MAX_FRAME_BYTES {
        return Err(WsRelayError::Protocol(format!(
            "ClientHello max_frame_bytes must be at least {MIN_PEER_MAX_FRAME_BYTES}, got {}",
            hello.max_frame_bytes
        )));
    }
    let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
    if !hello.change_body_versions.contains(&change_body)
        || !hello.canonical_state_epochs.contains(&canonical_state)
        || !hello.snapshot_blob_versions.contains(&snapshot_blob)
    {
        return Err(WsRelayError::Protocol(format!(
            "client does not offer executable artifact tuple ({change_body},{canonical_state},{snapshot_blob})"
        )));
    }
    let required_official = official_registry_identity();
    if hello.official_registry != required_official {
        return Err(WsRelayError::ComponentRegistryMismatch {
            offered: hello.official_registry,
            required: required_official,
        });
    }
    let missing: Vec<String> = collab_snapshot::kernel::STATE_PROFILE_IDS
        .iter()
        .filter(|profile| {
            !hello
                .state_profiles
                .iter()
                .any(|offered| offered == **profile)
        })
        .map(|profile| (*profile).to_owned())
        .collect();
    if !missing.is_empty() {
        return Err(WsRelayError::UnsupportedStateProfile { required: missing });
    }
    Ok(())
}

fn validate_open_stateless(frame: &WireFrame) -> WsResult<()> {
    if frame.session_id != ActorId::from_bytes([0; 16]) {
        return Err(WsRelayError::Protocol(
            "ClientOpen session_id must be all-zero".into(),
        ));
    }
    let FramePayload::ClientOpen(open) = &frame.payload else {
        return Err(WsRelayError::Protocol(
            "ClientOpen frame has the wrong payload".into(),
        ));
    };
    if open.max_frame_bytes < MIN_PEER_MAX_FRAME_BYTES {
        return Err(WsRelayError::Protocol(format!(
            "ClientOpen max_frame_bytes must be at least {MIN_PEER_MAX_FRAME_BYTES}, got {}",
            open.max_frame_bytes
        )));
    }
    Ok(())
}

impl<P> WebSocketRelay<P>
where
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    pub fn new(room: RelayRoom<P>) -> Self {
        let document_id = room.document_id();
        let scope_id = room.scope_id();
        let registry_identity = room.component_registry_identity();
        let state_profiles = room
            .runtime()
            .component_registry()
            .state_profile_ids()
            .into_iter()
            .map(str::to_owned)
            .collect();
        Self {
            registry_identity,
            state_profiles,
            document_id,
            scope_id,
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            outbound_queue_frames: DEFAULT_OUTBOUND_QUEUE_FRAMES,
            outbound_queue_bytes: DEFAULT_OUTBOUND_QUEUE_BYTES,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            heartbeat_interval: DEFAULT_HEARTBEAT_INTERVAL,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            presence_burst: DEFAULT_PRESENCE_BURST,
            presence_per_second: DEFAULT_PRESENCE_PER_SECOND,
            catch_up_snapshot_threshold_bytes: DEFAULT_CATCH_UP_SNAPSHOT_THRESHOLD_BYTES,
            session_limiter: SessionCapacityLimiter::new(DEFAULT_MAX_CONCURRENT_SESSIONS),
            room: Arc::new(RwLock::new(room)),
            thin_order_lock: Arc::new(Mutex::new(())),
            sessions: Arc::new(SyncMutex::new(BTreeMap::new())),
            presence: Arc::new(SyncMutex::new(BTreeMap::new())),
            next_registration_id: Arc::new(AtomicU64::new(1)),
            blocking_permits: Arc::new(Semaphore::new(DEFAULT_BLOCKING_PERMITS)),
            multi_room_slots: None,
            auth_verifier: None,
        }
    }

    pub fn with_auth_verifier(mut self, verifier: Arc<RoomTicketVerifier>) -> Self {
        self.auth_verifier = Some(verifier);
        self
    }

    fn with_multi_room_slots(mut self, slots: Arc<SyncMutex<RoomSlotMap<P>>>) -> Self {
        self.multi_room_slots = Some(slots);
        self
    }

    pub fn with_max_frame_bytes(mut self, max_frame_bytes: usize) -> Self {
        self.max_frame_bytes = max_frame_bytes;
        self
    }

    pub fn with_outbound_queue_frames(mut self, outbound_queue_frames: usize) -> Self {
        self.outbound_queue_frames = outbound_queue_frames.max(1);
        self
    }

    pub fn with_outbound_queue_bytes(mut self, outbound_queue_bytes: usize) -> Self {
        self.outbound_queue_bytes = outbound_queue_bytes.max(1);
        self
    }

    pub fn with_handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    pub fn with_heartbeat_interval(mut self, interval: Duration) -> Self {
        self.heartbeat_interval = interval.max(Duration::from_millis(1));
        self
    }

    pub fn with_idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = timeout;
        self
    }

    pub fn with_presence_rate_limit(mut self, burst: u32, per_second: u32) -> Self {
        self.presence_burst = burst;
        self.presence_per_second = per_second;
        self
    }

    pub fn with_catch_up_snapshot_threshold_bytes(mut self, threshold_bytes: usize) -> Self {
        self.catch_up_snapshot_threshold_bytes = threshold_bytes;
        self
    }

    pub fn with_max_concurrent_sessions(mut self, max_concurrent_sessions: usize) -> Self {
        self.session_limiter = SessionCapacityLimiter::new(max_concurrent_sessions);
        self
    }

    fn with_shared_session_limiter(mut self, limiter: SessionCapacityLimiter) -> Self {
        self.session_limiter = limiter;
        self
    }

    pub fn websocket_config(&self) -> WebSocketConfig {
        WebSocketConfig {
            max_message_size: Some(self.max_frame_bytes),
            max_frame_size: Some(self.max_frame_bytes),
            ..Default::default()
        }
    }

    pub async fn accept_socket<S>(&self, stream: S) -> WsResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (ws, auth_ticket) = accept_ws_with_auth(
            stream,
            self.websocket_config(),
            self.handshake_timeout,
            self.auth_verifier.as_ref(),
        )
        .await?;
        self.handle_socket_with_ticket(ws, auth_ticket).await
    }

    fn auth_clock_skew_secs(&self) -> u64 {
        self.auth_verifier
            .as_ref()
            .map_or(DEFAULT_CLOCK_SKEW_SECS, |v| v.clock_skew_secs())
    }

    /// Bounds the number of concurrent submissions this relay may occupy
    /// blocking-pool threads with. Exhaustion produces the typed
    /// BlockingCapacityExhausted rejection instead of unbounded queueing.
    pub fn with_blocking_permits(mut self, permits: usize) -> Self {
        self.blocking_permits = Arc::new(Semaphore::new(permits.clamp(1, Semaphore::MAX_PERMITS)));
        self
    }

    /// Shares one blocking-permit semaphore across several relay instances,
    /// making the bound global for the hosting process.
    pub fn with_blocking_permit_semaphore(mut self, semaphore: Arc<Semaphore>) -> Self {
        self.blocking_permits = semaphore;
        self
    }

    /// Shares one blocking-permit semaphore across rooms managed by a multi-room relay.
    pub fn with_shared_blocking_permits(mut self, permits: Arc<Semaphore>) -> Self {
        self.blocking_permits = permits;
        self
    }

    pub fn active_session_count(&self) -> usize {
        lock_sync_recover(&self.sessions).len()
    }

    pub async fn has_in_flight_snapshot(&self) -> bool {
        self.room.read().await.is_snapshot_in_flight()
    }

    fn try_has_no_in_flight_snapshot(&self) -> bool {
        self.room
            .try_read()
            .is_ok_and(|room| !room.is_snapshot_in_flight())
    }

    pub async fn presence_for(&self, session_id: ActorId) -> Option<PresenceState> {
        lock_sync_recover(&self.presence)
            .get(&session_id)
            .map(|presence| presence.state.clone())
    }

    fn is_session_owner(&self, session_id: ActorId, registration_id: u64) -> WsResult<bool> {
        let sessions = lock_sync(&self.sessions)?;
        Ok(sessions
            .get(&session_id)
            .is_some_and(|entry| entry.registration_id == registration_id))
    }

    /// Records an ephemeral presence update only while `(session_id, registration_id)`
    /// owns the live session registration.
    ///
    /// Strict sync lock order: `self.sessions` -> `self.presence`.
    fn record_presence_if_owner(
        &self,
        session_id: ActorId,
        registration_id: u64,
        sequence: u64,
        body: &[u8],
    ) -> WsResult<Option<bool>> {
        let sessions = lock_sync(&self.sessions)?;
        let is_owner = sessions
            .get(&session_id)
            .is_some_and(|entry| entry.registration_id == registration_id);
        if !is_owner {
            return Ok(None);
        }
        let mut presence = lock_sync(&self.presence)?;
        let should_broadcast = match presence.get(&session_id) {
            Some(current)
                if current.registration_id == registration_id
                    && current.state.sequence >= sequence =>
            {
                false
            }
            _ => {
                presence.insert(
                    session_id,
                    RegisteredPresence {
                        registration_id,
                        state: PresenceState {
                            session_id,
                            sequence,
                            body: body.to_vec(),
                        },
                    },
                );
                true
            }
        };
        Ok(Some(should_broadcast))
    }

    #[allow(clippy::too_many_arguments)]
    fn register_session_with_lease(
        &self,
        session_id: ActorId,
        sender: SessionSender,
        terminal: oneshot::Sender<TerminalSignal>,
        cancel_reader: watch::Sender<bool>,
        accepts_presence: bool,
        is_thin: bool,
        capacity_lease: SessionCapacityLease,
    ) -> WsResult<u64> {
        let mut sessions = lock_sync(&self.sessions)?;
        if sessions.contains_key(&session_id) {
            return Err(WsRelayError::Protocol(
                "duplicate live session_id is not allowed".into(),
            ));
        }
        let registration_id = self.next_registration_id.fetch_add(1, Ordering::Relaxed);
        sessions.insert(
            session_id,
            SessionEntry {
                registration_id,
                sender,
                terminal: Some(terminal),
                cancel_reader,
                accepts_presence,
                is_thin,
                _capacity_lease: capacity_lease,
            },
        );
        Ok(registration_id)
    }

    #[cfg(test)]
    fn register_session(
        &self,
        session_id: ActorId,
        sender: SessionSender,
        terminal: oneshot::Sender<TerminalSignal>,
        accepts_presence: bool,
        is_thin: bool,
    ) -> WsResult<u64> {
        let lease = self.session_limiter.try_acquire().ok_or_else(|| {
            WsRelayError::Protocol("maximum concurrent relay sessions reached".into())
        })?;
        let (cancel_tx, _cancel_rx) = watch::channel(false);
        self.register_session_with_lease(
            session_id,
            sender,
            terminal,
            cancel_tx,
            accepts_presence,
            is_thin,
            lease,
        )
    }

    /// Atomically removes the session registration and presence entry if owned by
    /// `(session_id, registration_id)`. Strict sync lock order: `self.sessions` -> `self.presence`.
    fn remove_session_and_presence_if_owner(
        &self,
        session_id: ActorId,
        registration_id: u64,
    ) -> Option<SessionEntry> {
        let mut sessions = lock_sync_recover(&self.sessions);
        let removed = match sessions.get(&session_id) {
            Some(entry) if entry.registration_id == registration_id => sessions.remove(&session_id),
            _ => None,
        };
        let mut presence = lock_sync_recover(&self.presence);
        if presence
            .get(&session_id)
            .is_some_and(|entry| entry.registration_id == registration_id)
        {
            presence.remove(&session_id);
        }
        removed
    }

    #[cfg(test)]
    fn remove_session_if_owner(
        &self,
        session_id: ActorId,
        registration_id: u64,
    ) -> Option<SessionEntry> {
        let mut sessions = lock_sync_recover(&self.sessions);
        match sessions.get(&session_id) {
            Some(entry) if entry.registration_id == registration_id => sessions.remove(&session_id),
            _ => None,
        }
    }

    #[cfg(test)]
    fn remove_presence_if_owner(&self, session_id: ActorId, registration_id: u64) {
        let mut presence = lock_sync_recover(&self.presence);
        if presence
            .get(&session_id)
            .is_some_and(|entry| entry.registration_id == registration_id)
        {
            presence.remove(&session_id);
        }
    }

    fn sync_protocol_version_rejection(
        &self,
        session_id: ActorId,
        request_id: Option<u64>,
        requested: u64,
    ) -> WsResult<(WireFrame, WireFrame, CloseFrame<'static>)> {
        Ok(sync_protocol_version_rejection_for_target(
            self.document_id,
            Some(self.scope_id),
            session_id,
            request_id,
            requested,
        ))
    }

    pub async fn handle_socket<S>(&self, socket: WebSocketStream<S>) -> WsResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        self.handle_socket_with_ticket(socket, None).await
    }

    pub async fn handle_socket_with_ticket<S>(
        &self,
        mut socket: WebSocketStream<S>,
        auth_ticket: Option<AuthenticatedTicket>,
    ) -> WsResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        if self.auth_verifier.is_some() && auth_ticket.is_none() {
            let _ = socket
                .send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Policy,
                    reason: "room ticket authentication required".into(),
                })))
                .await;
            return Err(WsRelayError::Protocol(
                "authenticated relay requires an authenticated room ticket".into(),
            ));
        }
        let (mut sink, mut stream) = socket.split();
        let Some(first) = read_first_handshake_frame(
            &mut sink,
            &mut stream,
            self.handshake_timeout,
            self.max_frame_bytes,
            Some((self.document_id, self.scope_id)),
        )
        .await?
        else {
            return Ok(());
        };
        self.handle_socket_after_first_frame(sink, stream, first, auth_ticket)
            .await
    }

    pub(crate) async fn handle_socket_after_first_frame<S>(
        &self,
        sink: SplitSink<WebSocketStream<S>, Message>,
        stream: SplitStream<WebSocketStream<S>>,
        first: WireFrame,
        auth_ticket: Option<AuthenticatedTicket>,
    ) -> WsResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        self.handle_socket_after_first_frame_with_lease(sink, stream, first, auth_ticket, None)
            .await
    }

    async fn handle_socket_after_first_frame_with_lease<S>(
        &self,
        mut sink: SplitSink<WebSocketStream<S>, Message>,
        mut stream: SplitStream<WebSocketStream<S>>,
        first: WireFrame,
        auth_ticket: Option<AuthenticatedTicket>,
        pre_acquired_lease: Option<SessionCapacityLease>,
    ) -> WsResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let auth_clock_skew_secs = self.auth_clock_skew_secs();
        if let Some(ref ticket) = auth_ticket {
            if matches!(
                first.frame_type,
                FrameType::ClientHello | FrameType::ClientOpen
            ) {
                let auth_res =
                    authorize_handshake(&first, ticket, auth_clock_skew_secs).and_then(|()| {
                        if ticket.document_id != self.document_id
                            || ticket.scope_id != self.scope_id
                        {
                            Err((
                                "Forbidden",
                                "ticket does not authorize requested document or scope",
                            ))
                        } else {
                            Ok(())
                        }
                    });
                if let Err((code, diag)) = auth_res {
                    let nack =
                        nack_for_target(&first, first.document_id, first.scope_id, code, diag);
                    let close =
                        close_for_target(first.session_id, first.document_id, first.scope_id);
                    sink.send(Message::Binary(nack.encode()?)).await?;
                    sink.send(Message::Binary(binary_payload(Arc::new(close.encode()?))))
                        .await?;
                    return Ok(());
                }
            }
        }
        let offered_max_frame_bytes = match &first.payload {
            FramePayload::ClientHello(hello) => Some(hello.max_frame_bytes),
            FramePayload::ClientOpen(open) => Some(open.max_frame_bytes),
            _ => None,
        };
        let peer_max_frame_bytes = offered_max_frame_bytes
            .and_then(|offered| usize::try_from(offered).ok())
            .unwrap_or(self.max_frame_bytes)
            .min(self.max_frame_bytes);

        let (sender, mut receiver) = SessionSender::channel(
            self.outbound_queue_frames,
            self.outbound_queue_bytes,
            peer_max_frame_bytes,
        );
        let (terminal_sender, mut terminal_receiver) = oneshot::channel::<TerminalSignal>();
        let (cancel_tx, mut cancel_rx) = watch::channel(false);

        let (session_id, registration_id, is_thin, mut thin_open_guard) = match first.frame_type {
            FrameType::ClientHello => {
                if let Err(error) = self.validate_hello(&first) {
                    let nack = self.hello_rejection(&first, &error);
                    sink.send(Message::Binary(nack.encode()?)).await?;
                    sink.send(Message::Binary(binary_payload(Arc::new(
                        self.close_for(first.session_id).encode()?,
                    ))))
                    .await?;
                    return Ok(());
                }
                let capacity_lease = match pre_acquired_lease {
                    Some(lease) => lease,
                    None => match self.session_limiter.try_acquire() {
                        Some(lease) => lease,
                        None => {
                            send_session_capacity_rejection(
                                &mut sink,
                                &first,
                                self.document_id,
                                Some(self.scope_id),
                            )
                            .await?;
                            return Ok(());
                        }
                    },
                };
                let session_id = first.session_id;
                let hello_request_id = first.request_id;
                let presence = match &first.payload {
                    FramePayload::ClientHello(hello) => hello.presence,
                    _ => {
                        return Err(WsRelayError::Protocol(
                            "ClientHello frame has the wrong payload".into(),
                        ))
                    }
                };
                // Join serialization: the state hash is read, the ServerHello is
                // enqueued, and the session is registered while the shared room read
                // guard is held so no mutating commit (which requires a write lock)
                // can slip between state_hash and registration.
                let registration_id = {
                    let room = self.room.read().await;
                    if lock_sync(&self.sessions)?.contains_key(&session_id) {
                        drop(room);
                        drop(capacity_lease);
                        let dup_error = WsRelayError::Protocol(
                            "duplicate live session_id is not allowed".into(),
                        );
                        let nack = self.hello_rejection(&first, &dup_error);
                        sink.send(Message::Binary(nack.encode()?)).await?;
                        sink.send(Message::Binary(binary_payload(Arc::new(
                            self.close_for(session_id).encode()?,
                        ))))
                        .await?;
                        return Ok(());
                    }
                    let state_hash = room.state_hash()?;
                    let hello_frame =
                        self.server_hello_with_hash(session_id, hello_request_id, state_hash);
                    let encoded_hello = hello_frame.encode()?;
                    if encoded_hello.len() > peer_max_frame_bytes {
                        drop(room);
                        drop(capacity_lease);
                        let err = WsRelayError::Protocol(format!(
                            "ServerHello ({} bytes) exceeds peer max_frame_bytes ({peer_max_frame_bytes})",
                            encoded_hello.len()
                        ));
                        let nack = self.hello_rejection(&first, &err);
                        let _ = sink.send(Message::Binary(nack.encode()?)).await;
                        let _ = sink
                            .send(Message::Binary(self.close_for(session_id).encode()?))
                            .await;
                        return Ok(());
                    }
                    sender
                        .try_send_binary(Arc::new(encoded_hello))
                        .map_err(|_| {
                            WsRelayError::Transport(
                                "fresh session queue rejected ServerHello".into(),
                            )
                        })?;
                    match self.register_session_with_lease(
                        session_id,
                        sender.clone(),
                        terminal_sender,
                        cancel_tx,
                        presence,
                        false,
                        capacity_lease,
                    ) {
                        Ok(reg_id) => reg_id,
                        Err(dup_error @ WsRelayError::Protocol(_)) => {
                            drop(room);
                            let nack = self.hello_rejection(&first, &dup_error);
                            sink.send(Message::Binary(nack.encode()?)).await?;
                            sink.send(Message::Binary(binary_payload(Arc::new(
                                self.close_for(session_id).encode()?,
                            ))))
                            .await?;
                            return Ok(());
                        }
                        Err(error) => {
                            drop(room);
                            return Err(error);
                        }
                    }
                };
                (session_id, registration_id, false, None)
            }
            FrameType::ClientOpen => {
                let open_check = if first.session_id != ActorId::from_bytes([0; 16]) {
                    Err(WsRelayError::Protocol(
                        "ClientOpen session_id must be all-zero".into(),
                    ))
                } else if first.document_id != self.document_id
                    || first.scope_id != Some(self.scope_id)
                {
                    Err(WsRelayError::Protocol(
                        "ClientOpen targets a different document or scope".into(),
                    ))
                } else {
                    match &first.payload {
                        FramePayload::ClientOpen(open) => {
                            if open.max_frame_bytes < MIN_PEER_MAX_FRAME_BYTES {
                                Err(WsRelayError::Protocol(format!(
                                    "ClientOpen max_frame_bytes must be at least {MIN_PEER_MAX_FRAME_BYTES}, got {}",
                                    open.max_frame_bytes
                                )))
                            } else {
                                Ok(open.presence)
                            }
                        }
                        _ => Err(WsRelayError::Protocol(
                            "ClientOpen frame has the wrong payload".into(),
                        )),
                    }
                };
                let presence = match open_check {
                    Ok(presence) => presence,
                    Err(error) => {
                        let nack = self.hello_rejection(&first, &error);
                        sink.send(Message::Binary(nack.encode()?)).await?;
                        sink.send(Message::Binary(binary_payload(Arc::new(
                            self.close_for(first.session_id).encode()?,
                        ))))
                        .await?;
                        return Ok(());
                    }
                };
                let capacity_lease = match pre_acquired_lease {
                    Some(lease) => lease,
                    None => match self.session_limiter.try_acquire() {
                        Some(lease) => lease,
                        None => {
                            send_session_capacity_rejection(
                                &mut sink,
                                &first,
                                self.document_id,
                                Some(self.scope_id),
                            )
                            .await?;
                            return Ok(());
                        }
                    },
                };
                // Join serialization under strict lock order `self.room` -> `self.thin_order_lock` -> `self.sessions`:
                // open_thin_session, ServerOpen enqueue, and session registration execute atomically
                // with respect to thin PatchPush fan-out, while releasing `room` right after open.
                let (session_id, registration_id, thin_open_guard) = {
                    let mut room = self.room.write().await;
                    let thin_order = self.thin_order_lock.lock().await;
                    let opened = {
                        let sessions = lock_sync(&self.sessions)?;
                        room.open_thin_session_excluding(|candidate| {
                            sessions.contains_key(&candidate)
                        })?
                    };
                    drop(room);
                    let assigned_id = opened.actor_id;
                    let mut thin_open_guard = ThinSessionOpenGuard {
                        room: Arc::clone(&self.room),
                        session_id: assigned_id,
                        armed: true,
                    };
                    let open_frame = WireFrame {
                        protocol_version: WIRE_PROTOCOL_VERSION,
                        frame_type: FrameType::ServerOpen,
                        session_id: assigned_id,
                        document_id: self.document_id,
                        scope_id: Some(self.scope_id),
                        request_id: first.request_id,
                        payload: FramePayload::ServerOpen(ServerOpen {
                            max_frame_bytes: self.max_frame_bytes as u64,
                            presence: true,
                            state_hash: opened.state_hash,
                            registry_keys: opened.registry_keys_cbor,
                        }),
                        checksum: None,
                    };
                    let encoded_open = match open_frame.encode() {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            drop(thin_order);
                            self.room.write().await.close_thin_session(assigned_id);
                            thin_open_guard.armed = false;
                            return Err(error);
                        }
                    };
                    if encoded_open.len() > peer_max_frame_bytes {
                        drop(thin_order);
                        drop(capacity_lease);
                        self.room.write().await.close_thin_session(assigned_id);
                        thin_open_guard.armed = false;
                        let err = WsRelayError::Protocol(format!(
                            "ServerOpen ({} bytes) exceeds peer max_frame_bytes ({peer_max_frame_bytes})",
                            encoded_open.len()
                        ));
                        let nack = self.hello_rejection(&first, &err);
                        let _ = sink.send(Message::Binary(nack.encode()?)).await;
                        let _ = sink
                            .send(Message::Binary(self.close_for(first.session_id).encode()?))
                            .await;
                        return Ok(());
                    }
                    if sender.try_send_binary(Arc::new(encoded_open)).is_err() {
                        drop(thin_order);
                        self.room.write().await.close_thin_session(assigned_id);
                        thin_open_guard.armed = false;
                        return Err(WsRelayError::Transport(
                            "fresh session queue rejected ServerOpen".into(),
                        ));
                    }
                    match self.register_session_with_lease(
                        assigned_id,
                        sender.clone(),
                        terminal_sender,
                        cancel_tx,
                        presence,
                        true,
                        capacity_lease,
                    ) {
                        Ok(reg_id) => (assigned_id, reg_id, thin_open_guard),
                        Err(error) => {
                            drop(thin_order);
                            self.room.write().await.close_thin_session(assigned_id);
                            thin_open_guard.armed = false;
                            return Err(error);
                        }
                    }
                };
                (session_id, registration_id, true, Some(thin_open_guard))
            }
            _ => {
                let error =
                    WsRelayError::Protocol("first frame must be ClientHello or ClientOpen".into());
                let (nack, close) = if auth_ticket.is_some() {
                    (
                        hello_rejection_for_target(
                            &first,
                            first.document_id,
                            first.scope_id,
                            &error,
                        ),
                        close_for_target(first.session_id, first.document_id, first.scope_id),
                    )
                } else {
                    (
                        self.hello_rejection(&first, &error),
                        self.close_for(first.session_id),
                    )
                };
                sink.send(Message::Binary(nack.encode()?)).await?;
                sink.send(Message::Binary(binary_payload(Arc::new(close.encode()?))))
                    .await?;
                return Ok(());
            }
        };

        let writer = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    terminal = &mut terminal_receiver => {
                        if let Ok(signal) = terminal {
                            for frame_bytes in signal.frames {
                                sink.send(Message::Binary(binary_payload(frame_bytes))).await?;
                            }
                            if let Some(ws_close) = signal.ws_close {
                                let _ = sink.send(Message::Close(Some(ws_close))).await;
                            }
                        }
                        break;
                    }
                    item = receiver.recv() => {
                        match item {
                            Some(QueuedItem { payload, _lease }) => {
                                match payload {
                                    WriterPayload::Binary(bytes) => {
                                        sink.send(Message::Binary(binary_payload(bytes))).await?;
                                    }
                                    WriterPayload::WsPong(payload) => {
                                        sink.send(Message::Pong(payload)).await?;
                                    }
                                }
                                drop(_lease);
                            }
                            None => break,
                        }
                    }
                }
            }
            Ok::<(), WsRelayError>(())
        });

        let mut session_guard = SessionGuard {
            relay: self.clone(),
            session_id,
            registration_id,
            needs_thin_cleanup: false,
            writer: Some(writer),
        };
        if let Some(ref mut guard) = thin_open_guard {
            guard.armed = false;
        }
        drop(thin_open_guard);

        let session_result = async {
            let mut session_open = true;
            let mut idle_deadline = tokio::time::Instant::now() + self.idle_timeout;
            let mut heartbeat_ticker = tokio::time::interval_at(
                tokio::time::Instant::now() + self.heartbeat_interval,
                self.heartbeat_interval,
            );
            heartbeat_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut presence_tokens = f64::from(self.presence_burst);
            let mut presence_last_refill = tokio::time::Instant::now();
            let ticket_expiry_deadline = auth_ticket.as_ref().and_then(|ticket| {
                let expiry_unix_secs = ticket
                    .expires_at
                    .saturating_add(auth_clock_skew_secs)
                    .saturating_add(1);
                let expiry_system_time =
                    std::time::UNIX_EPOCH.checked_add(Duration::from_secs(expiry_unix_secs))?;
                let remaining = expiry_system_time
                    .duration_since(std::time::SystemTime::now())
                    .unwrap_or(Duration::ZERO);
                tokio::time::Instant::now().checked_add(remaining)
            });

            while session_open {
                if *cancel_rx.borrow() {
                    break;
                }
                let next_msg = tokio::select! {
                    biased;
                    changed = cancel_rx.changed() => {
                        if changed.is_err() || *cancel_rx.borrow() {
                            break;
                        }
                        continue;
                    }
                    _ = async {
                        match ticket_expiry_deadline {
                            Some(deadline) => tokio::time::sleep_until(deadline).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        let nack = self.unsolicited_nack(
                            session_id,
                            "TokenExpired",
                            "room ticket has expired",
                        );
                        let close = self.close_for(session_id);
                        self.terminate_session_with_signal(
                            session_id,
                            registration_id,
                            vec![Arc::new(nack.encode()?), Arc::new(close.encode()?)],
                            Some(CloseFrame {
                                code: CloseCode::Policy,
                                reason: "room ticket has expired".into(),
                            }),
                        )
                        .await;
                        break;
                    }
                    incoming = stream.next() => Some(incoming),
                    _ = tokio::time::sleep_until(idle_deadline) => {
                        self.terminate_session_with_signal(
                            session_id,
                            registration_id,
                            vec![Arc::new(self.close_for(session_id).encode()?)],
                            Some(CloseFrame {
                                code: CloseCode::Policy,
                                reason: "session idle timeout exceeded".into(),
                            }),
                        )
                        .await;
                        return Err(WsRelayError::Transport("session idle timeout exceeded".into()));
                    }
                    _ = heartbeat_ticker.tick() => None,
                };

                let Some(maybe_message) = next_msg else {
                    if !self.is_session_owner(session_id, registration_id)? {
                        break;
                    }
                    let ping = WireFrame::ping(session_id, self.document_id, self.scope_id);
                    if let Ok(encoded_ping) = ping.encode() {
                        if encoded_ping.len() <= sender.peer_max_frame_bytes {
                            let _ = sender.try_send_binary(Arc::new(encoded_ping));
                        }
                    }
                    continue;
                };

                let Some(message_res) = maybe_message else {
                    break;
                };
                if !self.is_session_owner(session_id, registration_id)? {
                    break;
                }
                idle_deadline = tokio::time::Instant::now() + self.idle_timeout;
                let message = message_res?;
                let raw_bytes = match message {
                    Message::Close(_) => break,
                    Message::Ping(payload) => {
                        let _ = sender.try_send_ws_pong(payload);
                        continue;
                    }
                    Message::Pong(_) => continue,
                    Message::Binary(bytes) => bytes,
                    _ => {
                        let err = WsRelayError::Protocol(
                            "only binary WebSocket messages are accepted".into(),
                        );
                        self.terminate_session_with_signal(
                            session_id,
                            registration_id,
                            Vec::new(),
                            Some(close_frame_for_decode_error(&err)),
                        )
                        .await;
                        return Err(err);
                    }
                };

                let mut frame = match self.decode_binary_frame(&raw_bytes) {
                    Ok(frame) => frame,
                    Err(WsRelayError::Artifact(CollabError::UnsupportedArtifactVersion {
                        artifact: ArtifactKind::SyncProtocolFrame,
                        requested,
                        ..
                    })) => {
                        let hints = extract_envelope_hints(&raw_bytes, self.max_frame_bytes);
                        let reply_session = hints.session_id.unwrap_or(session_id);
                        let (nack, close_wire, ws_close) = self.sync_protocol_version_rejection(
                            reply_session,
                            hints.request_id,
                            requested,
                        )?;
                        self.terminate_session_with_signal(
                            session_id,
                            registration_id,
                            vec![Arc::new(nack.encode()?), Arc::new(close_wire.encode()?)],
                            Some(ws_close),
                        )
                        .await;
                        break;
                    }
                    Err(err) => {
                        self.terminate_session_with_signal(
                            session_id,
                            registration_id,
                            Vec::new(),
                            Some(close_frame_for_decode_error(&err)),
                        )
                        .await;
                        return Err(err);
                    }
                };
                if frame.session_id != session_id {
                    let nack = self.nack_for(
                        &frame,
                        "SessionMismatch",
                        "frame session_id does not match the WebSocket session",
                    );
                    session_open = self
                        .enqueue_control(&sender, session_id, registration_id, &nack)
                        .await?;
                    continue;
                }
                if frame.document_id != self.document_id || frame.scope_id != Some(self.scope_id) {
                    let nack = self.nack_for(
                        &frame,
                        "DocumentScopeMismatch",
                        "frame targets a different document or scope",
                    );
                    session_open = self
                        .enqueue_control(&sender, session_id, registration_id, &nack)
                        .await?;
                    continue;
                }
                match &mut frame.payload {
                    FramePayload::ChangeBatch { changes, .. } => {
                        if let Some(ref ticket) = auth_ticket {
                            if !ticket.permissions.write {
                                let nack = self.nack_for(
                                    &frame,
                                    "Forbidden",
                                    "ticket lacks write permission",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                            if ticket.is_expired_at(auth::current_unix_secs(), auth_clock_skew_secs)
                            {
                                let nack = self.nack_for(
                                    &frame,
                                    "TokenExpired",
                                    "room ticket has expired",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        }
                        if is_thin {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "ChangeBatch is not valid on a thin session",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        // Move the inbound change bytes out of the frame
                        // instead of copying them for the blocking worker: the
                        // ack, nack, and fan-out constructors below only read
                        // the frame's header fields, never its payload.
                        let changes = std::mem::take(changes);
                        // Strict lock order: acquire the room lock FIRST, then
                        // `thin_order_lock` (if thin sessions exist), then the global
                        // `blocking_permits` permit immediately before `spawn_blocking`.
                        // Contending writers on one hot room queue on the room lock
                        // instead of draining global blocking permits needed by other rooms.
                        let room = Arc::clone(&self.room).write_owned().await;
                        let thin_order = if room.thin_session_count() > 0 {
                            Some(Arc::clone(&self.thin_order_lock).lock_owned().await)
                        } else {
                            None
                        };
                        if !self.is_session_owner(session_id, registration_id)? {
                            drop(thin_order);
                            drop(room);
                            break;
                        }
                        let permit = match self.blocking_permits.clone().try_acquire_owned() {
                            Ok(permit) => permit,
                            Err(_) => {
                                drop(thin_order);
                                drop(room);
                                let nack = self.nack_for(
                                    &frame,
                                    "BlockingCapacityExhausted",
                                    "relay blocking capacity is exhausted; retry after \
                                     in-flight submissions drain",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        };
                        // Tie persistence, background snapshot launch, and peer fan-out to a
                        // spawned non-cancellable task so dropping the submitter's reader future
                        // mid-await can never leave a persisted batch unfanned-out to live peers.
                        let relay = self.clone();
                        let sender_for_task = sender.clone();
                        let request_meta = request_header_stub(&frame);
                        let commit_task = tokio::spawn(async move {
                            let submit = tokio::task::spawn_blocking(move || {
                                let _permit = permit;
                                let (mut deferred, provider_for_snap) = {
                                    let mut room = room;
                                    let deferred = room.submit_changes_deferred(&changes)?;
                                    let provider = deferred
                                        .pending_snapshot
                                        .as_ref()
                                        .map(|_| room.provider().clone());
                                    (deferred, provider)
                                };
                                let pending_snapshot = deferred.pending_snapshot.take();
                                let thin_fanout = match deferred.thin_state_snapshot.as_ref() {
                                    Some(snapshot) => snapshot
                                        .state_hash()
                                        .and_then(|state_hash| {
                                            collab_types::Patch::encode_list_v1(&deferred.patches)
                                                .map(|patches_cbor| {
                                                    Some((state_hash, patches_cbor))
                                                })
                                        })
                                        .map_err(RelayError::InvalidChange),
                                    None => Ok(None),
                                };
                                Ok::<_, RelayError>((
                                    deferred,
                                    pending_snapshot,
                                    provider_for_snap,
                                    thin_fanout,
                                ))
                            })
                            .await
                            .map_err(|join_err| {
                                WsRelayError::Transport(format!(
                                    "relay submit_changes blocking task panicked: {join_err}"
                                ))
                            })?;
                            match submit {
                                Ok((
                                    deferred,
                                    pending_snapshot,
                                    provider_for_snap,
                                    thin_fanout,
                                )) => {
                                    if let (Some(pending), Some(provider)) =
                                        (pending_snapshot, provider_for_snap)
                                    {
                                        relay.spawn_background_snapshot(pending, provider);
                                    }
                                    match thin_fanout {
                                        Ok(thin_fanout) => {
                                            relay
                                                .deliver_deferred_submit_result(
                                                    &sender_for_task,
                                                    (session_id, registration_id),
                                                    &request_meta,
                                                    deferred,
                                                    thin_fanout,
                                                    thin_order,
                                                )
                                                .await
                                        }
                                        Err(error) => {
                                            drop(thin_order);
                                            let nack =
                                                relay.relay_error_nack_frame(&request_meta, &error);
                                            relay
                                                .enqueue_control(
                                                    &sender_for_task,
                                                    session_id,
                                                    registration_id,
                                                    &nack,
                                                )
                                                .await
                                        }
                                    }
                                }
                                Err(error) => {
                                    drop(thin_order);
                                    let nack = relay.relay_error_nack_frame(&request_meta, &error);
                                    relay
                                        .enqueue_control(
                                            &sender_for_task,
                                            session_id,
                                            registration_id,
                                            &nack,
                                        )
                                        .await
                                }
                            }
                        });
                        session_open = commit_task.await.map_err(|join_err| {
                            WsRelayError::Transport(format!(
                                "relay submit_changes commit task panicked: {join_err}"
                            ))
                        })??;
                    }
                    FramePayload::CommandRequest(req) => {
                        if let Some(ref ticket) = auth_ticket {
                            if let Err((code, diag)) =
                                authorize_command_request(req, ticket, auth_clock_skew_secs)
                            {
                                let nack = self.nack_for(&frame, code, diag);
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        }
                        if !is_thin {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "CommandRequest is not valid on an embedded session",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        if frame.request_id.is_none() {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "CommandRequest requires a non-null request_id",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        let req = std::mem::replace(req, CommandRequest::CloseUndoGroup);
                        // Strict lock order: `self.room` -> `self.thin_order_lock` ->
                        // non-blocking global `blocking_permits` right before `spawn_blocking`.
                        let room = Arc::clone(&self.room).write_owned().await;
                        let thin_order = Arc::clone(&self.thin_order_lock).lock_owned().await;
                        if !self.is_session_owner(session_id, registration_id)? {
                            drop(thin_order);
                            drop(room);
                            break;
                        }
                        let permit = match self.blocking_permits.clone().try_acquire_owned() {
                            Ok(permit) => permit,
                            Err(_) => {
                                drop(thin_order);
                                drop(room);
                                let nack = self.nack_for(
                                    &frame,
                                    "BlockingCapacityExhausted",
                                    "relay blocking capacity is exhausted; retry after \
                                     in-flight submissions drain",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        };
                        // Tie thin command persistence, background snapshot launch, and peer
                        // fan-out to a spawned non-cancellable task.
                        let relay = self.clone();
                        let sender_for_task = sender.clone();
                        let request_meta = request_header_stub(&frame);
                        let commit_task = tokio::spawn(async move {
                            let outcome = tokio::task::spawn_blocking(move || {
                                let _permit = permit;
                                let (mut deferred, provider_for_snap) = {
                                    let mut room = room;
                                    let deferred = match req {
                                        CommandRequest::Execute {
                                            command_bytes,
                                            undoable,
                                            undo_group,
                                        } => room.execute_thin_command_deferred(
                                            session_id,
                                            &command_bytes,
                                            undoable,
                                            undo_group,
                                        )?,
                                        CommandRequest::Undo => {
                                            room.thin_undo_deferred(session_id)?
                                        }
                                        CommandRequest::Redo => {
                                            room.thin_redo_deferred(session_id)?
                                        }
                                        CommandRequest::CloseUndoGroup => {
                                            room.thin_close_undo_group_deferred(session_id)?
                                        }
                                        CommandRequest::ExecuteReapplyPlan {
                                            plan_bytes,
                                            undoable,
                                            undo_group,
                                        } => room.execute_thin_reapply_plan_deferred(
                                            session_id,
                                            &plan_bytes,
                                            undoable,
                                            undo_group,
                                        )?,
                                    };
                                    let provider = deferred
                                        .pending_snapshot
                                        .as_ref()
                                        .map(|_| room.provider().clone());
                                    (deferred, provider)
                                };
                                let pending_snapshot = deferred.pending_snapshot.take();
                                let resolved = deferred
                                    .into_command_result()
                                    .map(|(command_result, _)| command_result);
                                Ok::<_, RelayError>((resolved, pending_snapshot, provider_for_snap))
                            })
                            .await
                            .map_err(|join_err| {
                                WsRelayError::Transport(format!(
                                    "relay thin command blocking task panicked: {join_err}"
                                ))
                            })?;
                            match outcome {
                                Ok((resolved, pending_snapshot, provider_for_snap)) => {
                                    if let (Some(pending), Some(provider)) =
                                        (pending_snapshot, provider_for_snap)
                                    {
                                        relay.spawn_background_snapshot(pending, provider);
                                    }
                                    match resolved {
                                        Ok(result) => {
                                            relay
                                                .deliver_thin_command_result(
                                                    &sender_for_task,
                                                    session_id,
                                                    registration_id,
                                                    &request_meta,
                                                    result,
                                                    Some(thin_order),
                                                )
                                                .await
                                        }
                                        Err(error) => {
                                            drop(thin_order);
                                            let nack =
                                                relay.relay_error_nack_frame(&request_meta, &error);
                                            relay
                                                .enqueue_control(
                                                    &sender_for_task,
                                                    session_id,
                                                    registration_id,
                                                    &nack,
                                                )
                                                .await
                                        }
                                    }
                                }
                                Err(error) => {
                                    drop(thin_order);
                                    let nack = relay.relay_error_nack_frame(&request_meta, &error);
                                    relay
                                        .enqueue_control(
                                            &sender_for_task,
                                            session_id,
                                            registration_id,
                                            &nack,
                                        )
                                        .await
                                }
                            }
                        });
                        session_open = commit_task.await.map_err(|join_err| {
                            WsRelayError::Transport(format!(
                                "relay thin command commit task panicked: {join_err}"
                            ))
                        })??;
                    }
                    FramePayload::ReadRequest(req) => {
                        if let Some(ref ticket) = auth_ticket {
                            if !ticket.permissions.read {
                                let nack = self.nack_for(
                                    &frame,
                                    "Forbidden",
                                    "ticket lacks read permission",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                            if ticket.is_expired_at(auth::current_unix_secs(), auth_clock_skew_secs)
                            {
                                let nack = self.nack_for(
                                    &frame,
                                    "TokenExpired",
                                    "room ticket has expired",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        }
                        if !is_thin {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "ReadRequest is not valid on an embedded session",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        if frame.request_id.is_none() {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "ReadRequest requires a non-null request_id",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        let req = std::mem::replace(req, ReadRequest::RegistryKeys);
                        // Strict lock order: shared `self.room.read_owned()` FIRST, then
                        // global `blocking_permits`, then offload onto `spawn_blocking` so
                        // concurrent reads proceed in parallel without stalling Tokio workers.
                        let room = Arc::clone(&self.room).read_owned().await;
                        let permit = match self.blocking_permits.clone().try_acquire_owned() {
                            Ok(permit) => permit,
                            Err(_) => {
                                drop(room);
                                let nack = self.nack_for(
                                    &frame,
                                    "BlockingCapacityExhausted",
                                    "relay blocking capacity is exhausted; retry after \
                                     in-flight submissions drain",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        };
                        let read_outcome = tokio::task::spawn_blocking(move || {
                            let _permit = permit;
                            let room = room;
                            match req {
                                ReadRequest::Query { query_bytes } => {
                                    room.thin_read(session_id, &query_bytes)
                                }
                                ReadRequest::RegistryKeys => room.thin_registry_keys(session_id),
                            }
                        })
                        .await
                        .map_err(|join_err| {
                            WsRelayError::Transport(format!(
                                "relay thin read blocking task panicked: {join_err}"
                            ))
                        })?;
                        match read_outcome {
                            Ok(read_result) => {
                                let response = WireFrame {
                                    protocol_version: WIRE_PROTOCOL_VERSION,
                                    frame_type: FrameType::ReadResponse,
                                    session_id,
                                    document_id: self.document_id,
                                    scope_id: Some(self.scope_id),
                                    request_id: frame.request_id,
                                    payload: FramePayload::ReadResponse(ReadResponse {
                                        state_hash: read_result.state_hash,
                                        view_bytes: read_result.view_cbor,
                                    }),
                                    checksum: None,
                                };
                                session_open = self
                                    .enqueue_control(
                                        &sender,
                                        session_id,
                                        registration_id,
                                        &response,
                                    )
                                    .await?;
                            }
                            Err(error) => {
                                let nack = self.relay_error_nack_frame(&frame, &error);
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                            }
                        }
                    }
                    FramePayload::PresenceUpdate { sequence, body } => {
                        if let Some(ref ticket) = auth_ticket {
                            if !ticket.permissions.allows_presence()
                                || ticket
                                    .is_expired_at(auth::current_unix_secs(), auth_clock_skew_secs)
                            {
                                continue;
                            }
                        }
                        let now = tokio::time::Instant::now();
                        let elapsed = now.duration_since(presence_last_refill).as_secs_f64();
                        presence_last_refill = now;
                        presence_tokens = (presence_tokens
                            + elapsed * f64::from(self.presence_per_second))
                        .min(f64::from(self.presence_burst));
                        if presence_tokens < 1.0 {
                            continue;
                        }
                        presence_tokens -= 1.0;

                        match self.record_presence_if_owner(
                            session_id,
                            registration_id,
                            *sequence,
                            body,
                        )? {
                            None => break,
                            // Presence is ephemeral: SPEC-007 allows dropping it under
                            // pressure, so a full peer queue never costs the session.
                            Some(true) => {
                                self.broadcast_except(session_id, frame, false).await?;
                            }
                            Some(false) => {}
                        }
                    }
                    FramePayload::VersionSummary(summary) => {
                        if let Some(ref ticket) = auth_ticket {
                            if !ticket.permissions.read {
                                let nack = self.nack_for(
                                    &frame,
                                    "Forbidden",
                                    "ticket lacks read permission",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                            if ticket.is_expired_at(auth::current_unix_secs(), auth_clock_skew_secs)
                            {
                                let nack = self.nack_for(
                                    &frame,
                                    "TokenExpired",
                                    "room ticket has expired",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        }
                        if is_thin {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "VersionSummary is not valid on a thin session",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        let Some(request_id) = frame.request_id else {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "VersionSummary requires a non-null request_id",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        };
                        let summary = std::mem::replace(
                            summary,
                            VersionSummary {
                                mode: CatchUpMode::Auto,
                                actor_max: Vec::new(),
                                heads: Vec::new(),
                            },
                        );
                        // Strict lock order: shared `self.room.read()` FIRST, then global
                        // `blocking_permits` (so contended rooms never drain global permits).
                        let (anchor, permit) = {
                            let room = self.room.read().await;
                            let permit = match self.blocking_permits.clone().try_acquire_owned() {
                                Ok(permit) => permit,
                                Err(_) => {
                                    drop(room);
                                    let nack = self.nack_for(
                                        &frame,
                                        "BlockingCapacityExhausted",
                                        "relay blocking capacity is exhausted; retry after \
                                         in-flight submissions drain",
                                    );
                                    session_open = self
                                        .enqueue_control(
                                            &sender,
                                            session_id,
                                            registration_id,
                                            &nack,
                                        )
                                        .await?;
                                    continue;
                                }
                            };
                            let anchor =
                                room.capture_catch_up_anchor(&summary.actor_max, &summary.heads);
                            (anchor, permit)
                        };
                        let threshold_bytes = self.catch_up_snapshot_threshold_bytes;
                        let peer_max_frame_bytes = sender.peer_max_frame_bytes;
                        let catch_up = tokio::task::spawn_blocking(move || {
                            let _permit = permit;
                            plan_catch_up_frames(
                                session_id,
                                request_id,
                                summary,
                                anchor,
                                threshold_bytes,
                                peer_max_frame_bytes,
                            )
                        })
                        .await
                        .map_err(|join_err| {
                            WsRelayError::Transport(format!(
                                "relay catch-up blocking task panicked: {join_err}"
                            ))
                        })?;
                        match catch_up {
                            Ok(CatchUpOutcome::Frames(frames)) => {
                                for raw in frames {
                                    match sender
                                        .send_binary_backpressured(Arc::new(raw), self.idle_timeout)
                                        .await
                                    {
                                        Ok(()) => {}
                                        Err(EnqueueError::Full) => {
                                            self.close_slow_consumer(session_id, registration_id)
                                                .await?;
                                            session_open = false;
                                            break;
                                        }
                                        Err(EnqueueError::Closed) => {
                                            return Err(WsRelayError::Transport(
                                                "writer task is closed".into(),
                                            ));
                                        }
                                    }
                                }
                                idle_deadline = tokio::time::Instant::now() + self.idle_timeout;
                            }
                            Ok(CatchUpOutcome::LimitExceeded { actual, maximum }) => {
                                let diag = format!(
                                    "limit={};actual={actual};maximum={maximum}",
                                    LimitKind::CborInputBytes.registry_name()
                                );
                                let nack = self.nack_for(&frame, "LimitExceeded", &diag);
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                            }
                            Err(CatchUpError::Relay(error)) => {
                                let nack = self.relay_error_nack_frame(&frame, &error);
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                            }
                            Err(CatchUpError::Ws(error)) => return Err(error),
                        }
                    }
                    FramePayload::SealRequest(req) => {
                        if let Some(ref ticket) = auth_ticket {
                            if !ticket.permissions.seal {
                                let nack = self.nack_for(
                                    &frame,
                                    "Forbidden",
                                    "ticket lacks seal permission",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                            if ticket.is_expired_at(auth::current_unix_secs(), auth_clock_skew_secs)
                            {
                                let nack = self.nack_for(
                                    &frame,
                                    "TokenExpired",
                                    "room ticket has expired",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                            if req.successor_document_id != ticket.document_id {
                                let nack = self.nack_for(
                                    &frame,
                                    "Forbidden",
                                    "ticket does not authorize target successor document",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        }
                        if frame.request_id.is_none() {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "SealRequest requires a non-null request_id",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        let successor_document_id = req.successor_document_id;
                        let successor_scope_id = req.successor_scope_id;
                        if (successor_document_id, successor_scope_id)
                            == (self.document_id, self.scope_id)
                        {
                            let err = RelayError::InvalidChange(CollabError::InvalidRange);
                            let nack = self.relay_error_nack_frame(&frame, &err);
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        // Strict lock order: acquire `self.room.write_owned()` FIRST, reserve
                        // the successor slot, then acquire global `blocking_permits` right
                        // before `spawn_blocking`.
                        let room = Arc::clone(&self.room).write_owned().await;
                        if !self.is_session_owner(session_id, registration_id)? {
                            drop(room);
                            break;
                        }
                        let was_already_sealed = room.lineage().seal.is_some();
                        let succ_reservation = if !was_already_sealed {
                            match &self.multi_room_slots {
                                Some(slots) => {
                                    let succ_key = (successor_document_id, successor_scope_id);
                                    let mut map = lock_sync(slots)?;
                                    if let std::collections::btree_map::Entry::Vacant(vacant) =
                                        map.entry(succ_key)
                                    {
                                        let notify = Arc::new(Notify::new());
                                        vacant.insert(RoomSlotEntry::Loading(Arc::clone(&notify)));
                                        Ok(Some(LoadingRoomGuard {
                                            rooms: Arc::clone(slots),
                                            key: succ_key,
                                            notify,
                                            completed: false,
                                        }))
                                    } else {
                                        Err(())
                                    }
                                }
                                None => Ok(None),
                            }
                        } else {
                            Ok(None)
                        };
                        let succ_loading_guard = match succ_reservation {
                            Ok(guard) => guard,
                            Err(()) => {
                                drop(room);
                                let nack = self.nack_for(
                                    &frame,
                                    "Rejected",
                                    "successor scope is already active",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        };
                        let permit = match self.blocking_permits.clone().try_acquire_owned() {
                            Ok(permit) => permit,
                            Err(_) => {
                                drop(succ_loading_guard);
                                drop(room);
                                let nack = self.nack_for(
                                    &frame,
                                    "BlockingCapacityExhausted",
                                    "relay blocking capacity is exhausted; retry after \
                                     in-flight submissions drain",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        };
                        let relay = self.clone();
                        let sender_for_task = sender.clone();
                        let request_meta = request_header_stub(&frame);
                        let seal_task = tokio::spawn(async move {
                            let seal_outcome = tokio::task::spawn_blocking(move || {
                                let _permit = permit;
                                let mut room = room;
                                room.seal_and_seed_successor(
                                    successor_document_id,
                                    successor_scope_id,
                                )
                            })
                            .await
                            .map_err(|join_err| {
                                WsRelayError::Transport(format!(
                                    "relay seal_and_seed_successor blocking task panicked: {join_err}"
                                ))
                            })?;
                            drop(succ_loading_guard);
                            match seal_outcome {
                                Ok(lineage) => {
                                    let pred_link = lineage.predecessor.as_ref().map(
                                        collab_provider::ScopePredecessorRecord::to_predecessor_link,
                                    );
                                    let seal_link = lineage
                                        .seal
                                        .as_ref()
                                        .map(collab_provider::ScopeSealRecord::to_document_seal);
                                    let response = WireFrame::scope_lineage(
                                        session_id,
                                        relay.document_id,
                                        relay.scope_id,
                                        request_meta.request_id,
                                        pred_link.clone(),
                                        seal_link.clone(),
                                    );
                                    let prepared =
                                        relay.try_enqueue_control_sync(&sender_for_task, &response);
                                    if !was_already_sealed {
                                        let push = WireFrame::scope_lineage(
                                            session_id,
                                            relay.document_id,
                                            relay.scope_id,
                                            None,
                                            pred_link,
                                            seal_link,
                                        );
                                        relay.broadcast_except(session_id, push, true).await?;
                                    }
                                    let prepared = prepared?;
                                    relay
                                        .finish_prepared_control(
                                            session_id,
                                            registration_id,
                                            prepared,
                                        )
                                        .await
                                }
                                Err(error) => {
                                    let nack = relay.relay_error_nack_frame(&request_meta, &error);
                                    relay
                                        .enqueue_control(
                                            &sender_for_task,
                                            session_id,
                                            registration_id,
                                            &nack,
                                        )
                                        .await
                                }
                            }
                        });
                        session_open = seal_task.await.map_err(|join_err| {
                            WsRelayError::Transport(format!(
                                "relay seal task panicked: {join_err}"
                            ))
                        })??;
                    }
                    FramePayload::LineageRequest => {
                        if let Some(ref ticket) = auth_ticket {
                            if !ticket.permissions.read {
                                let nack = self.nack_for(
                                    &frame,
                                    "Forbidden",
                                    "ticket lacks read permission",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                            if ticket.is_expired_at(auth::current_unix_secs(), auth_clock_skew_secs)
                            {
                                let nack = self.nack_for(
                                    &frame,
                                    "TokenExpired",
                                    "room ticket has expired",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        }
                        if frame.request_id.is_none() {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "LineageRequest requires a non-null request_id",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        }
                        let (pred_link, seal_link) = {
                            let room = self.room.read().await;
                            let lineage = room.lineage();
                            (
                                lineage.predecessor.as_ref().map(
                                    collab_provider::ScopePredecessorRecord::to_predecessor_link,
                                ),
                                lineage
                                    .seal
                                    .as_ref()
                                    .map(collab_provider::ScopeSealRecord::to_document_seal),
                            )
                        };
                        let response = WireFrame::scope_lineage(
                            session_id,
                            self.document_id,
                            self.scope_id,
                            frame.request_id,
                            pred_link,
                            seal_link,
                        );
                        session_open = self
                            .enqueue_control(&sender, session_id, registration_id, &response)
                            .await?;
                    }
                    FramePayload::PlanReapplyRequest(req) => {
                        if let Some(ref ticket) = auth_ticket {
                            if !ticket.permissions.read {
                                let nack = self.nack_for(
                                    &frame,
                                    "Forbidden",
                                    "ticket lacks read permission",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                            if ticket.is_expired_at(auth::current_unix_secs(), auth_clock_skew_secs)
                            {
                                let nack = self.nack_for(
                                    &frame,
                                    "TokenExpired",
                                    "room ticket has expired",
                                );
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        }
                        let Some(request_id) = frame.request_id else {
                            let nack = self.nack_for(
                                &frame,
                                "UnexpectedFrame",
                                "PlanReapplyRequest requires a non-null request_id",
                            );
                            session_open = self
                                .enqueue_control(&sender, session_id, registration_id, &nack)
                                .await?;
                            continue;
                        };
                        // Strict lock order: shared `self.room.read()` FIRST, then global
                        // `blocking_permits` right before `spawn_blocking`.
                        let (captured_context, permit) = {
                            let room = self.room.read().await;
                            let permit = match self.blocking_permits.clone().try_acquire_owned() {
                                Ok(permit) => permit,
                                Err(_) => {
                                    drop(room);
                                    let nack = self.nack_for(
                                        &frame,
                                        "BlockingCapacityExhausted",
                                        "relay blocking capacity is exhausted; retry after \
                                         in-flight submissions drain",
                                    );
                                    session_open = self
                                        .enqueue_control(
                                            &sender,
                                            session_id,
                                            registration_id,
                                            &nack,
                                        )
                                        .await?;
                                    continue;
                                }
                            };
                            (room.capture_sealed_reapply_context(), permit)
                        };
                        let context = match captured_context {
                            Ok(ctx) => ctx,
                            Err(error) => {
                                drop(permit);
                                let nack = self.relay_error_nack_frame(&frame, &error);
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                                continue;
                            }
                        };
                        let req = std::mem::replace(req, PlanReapplyRequest::Changes(Vec::new()));
                        let plan_outcome = tokio::task::spawn_blocking(move || {
                            let _permit = permit;
                            match req {
                                PlanReapplyRequest::Changes(changes) => {
                                    context.plan_changes(&changes)
                                }
                                PlanReapplyRequest::Commands(commands) => {
                                    context.plan_commands(&commands)
                                }
                            }
                        })
                        .await
                        .map_err(|join_err| {
                            WsRelayError::Transport(format!(
                                "relay plan_reapply blocking task panicked: {join_err}"
                            ))
                        })?;
                        match plan_outcome {
                            Ok(plan_bytes) => {
                                let response = WireFrame::plan_reapply_response(
                                    session_id,
                                    self.document_id,
                                    self.scope_id,
                                    request_id,
                                    plan_bytes,
                                );
                                session_open = self
                                    .enqueue_control(
                                        &sender,
                                        session_id,
                                        registration_id,
                                        &response,
                                    )
                                    .await?;
                            }
                            Err(error) => {
                                let nack = self.relay_error_nack_frame(&frame, &error);
                                session_open = self
                                    .enqueue_control(&sender, session_id, registration_id, &nack)
                                    .await?;
                            }
                        }
                    }
                    FramePayload::Ping => {
                        let pong = self.pong_for(&frame);
                        session_open = self
                            .enqueue_control(&sender, session_id, registration_id, &pong)
                            .await?;
                    }
                    FramePayload::Pong => {}
                    FramePayload::Close => break,
                    _ => {
                        let nack = self.nack_for(
                            &frame,
                            "UnexpectedFrame",
                            "frame type is not valid after handshake",
                        );
                        session_open = self
                            .enqueue_control(&sender, session_id, registration_id, &nack)
                            .await?;
                    }
                }
            }
            Ok(())
        }
        .await;

        let owned_entry = self.remove_session_and_presence_if_owner(session_id, registration_id);
        let was_owned = owned_entry.is_some();
        if let Some(entry) = owned_entry {
            if entry.is_thin {
                session_guard.needs_thin_cleanup = true;
                self.room.write().await.close_thin_session(session_id);
                session_guard.needs_thin_cleanup = false;
            }
            drop(entry);
        }
        drop(sender);
        if let Some(writer) = session_guard.writer.as_mut() {
            if was_owned
                || tokio::time::timeout(Duration::from_millis(250), writer)
                    .await
                    .is_err()
            {
                if let Some(writer) = session_guard.writer.take() {
                    writer.abort();
                    let _ = writer.await;
                }
            } else {
                session_guard.writer = None;
            }
        }
        drop(session_guard);
        session_result
    }

    async fn terminate_session_with_signal(
        &self,
        session_id: ActorId,
        registration_id: u64,
        frames: Vec<OutboundBytes>,
        ws_close: Option<CloseFrame<'static>>,
    ) {
        let entry = self.remove_session_and_presence_if_owner(session_id, registration_id);
        let Some(mut entry) = entry else {
            return;
        };
        if entry.is_thin {
            let mut close_guard = ThinSessionOpenGuard {
                room: Arc::clone(&self.room),
                session_id,
                armed: true,
            };
            self.room.write().await.close_thin_session(session_id);
            close_guard.armed = false;
        }
        if let Some(terminal) = entry.terminal.take() {
            let _ = terminal.send(TerminalSignal { frames, ws_close });
        }
        let _ = entry.cancel_reader.send(true);
    }

    fn relay_error_nack_frame(&self, request: &WireFrame, error: &RelayError) -> WireFrame {
        relay_error_nack_for_target(request, self.document_id, Some(self.scope_id), error)
    }

    /// Encode once and enqueue on the session's bounded outbound queue.
    /// Returns false when the session was dropped as a slow consumer.
    /// Acknowledges a durable submit to its sender and fans the accepted
    /// changes out to every other session. The changes are already durable,
    /// so the fan-out never depends on whether the sender's own Ack could be
    /// enqueued; a failed Ack delivery is reported only after the fan-out.
    fn spawn_background_snapshot(&self, pending: collab_relay::PendingSnapshotWrite, provider: P) {
        let room = Arc::clone(&self.room);
        tokio::spawn(async move {
            let pending_for_persist = pending.clone();
            let persist_result =
                match tokio::task::spawn_blocking(move || pending_for_persist.persist(&provider))
                    .await
                {
                    Ok(result) => result,
                    Err(error) => collab_relay::SnapshotPersistResult::WriteFailed(
                        ProviderError::Io(format!("snapshot persist task panicked: {error}")),
                    ),
                };
            let mut room = room.write().await;
            let _ = room.complete_snapshot_write(pending, persist_result);
        });
    }

    async fn deliver_deferred_submit_result(
        &self,
        sender: &SessionSender,
        (session_id, registration_id): (ActorId, u64),
        request: &WireFrame,
        result: collab_relay::DeferredSubmitResult,
        thin_fanout: Option<(KernelStateHash, Vec<u8>)>,
        mut thin_order: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> WsResult<bool> {
        let patch_push_change_ids = result.durable_ids.clone();
        let ack = self.ack_for(request, result.durable_ids, result.existing_ids);
        // The batch is already durable: never allow a closed/dropped submitter writer
        // to short-circuit peer fan-out.
        let prepared_ack = self.try_enqueue_control_sync(sender, &ack);
        if !result.fanout_changes.is_empty() {
            self.broadcast_commit_fanout(
                session_id,
                result.fanout_changes,
                patch_push_change_ids,
                thin_fanout,
                thin_order.take(),
            )
            .await?;
        } else {
            drop(thin_order);
        }
        let prepared_ack = prepared_ack?;
        self.finish_prepared_control(session_id, registration_id, prepared_ack)
            .await
    }

    #[cfg(test)]
    async fn deliver_submit_result(
        &self,
        sender: &SessionSender,
        session_id: ActorId,
        registration_id: u64,
        request: &WireFrame,
        result: collab_relay::SubmitChangesResult,
    ) -> WsResult<bool> {
        let patch_push_change_ids = result.durable_ids.clone();
        let ack = self.ack_for(request, result.durable_ids, result.existing_ids);
        let ack_delivery = self
            .enqueue_control(sender, session_id, registration_id, &ack)
            .await;
        if !result.fanout_changes.is_empty() {
            let patches_cbor = collab_types::Patch::encode_list_v1(&result.patches)?;
            self.broadcast_commit_fanout(
                session_id,
                result.fanout_changes,
                patch_push_change_ids,
                Some((result.state_hash, patches_cbor)),
                None,
            )
            .await?;
        }
        ack_delivery
    }

    async fn deliver_thin_command_result(
        &self,
        sender: &SessionSender,
        session_id: ActorId,
        registration_id: u64,
        request: &WireFrame,
        result: collab_relay::ThinCommandResult,
        mut thin_order: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> WsResult<bool> {
        let should_fanout = result.change_id.is_some() && !result.fanout_changes.is_empty();
        let fanout_patches = if should_fanout {
            result.patches_cbor.clone()
        } else {
            Vec::new()
        };
        let response = WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::CommandResponse,
            session_id,
            document_id: self.document_id,
            scope_id: Some(self.scope_id),
            request_id: request.request_id,
            payload: FramePayload::CommandResponse(CommandResponse {
                change_id: result.change_id,
                state_hash: result.state_hash,
                patches: result.patches_cbor,
                created: result.created_cbor,
                can_undo: result.can_undo,
                can_redo: result.can_redo,
            }),
            checksum: None,
        };
        // The command is already durable: never allow a closed/dropped submitter writer
        // to short-circuit peer fan-out.
        let prepared_response = self.try_enqueue_control_sync(sender, &response);
        if let Some(change_id) = result.change_id.filter(|_| should_fanout) {
            self.broadcast_commit_fanout(
                session_id,
                result.fanout_changes,
                vec![change_id],
                Some((result.state_hash, fanout_patches)),
                thin_order.take(),
            )
            .await?;
        } else {
            drop(thin_order);
        }
        let prepared_response = prepared_response?;
        self.finish_prepared_control(session_id, registration_id, prepared_response)
            .await
    }

    fn try_enqueue_control_sync(
        &self,
        sender: &SessionSender,
        frame: &WireFrame,
    ) -> WsResult<PreparedControlSend> {
        let mut raw = frame.encode()?;
        if raw.len() > sender.peer_max_frame_bytes {
            if frame.frame_type != FrameType::Nack && frame.frame_type != FrameType::Close {
                let diag = format!(
                    "limit={};actual={};maximum={}",
                    LimitKind::CborInputBytes.registry_name(),
                    raw.len(),
                    sender.peer_max_frame_bytes
                );
                let fallback = self.nack_for(frame, "LimitExceeded", &diag).encode()?;
                if fallback.len() <= sender.peer_max_frame_bytes {
                    raw = fallback;
                } else {
                    return Ok(PreparedControlSend::CloseLimitExceeded(diag));
                }
            } else {
                return Ok(PreparedControlSend::CloseSlowConsumer);
            }
        }
        match sender.try_send_binary(Arc::new(raw)) {
            Ok(()) => Ok(PreparedControlSend::Sent),
            Err(EnqueueError::Full) => Ok(PreparedControlSend::CloseSlowConsumer),
            Err(EnqueueError::Closed) => {
                Err(WsRelayError::Transport("writer task is closed".into()))
            }
        }
    }

    async fn finish_prepared_control(
        &self,
        session_id: ActorId,
        registration_id: u64,
        prepared: PreparedControlSend,
    ) -> WsResult<bool> {
        match prepared {
            PreparedControlSend::Sent => Ok(true),
            PreparedControlSend::CloseLimitExceeded(diag) => {
                self.close_peer_with_nack(session_id, registration_id, "LimitExceeded", &diag)
                    .await?;
                Ok(false)
            }
            PreparedControlSend::CloseSlowConsumer => {
                self.close_slow_consumer(session_id, registration_id)
                    .await?;
                Ok(false)
            }
        }
    }

    async fn enqueue_control(
        &self,
        sender: &SessionSender,
        session_id: ActorId,
        registration_id: u64,
        frame: &WireFrame,
    ) -> WsResult<bool> {
        let prepared = self.try_enqueue_control_sync(sender, frame)?;
        self.finish_prepared_control(session_id, registration_id, prepared)
            .await
    }

    async fn close_peer_with_nack(
        &self,
        session_id: ActorId,
        registration_id: u64,
        code: &str,
        diagnostic: &str,
    ) -> WsResult<()> {
        let nack = Arc::new(
            self.unsolicited_nack(session_id, code, diagnostic)
                .encode()?,
        );
        let close = Arc::new(self.close_for(session_id).encode()?);
        self.terminate_session_with_signal(session_id, registration_id, vec![nack, close], None)
            .await;
        Ok(())
    }

    /// Drop a session whose bounded outbound queue overflowed: deregister it
    /// and hand the writer the structured SlowConsumer Nack plus Close over
    /// the dedicated terminal channel (which bypasses the full queue), per
    /// SPEC-007 backpressure. Durable changes are not silently dropped — the
    /// peer must reconnect and recover from the provider cursor.
    async fn close_slow_consumer(&self, session_id: ActorId, registration_id: u64) -> WsResult<()> {
        self.close_peer_with_nack(
            session_id,
            registration_id,
            "SlowConsumer",
            "outbound queue overflow; session dropped, reconnect to recover",
        )
        .await
    }

    fn decode_binary_frame(&self, bytes: &[u8]) -> WsResult<WireFrame> {
        decode_binary_frame_with_max(bytes, self.max_frame_bytes)
    }

    fn validate_hello(&self, frame: &WireFrame) -> WsResult<()> {
        if frame.frame_type != FrameType::ClientHello {
            return Err(WsRelayError::Protocol(
                "first frame must be ClientHello".into(),
            ));
        }
        if frame.document_id != self.document_id || frame.scope_id != Some(self.scope_id) {
            return Err(WsRelayError::Protocol(
                "ClientHello targets a different document or scope".into(),
            ));
        }
        let FramePayload::ClientHello(hello) = &frame.payload else {
            return Err(WsRelayError::Protocol(
                "ClientHello frame has the wrong payload".into(),
            ));
        };
        if hello.max_frame_bytes < MIN_PEER_MAX_FRAME_BYTES {
            return Err(WsRelayError::Protocol(format!(
                "ClientHello max_frame_bytes must be at least {MIN_PEER_MAX_FRAME_BYTES}, got {}",
                hello.max_frame_bytes
            )));
        }
        let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
        if !hello.change_body_versions.contains(&change_body)
            || !hello.canonical_state_epochs.contains(&canonical_state)
            || !hello.snapshot_blob_versions.contains(&snapshot_blob)
        {
            return Err(WsRelayError::Protocol(format!(
                "client does not offer executable artifact tuple ({change_body},{canonical_state},{snapshot_blob})"
            )));
        }
        if hello.official_registry != self.registry_identity {
            return Err(WsRelayError::ComponentRegistryMismatch {
                offered: hello.official_registry,
                required: self.registry_identity,
            });
        }
        // Rule H3: the room is refused only for a profile its registry uses and the client lacks.
        let missing: Vec<String> = self
            .state_profiles
            .iter()
            .filter(|profile| !hello.state_profiles.contains(profile))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(WsRelayError::UnsupportedStateProfile { required: missing });
        }
        Ok(())
    }

    fn server_hello_with_hash(
        &self,
        session_id: ActorId,
        request_id: Option<u64>,
        state_hash: KernelStateHash,
    ) -> WireFrame {
        let (change_body_version, canonical_state_epoch, snapshot_blob_version) =
            EXECUTABLE_ARTIFACT_TUPLE;
        WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ServerHello,
            session_id,
            document_id: self.document_id,
            scope_id: Some(self.scope_id),
            request_id,
            payload: FramePayload::ServerHello(ServerHello {
                max_frame_bytes: self.max_frame_bytes as u64,
                presence: true,
                change_body_version,
                canonical_state_epoch,
                snapshot_blob_version,
                state_hash,
                official_registry: self.registry_identity,
                state_profiles: self.state_profiles.clone(),
            }),
            checksum: None,
        }
    }

    fn ack_for(
        &self,
        request: &WireFrame,
        durable_ids: Vec<ChangeId>,
        existing_ids: Vec<ChangeId>,
    ) -> WireFrame {
        WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::Ack,
            session_id: request.session_id,
            document_id: self.document_id,
            scope_id: Some(self.scope_id),
            request_id: request.request_id,
            payload: FramePayload::Ack {
                durable_ids,
                existing_ids,
            },
            checksum: None,
        }
    }

    fn pong_for(&self, request: &WireFrame) -> WireFrame {
        WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::Pong,
            session_id: request.session_id,
            document_id: self.document_id,
            scope_id: Some(self.scope_id),
            request_id: request.request_id,
            payload: FramePayload::Pong,
            checksum: None,
        }
    }

    fn nack_for(&self, request: &WireFrame, code: &str, diagnostic: &str) -> WireFrame {
        nack_for_target(
            request,
            self.document_id,
            Some(self.scope_id),
            code,
            diagnostic,
        )
    }

    fn unsolicited_nack(&self, session_id: ActorId, code: &str, diagnostic: &str) -> WireFrame {
        WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::Nack,
            session_id,
            document_id: self.document_id,
            scope_id: Some(self.scope_id),
            request_id: None,
            payload: FramePayload::Nack(Nack::new(code, diagnostic)),
            checksum: None,
        }
    }

    fn hello_rejection(&self, request: &WireFrame, error: &WsRelayError) -> WireFrame {
        hello_rejection_for_target(request, self.document_id, Some(self.scope_id), error)
    }

    fn close_for(&self, session_id: ActorId) -> WireFrame {
        close_for_target(session_id, self.document_id, Some(self.scope_id))
    }

    async fn broadcast_commit_fanout(
        &self,
        origin: ActorId,
        embedded_changes: Vec<Vec<u8>>,
        patch_push_change_ids: Vec<ChangeId>,
        thin_fanout: Option<(KernelStateHash, Vec<u8>)>,
        thin_order: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> WsResult<()> {
        let mut embedded_recipients = Vec::new();
        let mut thin_recipients = Vec::new();
        {
            let sessions = lock_sync(&self.sessions)?;
            for (peer_id, entry) in sessions.iter() {
                if *peer_id == origin {
                    continue;
                }
                let target = (*peer_id, entry.registration_id, entry.sender.clone());
                if entry.is_thin {
                    thin_recipients.push(target);
                } else {
                    embedded_recipients.push(target);
                }
            }
        }

        let mut slow_consumers = Vec::new();
        let mut limit_exceeded_peers = Vec::new();
        if !embedded_recipients.is_empty() {
            // Move `embedded_changes` into the CBOR tree once (zero clones) and encode
            // from the borrowed `CborValue`. If any peer actually exceeds its negotiated
            // `peer_max_frame_bytes`, move the change byte vectors back out of `cbor_frame`
            // lazily for per-peer chunking — eliminating eager backup clones on small frames.
            let batch_frame = WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::ChangeBatch,
                session_id: origin,
                document_id: self.document_id,
                scope_id: Some(self.scope_id),
                request_id: None,
                payload: FramePayload::ChangeBatch {
                    changes: embedded_changes,
                },
                checksum: None,
            };
            let mut cbor_frame = batch_frame.into_cbor()?;
            let bytes: OutboundBytes = Arc::new(encode(&cbor_frame).map_err(WsRelayError::from)?);
            let mut chunk_changes: Option<Vec<Vec<u8>>> = None;
            for (peer_id, reg_id, sender) in embedded_recipients {
                if bytes.len() <= sender.peer_max_frame_bytes {
                    match sender.try_send_binary(bytes.clone()) {
                        Ok(()) => {}
                        Err(EnqueueError::Full) => slow_consumers.push((peer_id, reg_id)),
                        Err(EnqueueError::Closed) => {}
                    }
                } else {
                    let raw_changes = chunk_changes
                        .get_or_insert_with(|| take_change_batch_payload(&mut cbor_frame));
                    match chunk_change_batches_for_peer(
                        origin,
                        self.document_id,
                        self.scope_id,
                        raw_changes,
                        sender.peer_max_frame_bytes,
                    )? {
                        Ok(chunks) => {
                            for chunk in chunks {
                                match sender.try_send_binary(Arc::new(chunk)) {
                                    Ok(()) => {}
                                    Err(EnqueueError::Full) => {
                                        slow_consumers.push((peer_id, reg_id));
                                        break;
                                    }
                                    Err(EnqueueError::Closed) => break,
                                }
                            }
                        }
                        Err(single_len) => {
                            limit_exceeded_peers.push((
                                peer_id,
                                reg_id,
                                single_len,
                                sender.peer_max_frame_bytes,
                            ));
                        }
                    }
                }
            }
        }

        if let Some((state_hash, patches_cbor)) =
            thin_fanout.filter(|_| !thin_recipients.is_empty())
        {
            let push_frame = WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::PatchPush,
                session_id: origin,
                document_id: self.document_id,
                scope_id: Some(self.scope_id),
                request_id: None,
                payload: FramePayload::PatchPush(PatchPush {
                    change_ids: patch_push_change_ids,
                    state_hash,
                    patches: patches_cbor,
                }),
                checksum: None,
            };
            let bytes: OutboundBytes = Arc::new(push_frame.into_encoded()?);
            for (peer_id, reg_id, sender) in thin_recipients {
                if bytes.len() > sender.peer_max_frame_bytes {
                    limit_exceeded_peers.push((
                        peer_id,
                        reg_id,
                        bytes.len(),
                        sender.peer_max_frame_bytes,
                    ));
                    continue;
                }
                match sender.try_send_binary(bytes.clone()) {
                    Ok(()) => {}
                    Err(EnqueueError::Full) => slow_consumers.push((peer_id, reg_id)),
                    Err(EnqueueError::Closed) => {}
                }
            }
        }
        // Release `thin_order` once `PatchPush` has been enqueued onto all thin recipients and
        // BEFORE any slow-consumer / limit-exceeded teardown acquires `self.room`.
        drop(thin_order);

        for (peer_id, reg_id, actual, maximum) in limit_exceeded_peers {
            let diag = format!(
                "limit={};actual={actual};maximum={maximum}",
                LimitKind::CborInputBytes.registry_name()
            );
            self.close_peer_with_nack(peer_id, reg_id, "LimitExceeded", &diag)
                .await?;
        }
        for (peer_id, reg_id) in slow_consumers {
            self.close_slow_consumer(peer_id, reg_id).await?;
        }
        Ok(())
    }

    /// Encode the frame once and fan the shared bytes out to every other
    /// session. `durable` frames drop the receiving session as a slow
    /// consumer when its bounded queue is full; ephemeral frames (presence)
    /// are dropped for that session instead, per SPEC-007.
    async fn broadcast_except(
        &self,
        origin: ActorId,
        frame: WireFrame,
        durable: bool,
    ) -> WsResult<()> {
        // The frame is owned here, so the payload moves into the encoder
        // rather than being cloned; this is the change fan-out hot path.
        let bytes: OutboundBytes = Arc::new(frame.into_encoded()?);
        let recipients = lock_sync(&self.sessions)?
            .iter()
            .filter_map(|(session_id, entry)| {
                (*session_id != origin && (durable || entry.accepts_presence)).then_some((
                    *session_id,
                    entry.registration_id,
                    entry.sender.clone(),
                ))
            })
            .collect::<Vec<_>>();
        let mut slow_consumers = Vec::new();
        let mut limit_exceeded_peers = Vec::new();
        for (session_id, registration_id, sender) in recipients {
            if bytes.len() > sender.peer_max_frame_bytes {
                if durable {
                    limit_exceeded_peers.push((
                        session_id,
                        registration_id,
                        bytes.len(),
                        sender.peer_max_frame_bytes,
                    ));
                }
                continue;
            }
            match sender.try_send_binary(bytes.clone()) {
                Ok(()) => {}
                Err(EnqueueError::Full) => {
                    if durable {
                        slow_consumers.push((session_id, registration_id));
                    }
                }
                // The session is already tearing down; its cleanup path owns
                // the removal.
                Err(EnqueueError::Closed) => {}
            }
        }
        for (peer_id, reg_id, actual, maximum) in limit_exceeded_peers {
            let diag = format!(
                "limit={};actual={actual};maximum={maximum}",
                LimitKind::CborInputBytes.registry_name()
            );
            self.close_peer_with_nack(peer_id, reg_id, "LimitExceeded", &diag)
                .await?;
        }
        for (session_id, registration_id) in slow_consumers {
            self.close_slow_consumer(session_id, registration_id)
                .await?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct MultiRoomRelayConfig {
    pub room_config: RelayRoomConfig,
    pub relay_actor_id: ActorId,
    pub max_loaded_rooms: usize,
    pub max_concurrent_sessions: usize,
    pub max_frame_bytes: usize,
    pub outbound_queue_frames: usize,
    pub outbound_queue_bytes: usize,
    pub handshake_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub idle_timeout: Duration,
    pub presence_burst: u32,
    pub presence_per_second: u32,
    pub catch_up_snapshot_threshold_bytes: usize,
    pub blocking_permits: usize,
    pub auth_verifier: Option<Arc<RoomTicketVerifier>>,
}

impl Default for MultiRoomRelayConfig {
    fn default() -> Self {
        Self {
            room_config: RelayRoomConfig::default(),
            relay_actor_id: ActorId::from_bytes([0xfe; 16]),
            max_loaded_rooms: DEFAULT_MAX_LOADED_ROOMS,
            max_concurrent_sessions: DEFAULT_MAX_CONCURRENT_SESSIONS,
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            outbound_queue_frames: DEFAULT_OUTBOUND_QUEUE_FRAMES,
            outbound_queue_bytes: DEFAULT_OUTBOUND_QUEUE_BYTES,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            heartbeat_interval: DEFAULT_HEARTBEAT_INTERVAL,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            presence_burst: DEFAULT_PRESENCE_BURST,
            presence_per_second: DEFAULT_PRESENCE_PER_SECOND,
            catch_up_snapshot_threshold_bytes: DEFAULT_CATCH_UP_SNAPSHOT_THRESHOLD_BYTES,
            blocking_permits: DEFAULT_BLOCKING_PERMITS,
            auth_verifier: None,
        }
    }
}

type RoomKey = (DocumentId, ScopeId);
type RoomSlotMap<P> = BTreeMap<RoomKey, RoomSlotEntry<P>>;

enum RoomSlotEntry<P> {
    Loading(Arc<Notify>),
    Ready {
        relay: Arc<WebSocketRelay<P>>,
        active_connections: Arc<AtomicUsize>,
    },
}

struct ActiveConnectionGuard {
    active_connections: Arc<AtomicUsize>,
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        self.active_connections.fetch_sub(1, Ordering::AcqRel);
    }
}

struct LoadingRoomGuard<P> {
    rooms: Arc<SyncMutex<RoomSlotMap<P>>>,
    key: RoomKey,
    notify: Arc<Notify>,
    completed: bool,
}

impl<P> Drop for LoadingRoomGuard<P> {
    fn drop(&mut self) {
        if !self.completed {
            let mut map = lock_sync_recover(&self.rooms);
            if matches!(
                map.get(&self.key),
                Some(RoomSlotEntry::Loading(current)) if Arc::ptr_eq(current, &self.notify)
            ) {
                map.remove(&self.key);
            }
            drop(map);
            self.notify.notify_waiters();
        }
    }
}

enum RoomAcquireOutcome<P> {
    Acquired {
        relay: Arc<WebSocketRelay<P>>,
        _guard: ActiveConnectionGuard,
    },
    Rejected(Box<(WireFrame, WireFrame)>),
}

pub struct MultiRoomWebSocketRelay<P> {
    provider: P,
    config: MultiRoomRelayConfig,
    rooms: Arc<SyncMutex<RoomSlotMap<P>>>,
    blocking_permits: Arc<Semaphore>,
    session_limiter: SessionCapacityLimiter,
}

impl<P: Clone> Clone for MultiRoomWebSocketRelay<P> {
    fn clone(&self) -> Self {
        Self {
            provider: self.provider.clone(),
            config: self.config.clone(),
            rooms: Arc::clone(&self.rooms),
            blocking_permits: Arc::clone(&self.blocking_permits),
            session_limiter: self.session_limiter.clone(),
        }
    }
}

impl<P> MultiRoomWebSocketRelay<P> {
    pub fn new(provider: P, mut config: MultiRoomRelayConfig) -> Self {
        config.max_loaded_rooms = config.max_loaded_rooms.max(1);
        config.max_concurrent_sessions = config.max_concurrent_sessions.max(1);
        config.outbound_queue_frames = config.outbound_queue_frames.max(1);
        config.outbound_queue_bytes = config.outbound_queue_bytes.max(1);
        config.heartbeat_interval = config.heartbeat_interval.max(Duration::from_millis(1));
        config.blocking_permits = config.blocking_permits.clamp(1, Semaphore::MAX_PERMITS);
        let blocking_permits = Arc::new(Semaphore::new(config.blocking_permits));
        let session_limiter = SessionCapacityLimiter::new(config.max_concurrent_sessions);
        Self {
            provider,
            config,
            rooms: Arc::new(SyncMutex::new(BTreeMap::new())),
            blocking_permits,
            session_limiter,
        }
    }

    pub fn websocket_config(&self) -> WebSocketConfig {
        WebSocketConfig {
            max_message_size: Some(self.config.max_frame_bytes),
            max_frame_size: Some(self.config.max_frame_bytes),
            ..Default::default()
        }
    }

    pub async fn loaded_room_count(&self) -> usize {
        lock_sync_recover(&self.rooms).len()
    }
}

impl<P> MultiRoomWebSocketRelay<P>
where
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    pub async fn accept_socket<S>(&self, stream: S) -> WsResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (ws, auth_ticket) = accept_ws_with_auth(
            stream,
            self.websocket_config(),
            self.config.handshake_timeout,
            self.config.auth_verifier.as_ref(),
        )
        .await?;
        self.handle_socket_with_ticket(ws, auth_ticket).await
    }

    pub async fn handle_socket<S>(&self, socket: WebSocketStream<S>) -> WsResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        self.handle_socket_with_ticket(socket, None).await
    }

    pub async fn handle_socket_with_ticket<S>(
        &self,
        mut socket: WebSocketStream<S>,
        auth_ticket: Option<AuthenticatedTicket>,
    ) -> WsResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        if self.config.auth_verifier.is_some() && auth_ticket.is_none() {
            let _ = socket
                .send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Policy,
                    reason: "room ticket authentication required".into(),
                })))
                .await;
            return Err(WsRelayError::Protocol(
                "authenticated relay requires an authenticated room ticket".into(),
            ));
        }
        let (mut sink, mut stream) = socket.split();
        let Some(first) = read_first_handshake_frame(
            &mut sink,
            &mut stream,
            self.config.handshake_timeout,
            self.config.max_frame_bytes,
            None,
        )
        .await?
        else {
            return Ok(());
        };

        if let Some(ref ticket) = auth_ticket {
            if matches!(
                first.frame_type,
                FrameType::ClientHello | FrameType::ClientOpen
            ) {
                let clock_skew_secs = self
                    .config
                    .auth_verifier
                    .as_ref()
                    .map_or(DEFAULT_CLOCK_SKEW_SECS, |v| v.clock_skew_secs());
                if let Err((code, diag)) = authorize_handshake(&first, ticket, clock_skew_secs) {
                    let nack =
                        nack_for_target(&first, first.document_id, first.scope_id, code, diag);
                    let close =
                        close_for_target(first.session_id, first.document_id, first.scope_id);
                    sink.send(Message::Binary(nack.encode()?)).await?;
                    sink.send(Message::Binary(close.encode()?)).await?;
                    return Ok(());
                }
            }
        }

        let pre_room_check: WsResult<ScopeId> = match first.frame_type {
            FrameType::ClientHello => match first.scope_id {
                None => Err(WsRelayError::Protocol(
                    "ClientHello requires a non-null scope_id".into(),
                )),
                Some(scope_id) => validate_hello_stateless(&first).map(|()| scope_id),
            },
            FrameType::ClientOpen => match first.scope_id {
                None => Err(WsRelayError::Protocol(
                    "ClientOpen requires a non-null scope_id".into(),
                )),
                Some(scope_id) => validate_open_stateless(&first).map(|()| scope_id),
            },
            _ => Err(WsRelayError::Protocol(
                "first frame must be ClientHello or ClientOpen".into(),
            )),
        };

        let scope_id = match pre_room_check {
            Ok(scope_id) => scope_id,
            Err(error) => {
                let nack =
                    hello_rejection_for_target(&first, first.document_id, first.scope_id, &error);
                let close = close_for_target(first.session_id, first.document_id, first.scope_id);
                sink.send(Message::Binary(nack.encode()?)).await?;
                sink.send(Message::Binary(close.encode()?)).await?;
                return Ok(());
            }
        };

        let Some(capacity_lease) = self.session_limiter.try_acquire() else {
            send_session_capacity_rejection(&mut sink, &first, first.document_id, Some(scope_id))
                .await?;
            return Ok(());
        };

        match self.acquire_or_recover_room(&first, scope_id).await? {
            RoomAcquireOutcome::Acquired { relay, _guard } => {
                relay
                    .handle_socket_after_first_frame_with_lease(
                        sink,
                        stream,
                        first,
                        auth_ticket,
                        Some(capacity_lease),
                    )
                    .await
            }
            RoomAcquireOutcome::Rejected(pair) => {
                drop(capacity_lease);
                let (nack, close) = *pair;
                let _ = sink.send(Message::Binary(nack.encode()?)).await;
                let _ = sink.send(Message::Binary(close.encode()?)).await;
                Ok(())
            }
        }
    }

    async fn acquire_or_recover_room(
        &self,
        first: &WireFrame,
        scope_id: ScopeId,
    ) -> WsResult<RoomAcquireOutcome<P>> {
        let key = (first.document_id, scope_id);
        loop {
            enum LookupStep<P> {
                Ready(Arc<WebSocketRelay<P>>, ActiveConnectionGuard),
                Waiting,
                CheckCandidates(Vec<(RoomKey, Arc<WebSocketRelay<P>>)>),
                Full,
                StartLoading(LoadingRoomGuard<P>),
            }

            let wait_arc: Arc<Notify>;
            let mut wait_fut: Option<std::pin::Pin<Box<tokio::sync::futures::Notified<'_>>>> = None;
            let step = {
                let mut map = lock_sync(&self.rooms)?;
                match map.get(&key) {
                    Some(RoomSlotEntry::Ready {
                        relay,
                        active_connections,
                    }) => {
                        active_connections.fetch_add(1, Ordering::AcqRel);
                        let guard = ActiveConnectionGuard {
                            active_connections: Arc::clone(active_connections),
                        };
                        LookupStep::Ready(Arc::clone(relay), guard)
                    }
                    Some(RoomSlotEntry::Loading(notify)) => {
                        wait_arc = Arc::clone(notify);
                        let mut pinned = Box::pin(wait_arc.notified());
                        pinned.as_mut().enable();
                        wait_fut = Some(pinned);
                        LookupStep::Waiting
                    }
                    None => {
                        if map.len() < self.config.max_loaded_rooms {
                            let notify = Arc::new(Notify::new());
                            map.insert(key, RoomSlotEntry::Loading(Arc::clone(&notify)));
                            LookupStep::StartLoading(LoadingRoomGuard {
                                rooms: Arc::clone(&self.rooms),
                                key,
                                notify,
                                completed: false,
                            })
                        } else {
                            let candidates: Vec<_> = map
                                .iter()
                                .filter_map(|(cand_key, entry)| match entry {
                                    RoomSlotEntry::Ready {
                                        relay,
                                        active_connections,
                                    } if active_connections.load(Ordering::Acquire) == 0
                                        && relay.active_session_count() == 0 =>
                                    {
                                        Some((*cand_key, Arc::clone(relay)))
                                    }
                                    _ => None,
                                })
                                .collect();
                            if candidates.is_empty() {
                                LookupStep::Full
                            } else {
                                LookupStep::CheckCandidates(candidates)
                            }
                        }
                    }
                }
            };

            let mut loading_guard = match step {
                LookupStep::Ready(relay, guard) => {
                    return Ok(RoomAcquireOutcome::Acquired {
                        relay,
                        _guard: guard,
                    });
                }
                LookupStep::Waiting => {
                    if let Some(fut) = wait_fut {
                        fut.await;
                    }
                    continue;
                }
                LookupStep::Full => {
                    return Ok(RoomAcquireOutcome::Rejected(Box::new((
                        nack_for_target(
                            first,
                            first.document_id,
                            Some(scope_id),
                            "BlockingCapacityExhausted",
                            "maximum loaded relay rooms reached",
                        ),
                        close_for_target(first.session_id, first.document_id, Some(scope_id)),
                    ))));
                }
                LookupStep::CheckCandidates(candidates) => {
                    let mut quiescent_keys = Vec::new();
                    for (cand_key, cand_relay) in candidates {
                        if !cand_relay.has_in_flight_snapshot().await {
                            quiescent_keys.push(cand_key);
                        }
                    }
                    enum PostEvictStep<P> {
                        Retry,
                        Full,
                        StartLoading(LoadingRoomGuard<P>),
                    }
                    let post = {
                        let mut map = lock_sync(&self.rooms)?;
                        if map.contains_key(&key) {
                            PostEvictStep::Retry
                        } else {
                            for cand_key in quiescent_keys {
                                if map.len() < self.config.max_loaded_rooms {
                                    break;
                                }
                                let can_evict = match map.get(&cand_key) {
                                    Some(RoomSlotEntry::Ready {
                                        relay,
                                        active_connections,
                                    }) => {
                                        active_connections.load(Ordering::Acquire) == 0
                                            && relay.active_session_count() == 0
                                            && relay.try_has_no_in_flight_snapshot()
                                    }
                                    _ => false,
                                };
                                if can_evict {
                                    map.remove(&cand_key);
                                }
                            }
                            if map.len() >= self.config.max_loaded_rooms {
                                PostEvictStep::Full
                            } else {
                                let notify = Arc::new(Notify::new());
                                map.insert(key, RoomSlotEntry::Loading(Arc::clone(&notify)));
                                PostEvictStep::StartLoading(LoadingRoomGuard {
                                    rooms: Arc::clone(&self.rooms),
                                    key,
                                    notify,
                                    completed: false,
                                })
                            }
                        }
                    };
                    match post {
                        PostEvictStep::Retry => continue,
                        PostEvictStep::Full => {
                            return Ok(RoomAcquireOutcome::Rejected(Box::new((
                                nack_for_target(
                                    first,
                                    first.document_id,
                                    Some(scope_id),
                                    "BlockingCapacityExhausted",
                                    "maximum loaded relay rooms reached",
                                ),
                                close_for_target(
                                    first.session_id,
                                    first.document_id,
                                    Some(scope_id),
                                ),
                            ))));
                        }
                        PostEvictStep::StartLoading(guard) => guard,
                    }
                }
                LookupStep::StartLoading(guard) => guard,
            };

            let permit = match self.blocking_permits.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    drop(loading_guard);
                    return Ok(RoomAcquireOutcome::Rejected(Box::new((
                        nack_for_target(
                            first,
                            first.document_id,
                            Some(scope_id),
                            "BlockingCapacityExhausted",
                            "relay blocking capacity is exhausted; retry after in-flight submissions drain",
                        ),
                        close_for_target(first.session_id, first.document_id, Some(scope_id)),
                    ))));
                }
            };

            let provider = self.provider.clone();
            let doc_id = first.document_id;
            let relay_actor_id = self.config.relay_actor_id;
            let room_config = self.config.room_config;
            let recover_outcome = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                RelayRoom::recover(provider, doc_id, scope_id, relay_actor_id, room_config)
            })
            .await
            .map_err(|join_err| {
                WsRelayError::Transport(format!("relay room recovery task panicked: {join_err}"))
            })?;

            match recover_outcome {
                Ok(room) => {
                    let mut room_relay = WebSocketRelay::new(room)
                        .with_max_frame_bytes(self.config.max_frame_bytes)
                        .with_outbound_queue_frames(self.config.outbound_queue_frames)
                        .with_outbound_queue_bytes(self.config.outbound_queue_bytes)
                        .with_handshake_timeout(self.config.handshake_timeout)
                        .with_heartbeat_interval(self.config.heartbeat_interval)
                        .with_idle_timeout(self.config.idle_timeout)
                        .with_presence_rate_limit(
                            self.config.presence_burst,
                            self.config.presence_per_second,
                        )
                        .with_catch_up_snapshot_threshold_bytes(
                            self.config.catch_up_snapshot_threshold_bytes,
                        )
                        .with_shared_blocking_permits(Arc::clone(&self.blocking_permits))
                        .with_shared_session_limiter(self.session_limiter.clone())
                        .with_multi_room_slots(Arc::clone(&self.rooms));
                    if let Some(ref verifier) = self.config.auth_verifier {
                        room_relay = room_relay.with_auth_verifier(Arc::clone(verifier));
                    }
                    let relay = Arc::new(room_relay);
                    let active_connections = Arc::new(AtomicUsize::new(1));
                    let conn_guard = ActiveConnectionGuard {
                        active_connections: Arc::clone(&active_connections),
                    };
                    let notify = Arc::clone(&loading_guard.notify);
                    {
                        let mut map = lock_sync(&self.rooms)?;
                        map.insert(
                            key,
                            RoomSlotEntry::Ready {
                                relay: Arc::clone(&relay),
                                active_connections,
                            },
                        );
                        loading_guard.completed = true;
                    }
                    notify.notify_waiters();
                    return Ok(RoomAcquireOutcome::Acquired {
                        relay,
                        _guard: conn_guard,
                    });
                }
                Err(relay_err) => {
                    drop(loading_guard);
                    return Ok(RoomAcquireOutcome::Rejected(Box::new((
                        relay_error_nack_for_target(
                            first,
                            first.document_id,
                            Some(scope_id),
                            &relay_err,
                        ),
                        close_for_target(first.session_id, first.document_id, Some(scope_id)),
                    ))));
                }
            }
        }
    }
}

/// Moves the encoded `ChangeBatch` byte-string vectors back out of an assembled
/// `WireFrame` CBOR map without cloning, used lazily by `broadcast_commit_fanout`
/// only when a recipient actually requires smaller frame chunking.
fn take_change_batch_payload(frame_cbor: &mut CborValue) -> Vec<Vec<u8>> {
    let CborValue::Map(entries) = frame_cbor else {
        return Vec::new();
    };
    for (key, value) in entries.iter_mut() {
        if matches!(key, CborValue::Text(name) if name == "payload") {
            let payload = std::mem::replace(value, CborValue::Null);
            let CborValue::Array(items) = payload else {
                return Vec::new();
            };
            return items
                .into_iter()
                .filter_map(|item| match item {
                    CborValue::Bytes(bytes) => Some(bytes),
                    _ => None,
                })
                .collect();
        }
    }
    Vec::new()
}

fn chunk_change_batches_for_peer(
    origin: ActorId,
    document_id: DocumentId,
    scope_id: ScopeId,
    changes: &[Vec<u8>],
    peer_max_frame_bytes: usize,
) -> WsResult<std::result::Result<Vec<Vec<u8>>, usize>> {
    let encode_batch = |batch: Vec<Vec<u8>>| -> WsResult<Vec<u8>> {
        WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ChangeBatch,
            session_id: origin,
            document_id,
            scope_id: Some(scope_id),
            request_id: None,
            payload: FramePayload::ChangeBatch { changes: batch },
            checksum: None,
        }
        .into_encoded()
    };
    let mut out = Vec::new();
    let mut current: Vec<Vec<u8>> = Vec::new();
    let mut current_encoded: Option<Vec<u8>> = None;
    for change in changes {
        let mut candidate = current.clone();
        candidate.push(change.clone());
        let encoded = encode_batch(candidate)?;
        if encoded.len() <= peer_max_frame_bytes {
            current.push(change.clone());
            current_encoded = Some(encoded);
        } else if let Some(prev_bytes) = current_encoded.take() {
            out.push(prev_bytes);
            let single = encode_batch(vec![change.clone()])?;
            if single.len() > peer_max_frame_bytes {
                return Ok(Err(single.len()));
            }
            current = vec![change.clone()];
            current_encoded = Some(single);
        } else {
            return Ok(Err(encoded.len()));
        }
    }
    if let Some(last_bytes) = current_encoded {
        out.push(last_bytes);
    }
    Ok(Ok(out))
}

fn is_negotiable_artifact(kind: ArtifactKind) -> bool {
    matches!(
        kind,
        ArtifactKind::ChangeBody
            | ArtifactKind::CanonicalState
            | ArtifactKind::SnapshotBlob
            | ArtifactKind::SyncProtocolFrame
    )
}

fn relay_error_artifact_versions(error: &RelayError) -> Option<(ArtifactKind, Vec<u16>, Vec<u16>)> {
    let core_error = match error {
        RelayError::InvalidChange(error)
        | RelayError::SemanticRejected { error, .. }
        | RelayError::CommandRejected(error) => Some(error),
        RelayError::Provider(ProviderError::InvalidChange(error)) => Some(error),
        _ => None,
    }?;
    if let CollabError::UnsupportedArtifactVersion {
        artifact,
        requested,
        supported,
    } = core_error
    {
        if !is_negotiable_artifact(*artifact) || supported.is_empty() {
            return None;
        }
        let mut supported_versions: Vec<u16> = supported
            .iter()
            .map(|&v| u16::try_from(v).unwrap_or(u16::MAX))
            .collect();
        supported_versions.sort_unstable();
        supported_versions.dedup();
        Some((
            *artifact,
            vec![u16::try_from(*requested).unwrap_or(u16::MAX)],
            supported_versions,
        ))
    } else {
        None
    }
}

fn sanitize_collab_error_diagnostic(error: &CollabError) -> String {
    match error {
        CollabError::ComponentKernel(kernel_err) => match kernel_err {
            collab_types::ComponentKernelError::LimitExceeded {
                resource,
                actual,
                maximum,
            } => format!(
                "component kernel limit exceeded: resource={resource};actual={actual};maximum={maximum}"
            ),
            other => format!("component kernel: {}", other.code()),
        },
        CollabError::UnsupportedArtifactVersion {
            artifact,
            requested,
            supported,
        } => format!(
            "artifact={};requested={requested};supported={}",
            artifact.registry_name(),
            supported
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",")
        ),
        CollabError::ResyncRequired { .. } => "projection resynchronization required".into(),
        CollabError::UndoUnavailable { .. } => "undo unavailable".into(),
        CollabError::DocumentSealed {
            successor_document_id,
            successor_scope_id,
        } => format!(
            "successor_document_id={};successor_scope_id={}",
            successor_document_id.to_hex(),
            successor_scope_id.to_hex()
        ),
        other => other.to_string(),
    }
}

/// Maps a rejected submit or thin command/read to its Nack code (SPEC-007 "Nack classes").
/// `PendingDependencies`, `ProviderUnavailable`, `AllocationFailed`, and
/// `BlockingCapacityExhausted` are transient: the client keeps the batch and
/// resubmits it unchanged. Every other code rejects the batch or command itself.
fn relay_error_nack(error: &RelayError) -> (&'static str, String) {
    match error {
        RelayError::UnknownThinSession(_) => {
            return ("SessionMismatch", "unknown thin client session".to_owned());
        }
        RelayError::DocumentSealed { seal }
        | RelayError::Provider(
            ProviderError::ScopeSealed(seal) | ProviderError::ScopeAlreadySealed(seal),
        ) => {
            return (
                "DocumentSealed",
                format!(
                    "successor_document_id={};successor_scope_id={};sealed_state_hash={}",
                    seal.successor_document_id.to_hex(),
                    seal.successor_scope_id.to_hex(),
                    seal.sealed_state_hash.to_hex()
                ),
            );
        }
        RelayError::SealNotAllowed { detail } => {
            return ("SealNotAllowed", detail.clone());
        }
        RelayError::NotSealed => {
            return ("Rejected", "scope is not sealed".to_owned());
        }
        RelayError::PendingDependencies { change_ids } => {
            return (
                "PendingDependencies",
                format!(
                    "unresolved={}",
                    change_ids
                        .iter()
                        .map(|id| id.to_hex())
                        .collect::<Vec<_>>()
                        .join(",")
                ),
            );
        }
        RelayError::Provider(
            ProviderError::Io(_)
            | ProviderError::Database(_)
            | ProviderError::CorruptStore(_)
            | ProviderError::StoreInUse(_)
            | ProviderError::LockPoisoned
            | ProviderError::SnapshotChecksumMismatch
            | ProviderError::SnapshotGenerationMismatch { .. }
            | ProviderError::SealCursorMismatch { .. },
        ) => {
            return (
                "ProviderUnavailable",
                "the relay could not persist the batch".to_owned(),
            );
        }
        RelayError::Provider(
            ProviderError::NonEmptySuccessorScope | ProviderError::PredecessorAlreadyRecorded(_),
        ) => {
            return ("Rejected", "successor scope is not empty".to_owned());
        }
        RelayError::Provider(ProviderError::InvalidLineageTarget) => {
            return ("Rejected", "invalid lineage target".to_owned());
        }
        _ => {}
    }
    // A policy refusal names its policy (SPEC-008 "Budget refusal"): terminal, like every code that
    // is not in the transient set.
    if let RelayError::PolicyRefused { code, detail } = error {
        return (code, detail.clone());
    }
    let core_error = match error {
        RelayError::InvalidChange(error)
        | RelayError::SemanticRejected { error, .. }
        | RelayError::BudgetExceeded { error }
        | RelayError::CommandRejected(error) => Some(error),
        RelayError::Provider(ProviderError::InvalidChange(error)) => Some(error),
        _ => None,
    };
    match core_error {
        Some(CollabError::UnsupportedArtifactVersion {
            artifact,
            requested,
            supported,
        }) => {
            let diagnostic = format!(
                "artifact={};requested={requested};supported={}",
                artifact.registry_name(),
                supported
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            );
            if is_negotiable_artifact(*artifact) && !supported.is_empty() {
                ("UnsupportedArtifactVersion", diagnostic)
            } else {
                ("Rejected", diagnostic)
            }
        }
        Some(CollabError::LimitExceeded {
            limit,
            actual,
            maximum,
        }) => (
            "LimitExceeded",
            format!(
                "limit={};actual={actual};maximum={maximum}",
                limit.registry_name()
            ),
        ),
        Some(CollabError::AllocationFailed {
            resource,
            requested,
        }) => (
            "AllocationFailed",
            format!("resource={resource};requested={requested}"),
        ),
        _ => match error {
            RelayError::CommandRejected(error) => match error {
                CollabError::ComponentKernel(
                    collab_types::ComponentKernelError::UnsupportedStateProfile,
                ) => (
                    "InvalidComponentDefinition",
                    sanitize_collab_error_diagnostic(error),
                ),
                CollabError::ComponentKernel(
                    collab_types::ComponentKernelError::RegistryMismatch,
                ) => ("Rejected", sanitize_collab_error_diagnostic(error)),
                other => (other.code(), sanitize_collab_error_diagnostic(other)),
            },
            RelayError::InvalidConfig(message) => ("Rejected", (*message).to_owned()),
            RelayError::WrongDocumentScope { change_id } => (
                "DocumentScopeMismatch",
                format!("change_id={}", change_id.to_hex()),
            ),
            RelayError::DuplicateChangeIdCollision(change_id) => (
                "Rejected",
                format!("duplicate change_id collision: {}", change_id.to_hex()),
            ),
            RelayError::SemanticRejected { change_id, error } => (
                "Rejected",
                format!(
                    "change {}: {}",
                    change_id.to_hex(),
                    sanitize_collab_error_diagnostic(error)
                ),
            ),
            RelayError::InvalidChange(error)
            | RelayError::BudgetExceeded { error }
            | RelayError::Provider(ProviderError::InvalidChange(error)) => {
                ("Rejected", sanitize_collab_error_diagnostic(error))
            }
            RelayError::RecoveryPendingDependencies { change_ids } => (
                "Rejected",
                format!(
                    "recovery pending dependencies: {}",
                    change_ids
                        .iter()
                        .map(|id| id.to_hex())
                        .collect::<Vec<_>>()
                        .join(",")
                ),
            ),
            RelayError::Provider(ProviderError::DocumentScopeMismatch) => (
                "DocumentScopeMismatch",
                "provider rejected mismatched document or scope".to_owned(),
            ),
            RelayError::Provider(ProviderError::ChangeIdCollision(change_id)) => (
                "Rejected",
                format!("change_id collision: {}", change_id.to_hex()),
            ),
            RelayError::Provider(ProviderError::ActorClockConflict { known, attempted }) => (
                "Rejected",
                format!(
                    "actor clock conflict: canonical {}, attempted {}",
                    known.to_hex(),
                    attempted.to_hex()
                ),
            ),
            RelayError::PendingDependencies { .. }
            | RelayError::PolicyRefused { .. }
            | RelayError::UnknownThinSession(_)
            | RelayError::DocumentSealed { .. }
            | RelayError::SealNotAllowed { .. }
            | RelayError::NotSealed
            | RelayError::Provider(
                ProviderError::Io(_)
                | ProviderError::Database(_)
                | ProviderError::CorruptStore(_)
                | ProviderError::StoreInUse(_)
                | ProviderError::LockPoisoned
                | ProviderError::SnapshotChecksumMismatch
                | ProviderError::SnapshotGenerationMismatch { .. }
                | ProviderError::InvalidLineageTarget
                | ProviderError::ScopeSealed(_)
                | ProviderError::ScopeAlreadySealed(_)
                | ProviderError::SealCursorMismatch { .. }
                | ProviderError::PredecessorAlreadyRecorded(_)
                | ProviderError::NonEmptySuccessorScope,
            ) => unreachable!("handled above"),
        },
    }
}

fn artifact_kind_to_wire(kind: ArtifactKind) -> WsResult<u64> {
    match kind {
        ArtifactKind::ChangeBody => Ok(1),
        ArtifactKind::CanonicalState => Ok(2),
        ArtifactKind::SnapshotBlob => Ok(3),
        ArtifactKind::SyncProtocolFrame => Ok(4),
        _ => Err(WsRelayError::Protocol(
            "artifact kind is not negotiable in the sync protocol".into(),
        )),
    }
}

fn artifact_kind_from_wire(value: u64) -> WsResult<ArtifactKind> {
    match value {
        1 => Ok(ArtifactKind::ChangeBody),
        2 => Ok(ArtifactKind::CanonicalState),
        3 => Ok(ArtifactKind::SnapshotBlob),
        4 => Ok(ArtifactKind::SyncProtocolFrame),
        _ => Err(WsRelayError::Protocol(format!(
            "unknown negotiable artifact kind {value}"
        ))),
    }
}

fn canonical_versions(values: &[u16], allow_empty: bool, shape: &'static str) -> WsResult<()> {
    if (!allow_empty && values.is_empty()) || values.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(WsRelayError::Protocol(format!(
            "{shape} must be a canonical sorted set"
        )));
    }
    Ok(())
}

fn versions_to_cbor(values: &[u16]) -> CborValue {
    CborValue::Array(
        values
            .iter()
            .map(|value| CborValue::Int(*value as i128))
            .collect(),
    )
}

fn versions_from_cbor(
    value: CborValue,
    allow_empty: bool,
    shape: &'static str,
) -> WsResult<Vec<u16>> {
    let values = expect_array_any(value, shape)?
        .into_iter()
        .map(|value| {
            u16::try_from(expect_u64(value, shape)?).map_err(|_| {
                WsRelayError::Protocol(format!("{shape} contains a version above uint16"))
            })
        })
        .collect::<WsResult<Vec<_>>>()?;
    canonical_versions(&values, allow_empty, shape)?;
    Ok(values)
}

fn validate_version_summary(summary: &VersionSummary) -> WsResult<()> {
    if summary.actor_max.iter().any(|(_, seq)| *seq == 0) {
        return Err(WsRelayError::Protocol(
            "version-summary actor_sequence must be at least 1".into(),
        ));
    }
    if summary
        .actor_max
        .windows(2)
        .any(|pair| pair[0].0.as_bytes() >= pair[1].0.as_bytes())
    {
        return Err(WsRelayError::Protocol(
            "version-summary actor_max must be strictly ascending and unique".into(),
        ));
    }
    if summary
        .heads
        .windows(2)
        .any(|pair| pair[0].as_bytes() >= pair[1].as_bytes())
    {
        return Err(WsRelayError::Protocol(
            "version-summary heads must be strictly ascending and unique".into(),
        ));
    }
    Ok(())
}

fn validate_snapshot_start(start: &SnapshotStart) -> WsResult<()> {
    if start.total_bytes == 0 {
        return Err(WsRelayError::Protocol(
            "snapshot-start total_bytes must be at least 1".into(),
        ));
    }
    Ok(())
}

fn validate_snapshot_chunk(chunk: &SnapshotChunk) -> WsResult<()> {
    if chunk.data.is_empty() || chunk.data.len() > MAX_SNAPSHOT_CHUNK_DATA_BYTES {
        return Err(WsRelayError::Protocol(
            "snapshot-chunk data length must be in 1..=16777216".into(),
        ));
    }
    Ok(())
}

enum CatchUpOutcome {
    Frames(Vec<Vec<u8>>),
    LimitExceeded { actual: usize, maximum: usize },
}

enum CatchUpError {
    Relay(RelayError),
    Ws(WsRelayError),
}

impl From<RelayError> for CatchUpError {
    fn from(error: RelayError) -> Self {
        Self::Relay(error)
    }
}

impl From<ProviderError> for CatchUpError {
    fn from(error: ProviderError) -> Self {
        Self::Relay(RelayError::Provider(error))
    }
}

impl From<WsRelayError> for CatchUpError {
    fn from(error: WsRelayError) -> Self {
        Self::Ws(error)
    }
}

const fn cbor_bstr_header_len(len: usize) -> usize {
    if len <= 23 {
        1
    } else if len <= 0xff {
        2
    } else if len <= 0xffff {
        3
    } else if len <= 0xffff_ffff {
        5
    } else {
        9
    }
}

fn chunk_catch_up_batches_for_peer(
    session_id: ActorId,
    document_id: DocumentId,
    scope_id: ScopeId,
    request_id: u64,
    changes: &[Vec<u8>],
    state_hash: KernelStateHash,
    peer_max_frame_bytes: usize,
) -> WsResult<std::result::Result<Vec<Vec<u8>>, usize>> {
    let encode_batch = |batch: Vec<Vec<u8>>, done: bool| -> WsResult<Vec<u8>> {
        WireFrame::catch_up_batch(
            session_id,
            document_id,
            scope_id,
            request_id,
            batch,
            done,
            state_hash,
        )
        .into_encoded()
    };
    if changes.is_empty() {
        let encoded = encode_batch(Vec::new(), true)?;
        return if encoded.len() <= peer_max_frame_bytes {
            Ok(Ok(vec![encoded]))
        } else {
            Ok(Err(encoded.len()))
        };
    }

    let mut groups: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut current: Vec<Vec<u8>> = Vec::new();
    for change in changes {
        let mut candidate = current.clone();
        candidate.push(change.clone());
        let probe = encode_batch(candidate, false)?;
        if probe.len() <= peer_max_frame_bytes {
            current.push(change.clone());
        } else if !current.is_empty() {
            groups.push(std::mem::take(&mut current));
            let single = encode_batch(vec![change.clone()], false)?;
            if single.len() > peer_max_frame_bytes {
                return Ok(Err(single.len()));
            }
            current.push(change.clone());
        } else {
            return Ok(Err(probe.len()));
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    let last_idx = groups.len() - 1;
    let mut out = Vec::with_capacity(groups.len());
    for (idx, group) in groups.into_iter().enumerate() {
        out.push(encode_batch(group, idx == last_idx)?);
    }
    Ok(Ok(out))
}

fn split_snapshot_into_chunks(
    session_id: ActorId,
    document_id: DocumentId,
    scope_id: ScopeId,
    request_id: u64,
    snapshot_bytes: &[u8],
    peer_max_frame_bytes: usize,
) -> WsResult<std::result::Result<Vec<Vec<u8>>, usize>> {
    if snapshot_bytes.is_empty() {
        return Err(WsRelayError::Protocol(
            "snapshot blob must not be empty".into(),
        ));
    }
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset < snapshot_bytes.len() {
        let probe_len = WireFrame::snapshot_chunk(
            session_id,
            document_id,
            scope_id,
            request_id,
            offset as u64,
            vec![0u8],
            true,
        )
        .into_encoded()?
        .len();
        if probe_len > peer_max_frame_bytes {
            return Ok(Err(probe_len));
        }
        // `probe_len` includes 2 bytes for the 1-byte bstr (`0x41 0x00`).
        let envelope_without_data_bstr = probe_len - 2;
        let remaining = snapshot_bytes.len() - offset;
        let mut chunk_len = remaining
            .min(MAX_SNAPSHOT_CHUNK_DATA_BYTES)
            .min(peer_max_frame_bytes.saturating_sub(envelope_without_data_bstr + 1));
        while chunk_len > 1
            && envelope_without_data_bstr + cbor_bstr_header_len(chunk_len) + chunk_len
                > peer_max_frame_bytes
        {
            chunk_len -= 1;
        }
        chunk_len = chunk_len.max(1);
        let done = offset + chunk_len == snapshot_bytes.len();
        let encoded = WireFrame::snapshot_chunk(
            session_id,
            document_id,
            scope_id,
            request_id,
            offset as u64,
            snapshot_bytes[offset..offset + chunk_len].to_vec(),
            done,
        )
        .into_encoded()?;
        if encoded.len() > peer_max_frame_bytes {
            return Ok(Err(encoded.len()));
        }
        out.push(encoded);
        offset += chunk_len;
    }
    Ok(Ok(out))
}

fn load_snapshot_tail_bounded<P: DurableDocumentStore>(
    provider: &P,
    document_id: DocumentId,
    scope_id: ScopeId,
    snapshot_cursor: u64,
    target_cursor: u64,
    page_limit: usize,
    threshold_bytes: usize,
) -> Option<Vec<Vec<u8>>> {
    if snapshot_cursor > target_cursor {
        return None;
    }
    if snapshot_cursor == target_cursor {
        return Some(Vec::new());
    }
    let step_limit = page_limit.max(1);
    let mut cursor = Some(snapshot_cursor);
    let mut tail_changes = Vec::new();
    let mut tail_bytes = 0usize;
    let mut last_included_cursor = None;
    loop {
        let page = provider
            .load_after_cursor(document_id, scope_id, cursor, step_limit)
            .ok()?;
        if page.records.is_empty() {
            break;
        }
        let fetched_len = page.records.len();
        let mut passed_target = false;
        for record in page.records {
            if record.ingest_cursor > target_cursor {
                passed_target = true;
                break;
            }
            tail_bytes = tail_bytes.saturating_add(record.canonical_bytes.len());
            if tail_bytes > threshold_bytes {
                return None;
            }
            last_included_cursor = Some(record.ingest_cursor);
            tail_changes.push(record.canonical_bytes.to_vec());
        }
        cursor = page.next_cursor;
        if passed_target || last_included_cursor == Some(target_cursor) || fetched_len < step_limit
        {
            break;
        }
    }
    (last_included_cursor == Some(target_cursor)).then_some(tail_changes)
}

fn plan_catch_up_frames<P: DurableDocumentStore>(
    session_id: ActorId,
    request_id: u64,
    summary: VersionSummary,
    anchor: collab_relay::CatchUpRoomAnchor<P>,
    threshold_bytes: usize,
    peer_max_frame_bytes: usize,
) -> std::result::Result<CatchUpOutcome, CatchUpError> {
    let client_actor_map: BTreeMap<ActorId, u64> = summary.actor_max.iter().copied().collect();
    let client_heads_set: std::collections::BTreeSet<ChangeId> =
        summary.heads.iter().copied().collect();

    if summary.mode == CatchUpMode::Auto
        && !anchor.force_snapshot
        && client_actor_map == anchor.room_actor_max
        && client_heads_set == anchor.room_heads
    {
        let state_hash = anchor
            .room_snapshot
            .state_hash()
            .map_err(RelayError::InvalidChange)?;
        return match chunk_catch_up_batches_for_peer(
            session_id,
            anchor.document_id,
            anchor.scope_id,
            request_id,
            &[],
            state_hash,
            peer_max_frame_bytes,
        )? {
            Ok(frames) => Ok(CatchUpOutcome::Frames(frames)),
            Err(actual) => Ok(CatchUpOutcome::LimitExceeded {
                actual,
                maximum: peer_max_frame_bytes,
            }),
        };
    }

    if summary.mode == CatchUpMode::Auto && !anchor.force_snapshot {
        let mut delta_records = Vec::new();
        let mut delta_bytes = 0usize;
        let mut delta_complete = true;
        for (actor_id, &room_max) in &anchor.room_actor_max {
            let start = client_actor_map
                .get(actor_id)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            if start <= room_max {
                let page = anchor.provider.load_actor_range(
                    anchor.document_id,
                    anchor.scope_id,
                    *actor_id,
                    start,
                    room_max,
                )?;
                let expected_len = room_max - start + 1;
                if page.records.len() as u64 != expected_len {
                    delta_complete = false;
                    break;
                }
                for record in page.records {
                    delta_bytes = delta_bytes.saturating_add(record.canonical_bytes.len());
                    if delta_bytes > threshold_bytes {
                        delta_complete = false;
                        break;
                    }
                    delta_records.push(record);
                }
                if !delta_complete {
                    break;
                }
            }
        }
        if delta_complete {
            delta_records.sort_by_key(|record| (record.ingest_cursor, record.change_id));
            let changes: Vec<Vec<u8>> = delta_records
                .into_iter()
                .map(|record| record.canonical_bytes.to_vec())
                .collect();
            let state_hash = anchor
                .room_snapshot
                .state_hash()
                .map_err(RelayError::InvalidChange)?;
            if let Ok(frames) = chunk_catch_up_batches_for_peer(
                session_id,
                anchor.document_id,
                anchor.scope_id,
                request_id,
                &changes,
                state_hash,
                peer_max_frame_bytes,
            )? {
                return Ok(CatchUpOutcome::Frames(frames));
            }
        }
    }

    let mut stored_choice = None;
    if let Some(target_cursor) = anchor.room_cursor {
        if let Ok(Some(stored)) = anchor
            .provider
            .read_latest_snapshot(anchor.document_id, anchor.scope_id)
        {
            if stored.ingest_cursor <= target_cursor {
                if let Ok(decoded_snap) =
                    collab_snapshot::Snapshot::decode_canonical(&stored.snapshot_bytes)
                {
                    if let Ok(snap_state_hash) = decoded_snap.state_hash() {
                        if let Some(tail_changes) = load_snapshot_tail_bounded(
                            &anchor.provider,
                            anchor.document_id,
                            anchor.scope_id,
                            stored.ingest_cursor,
                            target_cursor,
                            anchor.recovery_page_limit,
                            threshold_bytes,
                        ) {
                            let final_state_hash = anchor
                                .room_snapshot
                                .state_hash()
                                .map_err(RelayError::InvalidChange)?;
                            if let Ok(tail_frames) = chunk_catch_up_batches_for_peer(
                                session_id,
                                anchor.document_id,
                                anchor.scope_id,
                                request_id,
                                &tail_changes,
                                final_state_hash,
                                peer_max_frame_bytes,
                            )? {
                                stored_choice = Some((
                                    stored.generation,
                                    stored.snapshot_blob_hash,
                                    stored.snapshot_bytes,
                                    snap_state_hash,
                                    tail_frames,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    let (generation, blob_hash, snapshot_bytes, snap_state_hash, tail_frames) = match stored_choice
    {
        Some(choice) => choice,
        None => {
            let bytes = anchor
                .room_snapshot
                .snapshot_blob_bytes()
                .map_err(RelayError::InvalidChange)?;
            let blob_hash = collab_snapshot::snapshot_blob_hash_for_bytes(&bytes)
                .map_err(RelayError::InvalidChange)?;
            let snap_state_hash = anchor
                .room_snapshot
                .state_hash()
                .map_err(RelayError::InvalidChange)?;
            let generation = if anchor.room_cursor.is_none() {
                0
            } else {
                anchor.room_generation
            };
            let tail_frames = match chunk_catch_up_batches_for_peer(
                session_id,
                anchor.document_id,
                anchor.scope_id,
                request_id,
                &[],
                snap_state_hash,
                peer_max_frame_bytes,
            )? {
                Ok(frames) => frames,
                Err(actual) => {
                    return Ok(CatchUpOutcome::LimitExceeded {
                        actual,
                        maximum: peer_max_frame_bytes,
                    });
                }
            };
            (generation, blob_hash, bytes, snap_state_hash, tail_frames)
        }
    };

    let start_bytes = WireFrame::snapshot_start(
        session_id,
        anchor.document_id,
        anchor.scope_id,
        request_id,
        generation,
        blob_hash,
        snapshot_bytes.len() as u64,
        snap_state_hash,
    )
    .into_encoded()?;
    if start_bytes.len() > peer_max_frame_bytes {
        return Ok(CatchUpOutcome::LimitExceeded {
            actual: start_bytes.len(),
            maximum: peer_max_frame_bytes,
        });
    }
    let chunk_frames = match split_snapshot_into_chunks(
        session_id,
        anchor.document_id,
        anchor.scope_id,
        request_id,
        &snapshot_bytes,
        peer_max_frame_bytes,
    )? {
        Ok(chunks) => chunks,
        Err(actual) => {
            return Ok(CatchUpOutcome::LimitExceeded {
                actual,
                maximum: peer_max_frame_bytes,
            });
        }
    };
    let mut frames = Vec::with_capacity(1 + chunk_frames.len() + tail_frames.len());
    frames.push(start_bytes);
    frames.extend(chunk_frames);
    frames.extend(tail_frames);
    Ok(CatchUpOutcome::Frames(frames))
}

/// Consuming payload encoder. `ChangeBatch` and `PatchPush` move their
/// outbound buffers into the CBOR tree instead of cloning on fan-out; every
/// other payload delegates to the borrowing encoder so both produce identical bytes.
fn payload_into_cbor(payload: FramePayload) -> WsResult<CborValue> {
    match payload {
        FramePayload::CatchUpBatch(batch) => Ok(CborValue::Array(vec![
            CborValue::Array(batch.changes.into_iter().map(CborValue::Bytes).collect()),
            CborValue::Bool(batch.done),
            batch.state_hash.to_cbor(),
        ])),
        FramePayload::ChangeBatch { changes } => Ok(CborValue::Array(
            changes.into_iter().map(CborValue::Bytes).collect(),
        )),
        FramePayload::SnapshotChunk(chunk) => {
            validate_snapshot_chunk(&chunk)?;
            Ok(CborValue::Array(vec![
                CborValue::Int(chunk.offset as i128),
                CborValue::Bytes(chunk.data),
                CborValue::Bool(chunk.done),
            ]))
        }
        FramePayload::PatchPush(push) => {
            if push.change_ids.is_empty() {
                return Err(WsRelayError::Protocol(
                    "patch-push change_ids must not be empty".into(),
                ));
            }
            Ok(CborValue::Array(vec![
                change_ids_to_cbor(&push.change_ids),
                push.state_hash.to_cbor(),
                CborValue::Bytes(push.patches),
            ]))
        }
        other => payload_to_cbor(&other),
    }
}

fn payload_to_cbor(payload: &FramePayload) -> WsResult<CborValue> {
    Ok(match payload {
        FramePayload::ClientHello(hello) => negotiation::client_hello_to_cbor(hello)?,
        FramePayload::ServerHello(hello) => negotiation::server_hello_to_cbor(hello)?,
        FramePayload::VersionSummary(summary) => {
            validate_version_summary(summary)?;
            let mode = match summary.mode {
                CatchUpMode::Auto => 0i128,
                CatchUpMode::Snapshot => 1i128,
            };
            CborValue::Array(vec![
                CborValue::Int(mode),
                CborValue::Array(
                    summary
                        .actor_max
                        .iter()
                        .map(|(actor_id, seq)| {
                            CborValue::Array(vec![actor_id.to_cbor(), CborValue::Int(*seq as i128)])
                        })
                        .collect(),
                ),
                change_ids_to_cbor(&summary.heads),
            ])
        }
        FramePayload::CatchUpBatch(batch) => CborValue::Array(vec![
            CborValue::Array(
                batch
                    .changes
                    .iter()
                    .map(|change| CborValue::Bytes(change.clone()))
                    .collect(),
            ),
            CborValue::Bool(batch.done),
            batch.state_hash.to_cbor(),
        ]),
        FramePayload::ChangeBatch { changes } => CborValue::Array(
            changes
                .iter()
                .map(|change| CborValue::Bytes(change.clone()))
                .collect(),
        ),
        FramePayload::SnapshotStart(start) => {
            validate_snapshot_start(start)?;
            CborValue::Array(vec![
                CborValue::Int(start.generation as i128),
                start.snapshot_blob_hash.to_cbor(),
                CborValue::Int(start.total_bytes as i128),
                start.state_hash.to_cbor(),
            ])
        }
        FramePayload::SnapshotChunk(chunk) => {
            validate_snapshot_chunk(chunk)?;
            CborValue::Array(vec![
                CborValue::Int(chunk.offset as i128),
                CborValue::Bytes(chunk.data.clone()),
                CborValue::Bool(chunk.done),
            ])
        }
        FramePayload::Ack {
            durable_ids,
            existing_ids,
        } => CborValue::Array(vec![
            change_ids_to_cbor(durable_ids),
            change_ids_to_cbor(existing_ids),
        ]),
        FramePayload::Nack(nack) => negotiation::nack_to_cbor(nack)?,
        FramePayload::PresenceUpdate { sequence, body } => CborValue::Array(vec![
            CborValue::Int(*sequence as i128),
            CborValue::Bytes(body.clone()),
        ]),
        FramePayload::Ping | FramePayload::Pong | FramePayload::Close => CborValue::Null,
        FramePayload::ClientOpen(open) => CborValue::Array(vec![
            CborValue::Int(open.max_frame_bytes as i128),
            CborValue::Bool(open.presence),
        ]),
        FramePayload::ServerOpen(open) => CborValue::Array(vec![
            CborValue::Int(open.max_frame_bytes as i128),
            CborValue::Bool(open.presence),
            open.state_hash.to_cbor(),
            CborValue::Bytes(open.registry_keys.clone()),
        ]),
        FramePayload::CommandRequest(request) => match request {
            CommandRequest::Execute {
                command_bytes,
                undoable,
                undo_group,
            } => CborValue::Array(vec![
                CborValue::Int(0),
                CborValue::Bytes(command_bytes.clone()),
                CborValue::Bool(*undoable),
                undo_group
                    .as_ref()
                    .map(|group| CborValue::Text(group.clone()))
                    .unwrap_or(CborValue::Null),
            ]),
            CommandRequest::Undo => CborValue::Array(vec![CborValue::Int(1)]),
            CommandRequest::Redo => CborValue::Array(vec![CborValue::Int(2)]),
            CommandRequest::CloseUndoGroup => CborValue::Array(vec![CborValue::Int(3)]),
            CommandRequest::ExecuteReapplyPlan {
                plan_bytes,
                undoable,
                undo_group,
            } => CborValue::Array(vec![
                CborValue::Int(4),
                CborValue::Bytes(plan_bytes.clone()),
                CborValue::Bool(*undoable),
                undo_group
                    .as_ref()
                    .map(|group| CborValue::Text(group.clone()))
                    .unwrap_or(CborValue::Null),
            ]),
        },
        FramePayload::CommandResponse(response) => CborValue::Array(vec![
            response
                .change_id
                .map(|id| id.to_cbor())
                .unwrap_or(CborValue::Null),
            response.state_hash.to_cbor(),
            CborValue::Bytes(response.patches.clone()),
            CborValue::Bytes(response.created.clone()),
            CborValue::Bool(response.can_undo),
            CborValue::Bool(response.can_redo),
        ]),
        FramePayload::ReadRequest(request) => match request {
            ReadRequest::Query { query_bytes } => CborValue::Array(vec![
                CborValue::Int(0),
                CborValue::Bytes(query_bytes.clone()),
            ]),
            ReadRequest::RegistryKeys => CborValue::Array(vec![CborValue::Int(1)]),
        },
        FramePayload::ReadResponse(response) => CborValue::Array(vec![
            response.state_hash.to_cbor(),
            CborValue::Bytes(response.view_bytes.clone()),
        ]),
        FramePayload::PatchPush(push) => {
            if push.change_ids.is_empty() {
                return Err(WsRelayError::Protocol(
                    "patch-push change_ids must not be empty".into(),
                ));
            }
            CborValue::Array(vec![
                change_ids_to_cbor(&push.change_ids),
                push.state_hash.to_cbor(),
                CborValue::Bytes(push.patches.clone()),
            ])
        }
        FramePayload::SealRequest(req) => CborValue::Array(vec![
            req.successor_document_id.to_cbor(),
            req.successor_scope_id.to_cbor(),
        ]),
        FramePayload::LineageRequest => CborValue::Null,
        FramePayload::ScopeLineage(lineage) => CborValue::Array(vec![
            match &lineage.predecessor {
                Some(pred) => CborValue::Array(vec![
                    pred.predecessor_document_id.to_cbor(),
                    pred.predecessor_scope_id.to_cbor(),
                    pred.predecessor_state_hash.to_cbor(),
                    CborValue::Array(
                        pred.predecessor_heads
                            .iter()
                            .map(ChangeId::to_cbor)
                            .collect(),
                    ),
                ]),
                None => CborValue::Null,
            },
            match &lineage.seal {
                Some(seal) => CborValue::Array(vec![
                    seal.successor_document_id.to_cbor(),
                    seal.successor_scope_id.to_cbor(),
                    seal.sealed_state_hash.to_cbor(),
                    CborValue::Array(seal.sealed_heads.iter().map(ChangeId::to_cbor).collect()),
                ]),
                None => CborValue::Null,
            },
        ]),
        FramePayload::PlanReapplyRequest(req) => match req {
            PlanReapplyRequest::Changes(items) => CborValue::Array(vec![
                CborValue::Int(0),
                CborValue::Array(items.iter().cloned().map(CborValue::Bytes).collect()),
            ]),
            PlanReapplyRequest::Commands(items) => CborValue::Array(vec![
                CborValue::Int(1),
                CborValue::Array(items.iter().cloned().map(CborValue::Bytes).collect()),
            ]),
        },
        FramePayload::PlanReapplyResponse(resp) => {
            CborValue::Array(vec![CborValue::Bytes(resp.plan_bytes.clone())])
        }
    })
}

fn payload_from_cbor(frame_type: FrameType, value: CborValue) -> WsResult<FramePayload> {
    match frame_type {
        FrameType::ClientHello => Ok(FramePayload::ClientHello(
            negotiation::client_hello_from_cbor(value)?,
        )),
        FrameType::ServerHello => Ok(FramePayload::ServerHello(
            negotiation::server_hello_from_cbor(value)?,
        )),
        FrameType::VersionSummary => {
            let mut items = expect_array(value, 3, "version-summary")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            let mode = match expect_u64(next(), "catch-up-mode")? {
                0 => CatchUpMode::Auto,
                1 => CatchUpMode::Snapshot,
                other => {
                    return Err(WsRelayError::Protocol(format!(
                        "invalid catch-up-mode {other}"
                    )))
                }
            };
            let actor_max = expect_array_any(next(), "actor-max")?
                .into_iter()
                .map(|entry| {
                    let mut pair = expect_array(entry, 2, "actor-maximum")?.into_iter();
                    let actor_id = decode_ws_id(pair.next().expect("length checked"), "actor-id")?;
                    let seq = expect_u64(pair.next().expect("length checked"), "actor-sequence")?;
                    Ok((actor_id, seq))
                })
                .collect::<WsResult<Vec<_>>>()?;
            let heads = change_ids_from_cbor(next())?;
            let summary = VersionSummary {
                mode,
                actor_max,
                heads,
            };
            validate_version_summary(&summary)?;
            Ok(FramePayload::VersionSummary(summary))
        }
        FrameType::CatchUpBatch => {
            let mut items = expect_array(value, 3, "catch-up-batch")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            let changes = expect_array_any(next(), "catch-up-changes")?
                .into_iter()
                .map(|item| expect_bytes(item, "change-bytes").map_err(WsRelayError::from))
                .collect::<WsResult<Vec<_>>>()?;
            let done = expect_bool(next(), "catch-up-done")?;
            let state_hash = decode_ws_id(next(), "state-hash")?;
            Ok(FramePayload::CatchUpBatch(CatchUpBatch {
                changes,
                done,
                state_hash,
            }))
        }
        FrameType::ChangeBatch => Ok(FramePayload::ChangeBatch {
            changes: expect_array_any(value, "change-batch")?
                .into_iter()
                .map(|item| expect_bytes(item, "change-bytes").map_err(WsRelayError::from))
                .collect::<WsResult<Vec<_>>>()?,
        }),
        FrameType::SnapshotStart => {
            let mut items = expect_array(value, 4, "snapshot-start")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            let generation = expect_u64(next(), "snapshot-generation")?;
            let snapshot_blob_hash = decode_ws_id(next(), "snapshot-blob-hash")?;
            let total_bytes = expect_u64(next(), "snapshot-total-bytes")?;
            let state_hash = decode_ws_id(next(), "state-hash")?;
            let start = SnapshotStart {
                generation,
                snapshot_blob_hash,
                total_bytes,
                state_hash,
            };
            validate_snapshot_start(&start)?;
            Ok(FramePayload::SnapshotStart(start))
        }
        FrameType::SnapshotChunk => {
            let mut items = expect_array(value, 3, "snapshot-chunk")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            let offset = expect_u64(next(), "snapshot-chunk-offset")?;
            let data = expect_bytes(next(), "snapshot-chunk-data")?;
            let done = expect_bool(next(), "snapshot-chunk-done")?;
            let chunk = SnapshotChunk { offset, data, done };
            validate_snapshot_chunk(&chunk)?;
            Ok(FramePayload::SnapshotChunk(chunk))
        }
        FrameType::Ack => {
            let items = expect_array(value, 2, "ack")?;
            Ok(FramePayload::Ack {
                durable_ids: change_ids_from_cbor(items[0].clone())?,
                existing_ids: change_ids_from_cbor(items[1].clone())?,
            })
        }
        FrameType::Nack => Ok(FramePayload::Nack(negotiation::nack_from_cbor(value)?)),
        FrameType::PresenceUpdate => {
            let items = expect_array(value, 2, "presence")?;
            Ok(FramePayload::PresenceUpdate {
                sequence: expect_u64(items[0].clone(), "presence-sequence")?,
                body: expect_bytes(items[1].clone(), "presence-body")?,
            })
        }
        FrameType::Ping => {
            expect_null_payload(value, "ping-payload")?;
            Ok(FramePayload::Ping)
        }
        FrameType::Pong => {
            expect_null_payload(value, "pong-payload")?;
            Ok(FramePayload::Pong)
        }
        FrameType::Close => {
            expect_null_payload(value, "close-payload")?;
            Ok(FramePayload::Close)
        }
        FrameType::ClientOpen => {
            let mut items = expect_array(value, 2, "client-open")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            Ok(FramePayload::ClientOpen(ClientOpen {
                max_frame_bytes: expect_u64(next(), "max-frame-bytes")?,
                presence: expect_bool(next(), "presence")?,
            }))
        }
        FrameType::ServerOpen => {
            let mut items = expect_array(value, 4, "server-open")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            Ok(FramePayload::ServerOpen(ServerOpen {
                max_frame_bytes: expect_u64(next(), "max-frame-bytes")?,
                presence: expect_bool(next(), "presence")?,
                state_hash: decode_ws_id(next(), "state-hash")?,
                registry_keys: expect_bytes(next(), "registry-keys")?,
            }))
        }
        FrameType::CommandRequest => {
            let items = expect_array_any(value, "command-request")?;
            if items.is_empty() {
                return Err(WsRelayError::Codec(
                    "command-request requires a discriminator".into(),
                ));
            }
            let len = items.len();
            let mut items = items.into_iter();
            let mut next = || items.next().expect("length checked");
            let kind = expect_u64(next(), "command-request-kind")?;
            let request = match (kind, len) {
                (0, 4) => CommandRequest::Execute {
                    command_bytes: expect_bytes(next(), "command-bytes")?,
                    undoable: expect_bool(next(), "undoable")?,
                    undo_group: match next() {
                        CborValue::Null => None,
                        other => Some(expect_text(other, "undo-group")?),
                    },
                },
                (1, 1) => CommandRequest::Undo,
                (2, 1) => CommandRequest::Redo,
                (3, 1) => CommandRequest::CloseUndoGroup,
                (4, 4) => CommandRequest::ExecuteReapplyPlan {
                    plan_bytes: expect_bytes(next(), "plan-bytes")?,
                    undoable: expect_bool(next(), "undoable")?,
                    undo_group: match next() {
                        CborValue::Null => None,
                        other => Some(expect_text(other, "undo-group")?),
                    },
                },
                _ => {
                    return Err(WsRelayError::Protocol(format!(
                        "invalid command-request discriminator {kind} with length {len}"
                    )))
                }
            };
            Ok(FramePayload::CommandRequest(request))
        }
        FrameType::CommandResponse => {
            let mut items = expect_array(value, 6, "command-response")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            let change_id = match next() {
                CborValue::Null => None,
                other => Some(decode_ws_id(other, "change-id")?),
            };
            let state_hash = decode_ws_id(next(), "state-hash")?;
            let patches = expect_bytes(next(), "patches")?;
            let created = expect_bytes(next(), "created")?;
            let can_undo = expect_bool(next(), "can-undo")?;
            let can_redo = expect_bool(next(), "can-redo")?;
            Ok(FramePayload::CommandResponse(CommandResponse {
                change_id,
                state_hash,
                patches,
                created,
                can_undo,
                can_redo,
            }))
        }
        FrameType::ReadRequest => {
            let items = expect_array_any(value, "read-request")?;
            if items.is_empty() {
                return Err(WsRelayError::Codec(
                    "read-request requires a discriminator".into(),
                ));
            }
            let len = items.len();
            let mut items = items.into_iter();
            let mut next = || items.next().expect("length checked");
            let kind = expect_u64(next(), "read-request-kind")?;
            let request = match (kind, len) {
                (0, 2) => ReadRequest::Query {
                    query_bytes: expect_bytes(next(), "query-bytes")?,
                },
                (1, 1) => ReadRequest::RegistryKeys,
                _ => {
                    return Err(WsRelayError::Protocol(format!(
                        "invalid read-request discriminator {kind} with length {len}"
                    )))
                }
            };
            Ok(FramePayload::ReadRequest(request))
        }
        FrameType::ReadResponse => {
            let mut items = expect_array(value, 2, "read-response")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            Ok(FramePayload::ReadResponse(ReadResponse {
                state_hash: decode_ws_id(next(), "state-hash")?,
                view_bytes: expect_bytes(next(), "view-bytes")?,
            }))
        }
        FrameType::PatchPush => {
            let mut items = expect_array(value, 3, "patch-push")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            let change_ids = change_ids_from_cbor(next())?;
            if change_ids.is_empty() {
                return Err(WsRelayError::Protocol(
                    "patch-push change_ids must not be empty".into(),
                ));
            }
            let state_hash = decode_ws_id(next(), "state-hash")?;
            let patches = expect_bytes(next(), "patches")?;
            Ok(FramePayload::PatchPush(PatchPush {
                change_ids,
                state_hash,
                patches,
            }))
        }
        FrameType::SealRequest => {
            let mut items = expect_array(value, 2, "seal-request")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            Ok(FramePayload::SealRequest(SealRequest {
                successor_document_id: decode_ws_id(next(), "successor-document-id")?,
                successor_scope_id: decode_ws_id(next(), "successor-scope-id")?,
            }))
        }
        FrameType::LineageRequest => {
            expect_null_payload(value, "lineage-request-payload")?;
            Ok(FramePayload::LineageRequest)
        }
        FrameType::ScopeLineage => {
            let mut items = expect_array(value, 2, "scope-lineage")?.into_iter();
            let mut next = || items.next().expect("fixed length checked");
            let predecessor = match next() {
                CborValue::Null => None,
                other => {
                    let mut fields = expect_array(other, 4, "predecessor-link")?.into_iter();
                    let mut fnext = || fields.next().expect("fixed length checked");
                    let predecessor_document_id = decode_ws_id(fnext(), "predecessor-document-id")?;
                    let predecessor_scope_id = decode_ws_id(fnext(), "predecessor-scope-id")?;
                    let predecessor_state_hash = decode_ws_id(fnext(), "predecessor-state-hash")?;
                    let predecessor_heads =
                        sorted_change_id_set_from_cbor(fnext(), "predecessor-heads")?;
                    Some(collab_types::PredecessorLink {
                        predecessor_document_id,
                        predecessor_scope_id,
                        predecessor_state_hash,
                        predecessor_heads,
                    })
                }
            };
            let seal = match next() {
                CborValue::Null => None,
                other => {
                    let mut fields = expect_array(other, 4, "seal-link")?.into_iter();
                    let mut fnext = || fields.next().expect("fixed length checked");
                    let successor_document_id = decode_ws_id(fnext(), "successor-document-id")?;
                    let successor_scope_id = decode_ws_id(fnext(), "successor-scope-id")?;
                    let sealed_state_hash = decode_ws_id(fnext(), "sealed-state-hash")?;
                    let sealed_heads = sorted_change_id_set_from_cbor(fnext(), "sealed-heads")?;
                    Some(collab_types::DocumentSeal {
                        successor_document_id,
                        successor_scope_id,
                        sealed_state_hash,
                        sealed_heads,
                    })
                }
            };
            Ok(FramePayload::ScopeLineage(ScopeLineage {
                predecessor,
                seal,
            }))
        }
        FrameType::PlanReapplyRequest => {
            let items = expect_array_any(value, "plan-reapply-request")?;
            if items.is_empty() {
                return Err(WsRelayError::Codec(
                    "plan-reapply-request requires a discriminator".into(),
                ));
            }
            let len = items.len();
            let mut items = items.into_iter();
            let mut next = || items.next().expect("length checked");
            let kind = expect_u64(next(), "plan-reapply-request-kind")?;
            let req = match (kind, len) {
                (0, 2) => PlanReapplyRequest::Changes(
                    expect_array_any(next(), "plan-reapply-changes")?
                        .into_iter()
                        .map(|item| expect_bytes(item, "change-bytes").map_err(WsRelayError::from))
                        .collect::<WsResult<Vec<_>>>()?,
                ),
                (1, 2) => PlanReapplyRequest::Commands(
                    expect_array_any(next(), "plan-reapply-commands")?
                        .into_iter()
                        .map(|item| expect_bytes(item, "command-bytes").map_err(WsRelayError::from))
                        .collect::<WsResult<Vec<_>>>()?,
                ),
                _ => {
                    return Err(WsRelayError::Protocol(format!(
                        "invalid plan-reapply-request discriminator {kind} with length {len}"
                    )))
                }
            };
            Ok(FramePayload::PlanReapplyRequest(req))
        }
        FrameType::PlanReapplyResponse => {
            let mut items = expect_array(value, 1, "plan-reapply-response")?.into_iter();
            let plan_bytes =
                expect_bytes(items.next().expect("fixed length checked"), "plan-bytes")?;
            Ok(FramePayload::PlanReapplyResponse(PlanReapplyResponse {
                plan_bytes,
            }))
        }
    }
}

fn sorted_change_id_set_from_cbor(
    value: CborValue,
    shape: &'static str,
) -> WsResult<std::collections::BTreeSet<ChangeId>> {
    let ids = expect_array_any(value, shape)?
        .into_iter()
        .map(|item| decode_ws_id::<ChangeId>(item, "change-id"))
        .collect::<WsResult<Vec<_>>>()?;
    if ids
        .windows(2)
        .any(|pair| pair[0].as_bytes() >= pair[1].as_bytes())
    {
        return Err(WsRelayError::Protocol(format!(
            "{shape} must be strictly ascending and unique"
        )));
    }
    Ok(ids.into_iter().collect())
}

fn decode_ws_id<T: CborId>(value: CborValue, shape: &'static str) -> WsResult<T> {
    T::from_cbor_as(value, shape).map_err(|error| match error {
        CollabError::Codec(codec_error) => WsRelayError::Codec(codec_error),
        other => WsRelayError::Protocol(other.to_string()),
    })
}

/// Control frames (Ping/Pong/Close) carry no payload. Rejecting any non-null
/// payload preserves wire non-malleability now that decode no longer re-encodes
/// and compares bytes.
fn expect_null_payload(value: CborValue, shape: &'static str) -> WsResult<()> {
    match value {
        CborValue::Null => Ok(()),
        _ => Err(WsRelayError::Codec(format!("{shape} must be null"))),
    }
}

fn map_fields(value: CborValue) -> WsResult<BTreeMap<String, CborValue>> {
    let CborValue::Map(items) = value else {
        return Err(WsRelayError::Codec("wire frame must be a map".into()));
    };
    let mut out = BTreeMap::new();
    for (key, value) in items {
        let key = expect_text(key, "wire-field")?;
        if out.insert(key, value).is_some() {
            return Err(WsRelayError::Codec("duplicate wire frame field".into()));
        }
    }
    Ok(out)
}

fn take_field(fields: &mut BTreeMap<String, CborValue>, key: &str) -> WsResult<CborValue> {
    fields
        .remove(key)
        .ok_or_else(|| WsRelayError::Codec(format!("missing wire frame field {key}")))
}

fn expect_array_any(value: CborValue, shape: &'static str) -> collab_codec::Result<Vec<CborValue>> {
    match value {
        CborValue::Array(items) => Ok(items),
        _ => Err(collab_codec::CodecError::InvalidShape(shape)),
    }
}

fn expect_bool(value: CborValue, shape: &'static str) -> WsResult<bool> {
    match value {
        CborValue::Bool(value) => Ok(value),
        _ => Err(WsRelayError::Codec(format!("invalid CBOR shape: {shape}"))),
    }
}

fn optional_scope_to_cbor(scope_id: Option<ScopeId>) -> CborValue {
    scope_id.map(|id| id.to_cbor()).unwrap_or(CborValue::Null)
}

fn optional_scope_from_cbor(value: CborValue) -> WsResult<Option<ScopeId>> {
    match value {
        CborValue::Null => Ok(None),
        value => Ok(Some(
            ScopeId::try_from_slice(expect_bytes(value, "scope-id")?.as_slice())
                .map_err(|error| WsRelayError::Protocol(error.to_string()))?,
        )),
    }
}

fn change_ids_to_cbor(ids: &[ChangeId]) -> CborValue {
    CborValue::Array(ids.iter().map(|id| id.to_cbor()).collect())
}

fn change_ids_from_cbor(value: CborValue) -> WsResult<Vec<ChangeId>> {
    expect_array_any(value, "change-ids")?
        .into_iter()
        .map(|value| {
            ChangeId::try_from_slice(expect_bytes(value, "change-id")?.as_slice())
                .map_err(|error| WsRelayError::Protocol(error.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_history::{ChangeBody, ChangeBodyInit};
    use collab_provider::MemoryProvider;
    use collab_relay::{RelayRoom, RelayRoomConfig};
    use collab_runtime::DocumentRuntime;
    use collab_types::{ChangeMetadata, Operation, TransactionId};
    use std::time::Duration;
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::{accept_async, connect_async, MaybeTlsStream};

    type ClientSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

    #[tokio::test]
    async fn websocket_submit_returns_durable_ack_and_fans_out_after_persist() {
        let document_id = document(1);
        let scope_id = scope(1);
        let relay = test_relay(document_id, scope_id).await;
        let (server, url) = serve_two_connections(relay.clone()).await;
        let mut client_a = connect_client(&url, actor(10), document_id, scope_id).await;
        let mut client_b = connect_client(&url, actor(11), document_id, scope_id).await;

        let mut runtime_a = DocumentRuntime::new(document_id, scope_id, actor(100));
        let seed = runtime_a.seed_root_text("hello").unwrap();
        let text_id = root_text_id(&seed);
        let request = WireFrame::change_batch(
            actor(10),
            document_id,
            scope_id,
            1,
            vec![seed.outbound_change.clone()],
        );
        write_frame(&mut client_a, &request).await;

        let ack = read_frame(&mut client_a).await;
        assert_eq!(ack.frame_type, FrameType::Ack);
        let FramePayload::Ack {
            durable_ids,
            existing_ids,
        } = ack.payload
        else {
            panic!("expected Ack payload");
        };
        assert_eq!(durable_ids, vec![seed.change_id]);
        assert!(existing_ids.is_empty());

        let fanout = read_frame(&mut client_b).await;
        assert_eq!(fanout.frame_type, FrameType::ChangeBatch);
        let FramePayload::ChangeBatch { changes } = fanout.payload else {
            panic!("expected ChangeBatch payload");
        };
        assert_eq!(changes, vec![seed.outbound_change.clone()]);
        let mut runtime_b = DocumentRuntime::new(document_id, scope_id, actor(101));
        runtime_b.apply_change(&changes[0]).unwrap();
        assert_eq!(runtime_b.visible_text(text_id), "hello");

        let CborValue::Array(mut unsupported) = decode_canonical(&seed.outbound_change).unwrap()
        else {
            panic!("change body must be an array");
        };
        unsupported[0] = CborValue::Int(i128::from(collab_types::CHANGE_FORMAT_VERSION) + 1);
        let request = WireFrame::change_batch(
            actor(10),
            document_id,
            scope_id,
            2,
            vec![encode(&CborValue::Array(unsupported)).unwrap()],
        );
        write_frame(&mut client_a, &request).await;
        let nack = read_frame(&mut client_a).await;
        let FramePayload::Nack(Nack {
            code, diagnostic, ..
        }) = nack.payload
        else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "UnsupportedArtifactVersion");
        assert_eq!(
            diagnostic,
            format!(
                "artifact=change-body;requested={};supported={}",
                collab_types::CHANGE_FORMAT_VERSION + 1,
                collab_types::CHANGE_FORMAT_VERSION
            )
        );
        server.abort();
    }

    #[tokio::test]
    async fn websocket_semantic_limit_rejection_is_atomic_and_session_survives() {
        let document_id = document(11);
        let scope_id = scope(11);
        let relay = test_relay(document_id, scope_id).await;
        let before_hash = relay.room.read().await.state_hash().unwrap();
        let (server, url) = serve_two_connections(relay.clone()).await;
        let mut client_a = connect_client(&url, actor(110), document_id, scope_id).await;
        let mut client_b = connect_client(&url, actor(111), document_id, scope_id).await;

        let over_limit = ChangeBody::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id: actor(112),
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier; 4097],
        })
        .unwrap()
        .canonical_bytes()
        .unwrap();
        let request =
            WireFrame::change_batch(actor(110), document_id, scope_id, 1, vec![over_limit]);
        write_frame(&mut client_a, &request).await;

        let rejection = read_frame(&mut client_a).await;
        let FramePayload::Nack(Nack {
            code, diagnostic, ..
        }) = rejection.payload
        else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "LimitExceeded");
        assert_eq!(
            diagnostic,
            "limit=max_operations_per_change;actual=4097;maximum=4096"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), client_b.next())
                .await
                .is_err(),
            "rejected changes must not fan out"
        );
        {
            let room = relay.room.read().await;
            assert!(room.runtime().graph().accepted().is_empty());
            assert!(room.runtime().graph().pending().is_empty());
            assert_eq!(room.state_hash().unwrap(), before_hash);
            let page = room
                .provider()
                .load_after_cursor(document_id, scope_id, None, 1)
                .unwrap();
            assert!(page.records.is_empty());
            assert_eq!(page.next_cursor, None);
        }

        write_frame(
            &mut client_a,
            &WireFrame::ping(actor(110), document_id, scope_id),
        )
        .await;
        assert_eq!(read_frame(&mut client_a).await.frame_type, FrameType::Pong);
        server.abort();
    }

    #[tokio::test]
    async fn websocket_presence_is_ephemeral_and_broadcast_to_peers() {
        let document_id = document(2);
        let scope_id = scope(2);
        let relay = test_relay(document_id, scope_id).await;
        let (server, url) = serve_two_connections(relay.clone()).await;
        let mut client_a = connect_client(&url, actor(20), document_id, scope_id).await;
        let mut client_b = connect_client(&url, actor(21), document_id, scope_id).await;

        let presence = WireFrame::presence_update(
            actor(20),
            document_id,
            scope_id,
            7,
            b"cursor:heading:4".to_vec(),
        );
        write_frame(&mut client_a, &presence).await;

        let broadcast = read_frame(&mut client_b).await;
        assert_eq!(broadcast.frame_type, FrameType::PresenceUpdate);
        let FramePayload::PresenceUpdate { sequence, body } = broadcast.payload else {
            panic!("expected PresenceUpdate payload");
        };
        assert_eq!(sequence, 7);
        assert_eq!(body, b"cursor:heading:4");
        assert_eq!(
            relay.presence_for(actor(20)).await.unwrap().body,
            b"cursor:heading:4"
        );
        let stale =
            WireFrame::presence_update(actor(20), document_id, scope_id, 6, b"stale".to_vec());
        write_frame(&mut client_a, &stale).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(100), client_b.next())
                .await
                .is_err()
        );
        let retained = relay.presence_for(actor(20)).await.unwrap();
        assert_eq!(retained.sequence, 7);
        assert_eq!(retained.body, b"cursor:heading:4");
        let mut wrong_scope = WireFrame::presence_update(
            actor(20),
            document_id,
            scope(99),
            8,
            b"wrong-scope".to_vec(),
        );
        wrong_scope.document_id = document(99);
        write_frame(&mut client_a, &wrong_scope).await;
        let rejection = read_frame(&mut client_a).await;
        let FramePayload::Nack(Nack { code, .. }) = rejection.payload else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "DocumentScopeMismatch");
        assert_eq!(relay.presence_for(actor(20)).await.unwrap().sequence, 7);
        assert!(relay
            .room
            .read()
            .await
            .runtime()
            .graph()
            .accepted()
            .is_empty());
        server.abort();
    }

    #[tokio::test]
    async fn initial_hello_rejections_distinguish_scope_from_artifact_versions() {
        let document_id = document(4);
        let scope_id = scope(4);
        let relay = test_relay(document_id, scope_id).await;
        let (server, url) = serve_two_connections(relay).await;

        let (mut wrong_scope, _) = connect_async(&url).await.unwrap();
        write_frame(
            &mut wrong_scope,
            &WireFrame::client_hello(actor(40), document_id, scope(99), 1024, official_registry()),
        )
        .await;
        let rejection = read_frame(&mut wrong_scope).await;
        let FramePayload::Nack(Nack {
            code,
            artifact,
            offered_versions,
            supported_versions,
            ..
        }) = rejection.payload
        else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "InvalidHello");
        assert_eq!(artifact, None);
        assert!(offered_versions.is_empty());
        assert!(supported_versions.is_empty());

        let (mut unsupported, _) = connect_async(&url).await.unwrap();
        let mut hello =
            WireFrame::client_hello(actor(41), document_id, scope_id, 1024, official_registry());
        let FramePayload::ClientHello(ClientHello {
            canonical_state_epochs,
            ..
        }) = &mut hello.payload
        else {
            unreachable!();
        };
        *canonical_state_epochs = vec![1];
        write_frame(&mut unsupported, &hello).await;
        let rejection = read_frame(&mut unsupported).await;
        let FramePayload::Nack(Nack {
            code,
            artifact,
            offered_versions,
            supported_versions,
            ..
        }) = rejection.payload
        else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "UnsupportedArtifactVersion");
        assert_eq!(artifact, Some(ArtifactKind::CanonicalState));
        assert_eq!(offered_versions, vec![1]);
        assert_eq!(
            supported_versions,
            vec![collab_snapshot::CANONICAL_STATE_EPOCH]
        );
        server.abort();
    }

    #[tokio::test]
    async fn full_outbound_queue_drops_durable_slow_consumer_with_structured_terminal() {
        let document_id = document(7);
        let scope_id = scope(7);
        let relay = test_relay(document_id, scope_id)
            .await
            .with_outbound_queue_frames(1);

        // A healthy peer with queue headroom and a stalled peer whose one-slot
        // queue is already full, registered exactly as handle_socket would.
        let (healthy_sender, mut healthy_receiver) =
            SessionSender::channel(8, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (healthy_terminal, _healthy_terminal_receiver) = oneshot::channel::<TerminalSignal>();
        let (stalled_sender, _stalled_receiver) =
            SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (stalled_terminal, mut stalled_terminal_receiver) =
            oneshot::channel::<TerminalSignal>();
        let (no_presence_sender, mut no_presence_receiver) =
            SessionSender::channel(8, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (no_presence_terminal, _no_presence_terminal_receiver) =
            oneshot::channel::<TerminalSignal>();
        stalled_sender.try_send_binary(Arc::new(vec![0u8])).unwrap();
        relay
            .register_session(actor(31), healthy_sender, healthy_terminal, true, false)
            .unwrap();
        let stalled_registration = relay
            .register_session(actor(32), stalled_sender, stalled_terminal, true, false)
            .unwrap();
        relay
            .register_session(
                actor(33),
                no_presence_sender,
                no_presence_terminal,
                false,
                false,
            )
            .unwrap();
        relay.presence.lock().unwrap().insert(
            actor(32),
            RegisteredPresence {
                registration_id: stalled_registration,
                state: PresenceState {
                    session_id: actor(32),
                    sequence: 1,
                    body: b"cursor".to_vec(),
                },
            },
        );

        // Ephemeral broadcast under pressure: the frame is dropped for the
        // stalled peer, the session survives, the healthy peer receives it.
        let presence =
            WireFrame::presence_update(actor(30), document_id, scope_id, 1, b"c".to_vec());
        relay
            .broadcast_except(actor(30), presence, false)
            .await
            .unwrap();
        assert!(relay.sessions.lock().unwrap().contains_key(&actor(32)));
        let healthy_presence = WireFrame::decode(&healthy_receiver.try_recv().unwrap()).unwrap();
        assert_eq!(healthy_presence.frame_type, FrameType::PresenceUpdate);
        assert!(no_presence_receiver.try_recv().is_err());

        // Durable broadcast under pressure: the stalled peer is dropped with
        // a structured SlowConsumer Nack plus Close over the terminal channel
        // and its presence is cleared; the healthy peer still receives the
        // fan-out.
        let fanout = WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ChangeBatch,
            session_id: actor(30),
            document_id,
            scope_id: Some(scope_id),
            request_id: None,
            payload: FramePayload::ChangeBatch {
                changes: vec![b"opaque-change".to_vec()],
            },
            checksum: None,
        };
        relay
            .broadcast_except(actor(30), fanout, true)
            .await
            .unwrap();
        assert!(!relay.sessions.lock().unwrap().contains_key(&actor(32)));
        assert!(relay.sessions.lock().unwrap().contains_key(&actor(31)));
        assert!(relay.presence.lock().unwrap().get(&actor(32)).is_none());
        let signal = stalled_terminal_receiver.try_recv().unwrap();
        let [nack_bytes, close_bytes] = signal.frames.as_slice() else {
            panic!("expected (Nack, Close) terminal frames");
        };
        let nack = WireFrame::decode(nack_bytes).unwrap();
        assert_eq!(nack.frame_type, FrameType::Nack);
        let FramePayload::Nack(Nack { code, .. }) = nack.payload else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "SlowConsumer");
        let close = WireFrame::decode(close_bytes).unwrap();
        assert_eq!(close.frame_type, FrameType::Close);
        assert_eq!(close.payload, FramePayload::Close);
        let healthy_fanout = WireFrame::decode(&healthy_receiver.try_recv().unwrap()).unwrap();
        assert_eq!(healthy_fanout.frame_type, FrameType::ChangeBatch);
    }

    #[tokio::test]
    async fn durable_submit_fans_out_even_when_the_sender_writer_is_gone() {
        // SPEC-007 persist-before-fanout: once a submit is durable, every
        // other session must receive it, whatever happens to the sender's
        // own Ack delivery.
        let document_id = document(12);
        let scope_id = scope(12);
        let relay = test_relay(document_id, scope_id).await;
        let (peer_sender, mut peer_receiver) =
            SessionSender::channel(8, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (peer_terminal, _peer_terminal_receiver) = oneshot::channel::<TerminalSignal>();
        relay
            .register_session(actor(121), peer_sender, peer_terminal, true, false)
            .unwrap();
        let (gone_sender, gone_receiver) =
            SessionSender::channel(8, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (gone_terminal, _gone_terminal_receiver) = oneshot::channel::<TerminalSignal>();
        let registration_id = relay
            .register_session(actor(120), gone_sender.clone(), gone_terminal, true, false)
            .unwrap();
        drop(gone_receiver);

        let mut author = DocumentRuntime::new(document_id, scope_id, actor(122));
        let seed = author.seed_root_text("durable").unwrap();
        let request = WireFrame::change_batch(
            actor(120),
            document_id,
            scope_id,
            1,
            vec![seed.outbound_change.clone()],
        );
        let result = relay
            .room
            .write()
            .await
            .submit_changes(std::slice::from_ref(&seed.outbound_change))
            .unwrap();
        let delivered = relay
            .deliver_submit_result(&gone_sender, actor(120), registration_id, &request, result)
            .await;

        assert!(matches!(delivered, Err(WsRelayError::Transport(_))));
        let fanout = WireFrame::decode(&peer_receiver.try_recv().unwrap()).unwrap();
        let FramePayload::ChangeBatch { changes } = fanout.payload else {
            panic!("expected ChangeBatch payload");
        };
        assert_eq!(changes, vec![seed.outbound_change]);
    }

    #[test]
    fn wire_frame_round_trips_as_canonical_cbor() {
        let frame =
            WireFrame::presence_update(actor(42), document(3), scope(3), 1, b"cursor".to_vec());
        let encoded = frame.encode().unwrap();
        let decoded = WireFrame::decode(&encoded).unwrap();
        assert_eq!(decoded, frame);
        assert_eq!(decoded.encode().unwrap(), encoded);
    }

    #[test]
    fn client_rejects_unoffered_server_tuple() {
        let hello =
            WireFrame::client_hello(actor(42), document(3), scope(3), 1024, official_registry());
        let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
        let mut server = WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ServerHello,
            session_id: actor(42),
            document_id: document(3),
            scope_id: Some(scope(3)),
            request_id: None,
            payload: FramePayload::ServerHello(ServerHello {
                max_frame_bytes: 1024,
                presence: true,
                change_body_version: change_body,
                canonical_state_epoch: canonical_state,
                snapshot_blob_version: snapshot_blob,
                state_hash: KernelStateHash::from_bytes([7; 32]),
                official_registry: official_registry(),
                state_profiles: negotiation::supported_state_profiles(),
            }),
            checksum: None,
        };
        server.validate_server_hello(&hello).unwrap();
        if let FramePayload::ServerHello(ServerHello {
            canonical_state_epoch,
            ..
        }) = &mut server.payload
        {
            *canonical_state_epoch = canonical_state - 1;
        } else {
            unreachable!();
        }
        assert!(server.validate_server_hello(&hello).is_err());

        if let FramePayload::ServerHello(ServerHello {
            canonical_state_epoch,
            ..
        }) = &mut server.payload
        {
            *canonical_state_epoch = canonical_state;
        }
        for mismatch in [
            {
                let mut frame = server.clone();
                frame.session_id = actor(43);
                frame
            },
            {
                let mut frame = server.clone();
                frame.document_id = document(4);
                frame
            },
            {
                let mut frame = server.clone();
                frame.scope_id = Some(scope(4));
                frame
            },
        ] {
            assert!(mismatch.validate_server_hello(&hello).is_err());
        }
    }

    #[test]
    fn nack_rejects_open_or_inconsistent_version_fields() {
        let frame = WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::Nack,
            session_id: actor(42),
            document_id: document(3),
            scope_id: Some(scope(3)),
            request_id: None,
            payload: FramePayload::Nack(Nack {
                code: "Rejected".into(),
                diagnostic: "no".into(),
                artifact: Some(ArtifactKind::CanonicalState),
                offered_versions: vec![1],
                supported_versions: vec![collab_snapshot::CANONICAL_STATE_EPOCH],
                required_state_profiles: Vec::new(),
                required_official_registry: None,
            }),
            checksum: None,
        };
        assert!(frame.encode().is_err());
        let registry = official_registry();
        let profile = "core.dataset.v3".to_owned();
        for (code, profiles, required) in [
            ("Rejected", Vec::new(), Some(registry)),
            ("ComponentRegistryMismatch", Vec::new(), None),
            (
                "ComponentRegistryMismatch",
                vec![profile.clone()],
                Some(registry),
            ),
            ("UnsupportedStateProfile", Vec::new(), None),
            (
                "UnsupportedStateProfile",
                vec![profile.clone()],
                Some(registry),
            ),
            ("Rejected", vec![profile.clone()], None),
        ] {
            let mut nack = frame.clone();
            nack.payload = FramePayload::Nack(Nack {
                required_state_profiles: profiles.clone(),
                required_official_registry: required,
                ..Nack::new(code, "no")
            });
            assert!(nack.encode().is_err(), "{code} {profiles:?} {required:?}");
        }
        let mut mismatch = frame.clone();
        mismatch.payload = FramePayload::Nack(Nack {
            required_official_registry: Some(registry),
            ..Nack::new("ComponentRegistryMismatch", "no")
        });
        assert_eq!(
            WireFrame::decode(&mismatch.encode().unwrap()).unwrap(),
            mismatch
        );
        let mut unsupported = frame.clone();
        unsupported.payload = FramePayload::Nack(Nack {
            required_state_profiles: vec![profile.clone()],
            ..Nack::new("UnsupportedStateProfile", "no")
        });
        assert_eq!(
            WireFrame::decode(&unsupported.encode().unwrap()).unwrap(),
            unsupported
        );
        let mut duplicate =
            WireFrame::client_hello(actor(42), document(3), scope(3), 1024, official_registry());
        let FramePayload::ClientHello(ClientHello {
            canonical_state_epochs,
            ..
        }) = &mut duplicate.payload
        else {
            unreachable!();
        };
        *canonical_state_epochs = vec![
            collab_snapshot::CANONICAL_STATE_EPOCH,
            collab_snapshot::CANONICAL_STATE_EPOCH,
        ];
        assert!(duplicate.encode().is_err());
    }

    #[test]
    fn into_encoded_matches_encode_byte_for_byte() {
        // `into_encoded` specializes only the ChangeBatch payload and
        // delegates every other variant, so both paths must agree exactly.
        // A divergence here would silently change the wire contract on the
        // fan-out path, which is the one that uses the consuming encoder.
        let session = actor(42);
        let document_id = document(3);
        let scope_id = scope(3);
        let frames = vec![
            WireFrame::client_hello(session, document_id, scope_id, 1024, official_registry()),
            WireFrame::ping(session, document_id, scope_id),
            WireFrame::presence_update(session, document_id, scope_id, 7, b"cursor".to_vec()),
            WireFrame::change_batch(session, document_id, scope_id, 9, Vec::new()),
            WireFrame::change_batch(
                session,
                document_id,
                scope_id,
                11,
                vec![b"first-change".to_vec(), b"second-change".to_vec()],
            ),
        ];
        // Cover the remaining payload arms by hand, including the fallible
        // Nack and ServerHello encoders and a frame carrying a checksum.
        let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
        let registry = official_registry();
        let versioned = vec![
            WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::ServerHello,
                session_id: session,
                document_id,
                scope_id: Some(scope_id),
                request_id: None,
                payload: FramePayload::ServerHello(ServerHello {
                    max_frame_bytes: 1024,
                    presence: true,
                    change_body_version: change_body,
                    canonical_state_epoch: canonical_state,
                    snapshot_blob_version: snapshot_blob,
                    state_hash: KernelStateHash::from_bytes([3; 32]),
                    official_registry: registry,
                    state_profiles: negotiation::supported_state_profiles(),
                }),
                checksum: None,
            },
            WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::PresenceUpdate,
                session_id: session,
                document_id,
                scope_id: Some(scope_id),
                request_id: None,
                payload: FramePayload::PresenceUpdate {
                    sequence: 3,
                    body: b"checksummed-cursor".to_vec(),
                },
                checksum: Some(vec![7u8; 32]),
            },
            WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::Nack,
                session_id: session,
                document_id,
                scope_id: Some(scope_id),
                request_id: Some(4),
                payload: FramePayload::Nack(Nack::new("Rejected", "no")),
                checksum: None,
            },
            WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::Ack,
                session_id: session,
                document_id,
                scope_id: Some(scope_id),
                request_id: Some(5),
                payload: FramePayload::Ack {
                    durable_ids: vec![ChangeId::from_bytes([1u8; 32])],
                    existing_ids: vec![ChangeId::from_bytes([2u8; 32])],
                },
                checksum: None,
            },
            WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::Nack,
                session_id: session,
                document_id,
                scope_id: Some(scope_id),
                request_id: Some(6),
                payload: FramePayload::Nack(Nack {
                    artifact: Some(ArtifactKind::ChangeBody),
                    offered_versions: vec![change_body + 1],
                    supported_versions: vec![change_body],
                    ..Nack::new("UnsupportedArtifactVersion", "change body")
                }),
                checksum: None,
            },
            WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::Nack,
                session_id: session,
                document_id,
                scope_id: Some(scope_id),
                request_id: None,
                payload: FramePayload::Nack(Nack {
                    required_official_registry: Some(registry),
                    ..Nack::new("ComponentRegistryMismatch", "registry")
                }),
                checksum: None,
            },
        ];

        for frame in frames.into_iter().chain(versioned) {
            let borrowed = frame.encode().unwrap();
            let moved = frame.clone().into_encoded().unwrap();
            assert_eq!(moved, borrowed);
            // The moved encoding must still decode back to the same frame.
            assert_eq!(WireFrame::decode(&moved).unwrap(), frame);
        }
    }

    #[test]
    fn into_encoded_reproduces_payload_level_encode_errors() {
        // The Nack and hello payloads carry fallible field validation. The
        // consuming encoder delegates them, so both paths must reject the same
        // inconsistent frame rather than the moved path silently emitting it.
        let inconsistent = WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::Nack,
            session_id: actor(42),
            document_id: document(3),
            scope_id: Some(scope(3)),
            request_id: Some(1),
            payload: FramePayload::Nack(Nack {
                // A non-version code must carry no artifact and no version lists.
                artifact: Some(ArtifactKind::ChangeBody),
                offered_versions: vec![collab_types::CHANGE_FORMAT_VERSION + 1],
                supported_versions: vec![collab_types::CHANGE_FORMAT_VERSION],
                ..Nack::new("Rejected", "no")
            }),
            checksum: None,
        };
        assert!(inconsistent.encode().is_err());
        assert!(inconsistent.into_encoded().is_err());
    }

    #[test]
    fn into_encoded_rejects_mismatched_payload_like_encode() {
        // The guard runs before the payload is moved out, so a malformed
        // frame fails identically on both paths.
        let mut frame = WireFrame::ping(actor(42), document(3), scope(3));
        frame.frame_type = FrameType::ChangeBatch;
        assert!(frame.encode().is_err());
        assert!(frame.into_encoded().is_err());
    }

    #[test]
    fn wire_frame_rejects_unsupported_version_structurally() {
        let frame = WireFrame::ping(actor(42), document(3), scope(3));
        let CborValue::Map(mut fields) = decode_canonical(&frame.encode().unwrap()).unwrap() else {
            panic!("wire frame must encode as a map");
        };
        for requested in [WIRE_PROTOCOL_VERSION - 1, WIRE_PROTOCOL_VERSION + 1] {
            let (_, version) = fields
                .iter_mut()
                .find(|(key, _)| key == &CborValue::Text("protocol_version".into()))
                .unwrap();
            *version = CborValue::Int(requested.into());
            let bytes = encode(&CborValue::Map(fields.clone())).unwrap();
            assert!(matches!(
                WireFrame::decode(&bytes),
                Err(WsRelayError::Artifact(
                    CollabError::UnsupportedArtifactVersion {
                        artifact: ArtifactKind::SyncProtocolFrame,
                        requested: actual,
                        supported: &[4],
                    }
                )) if actual == u64::from(requested)
            ));
        }

        let (_, version) = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("protocol_version".into()))
            .unwrap();
        *version = CborValue::Int(u64::MAX as i128);
        let oversized = encode(&CborValue::Map(fields)).unwrap();
        assert!(matches!(
            WireFrame::decode(&oversized),
            Err(WsRelayError::Artifact(
                CollabError::UnsupportedArtifactVersion {
                    artifact: ArtifactKind::SyncProtocolFrame,
                    requested: u64::MAX,
                    supported: &[4],
                }
            ))
        ));

        let mut producer = WireFrame::ping(actor(42), document(3), scope(3));
        producer.protocol_version = 5;
        assert!(matches!(
            producer.encode(),
            Err(WsRelayError::Artifact(
                CollabError::UnsupportedArtifactVersion {
                    artifact: ArtifactKind::SyncProtocolFrame,
                    requested: 5,
                    supported: &[4],
                }
            ))
        ));
    }

    #[test]
    fn wire_frame_encoder_rejects_mismatched_payload() {
        let mut frame = WireFrame::ping(actor(42), document(3), scope(3));
        frame.payload = FramePayload::Close;
        assert!(matches!(frame.encode(), Err(WsRelayError::Protocol(_))));
    }

    #[test]
    fn wire_frame_byte_budget_is_structured_and_exact() {
        let frame = WireFrame::ping(actor(42), document(3), scope(3));
        let bytes = frame.encode().unwrap();
        assert!(WireFrame::decode_with_max_bytes(&bytes, bytes.len()).is_ok());
        assert_eq!(
            WireFrame::decode_with_max_bytes(&bytes, bytes.len() - 1),
            Err(WsRelayError::Artifact(CollabError::LimitExceeded {
                limit: LimitKind::CborInputBytes,
                actual: bytes.len() as u64,
                maximum: (bytes.len() - 1) as u64,
            }))
        );

        let mut deep = vec![0x81; 65];
        deep.push(0xf6);
        assert_eq!(
            WireFrame::decode(&deep),
            Err(WsRelayError::Artifact(CollabError::LimitExceeded {
                limit: LimitKind::CborNestingDepth,
                actual: 65,
                maximum: 64,
            }))
        );
    }

    #[test]
    fn an_actor_fork_is_rejected_terminally() {
        // Two replicas reusing one actor produce different changes at the
        // same actor sequence. Resubmitting the second can never succeed, so
        // its Nack must not be a transient code.
        let document_id = document(13);
        let scope_id = scope(13);
        let mut room = RelayRoom::recover(
            MemoryProvider::default(),
            document_id,
            scope_id,
            actor(130),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let mut first = DocumentRuntime::new(document_id, scope_id, actor(131));
        let mut second = DocumentRuntime::new(document_id, scope_id, actor(131));
        let original = first.seed_root_text("a").unwrap();
        let text_id = root_text_id(&original);
        // The same actor and clock derive the same root text, so the fork edits the same text.
        let fork = second.seed_root_text("z").unwrap();
        assert_eq!(root_text_id(&fork), text_id);
        room.submit_changes(&[original.outbound_change]).unwrap();
        let error = room.submit_changes(&[fork.outbound_change]).unwrap_err();
        let (code, _) = relay_error_nack(&error);
        assert_eq!(code, "Rejected", "{error:?}");
    }

    #[test]
    fn retryable_relay_failures_have_distinct_sanitized_nack_codes() {
        // A client can only keep and resubmit a batch if the relay says the
        // rejection is transient; a generic `Rejected` with internal Debug
        // text makes missing dependencies and provider outages
        // indistinguishable from semantic rejections.
        let missing = ChangeId::from_bytes([7; 32]);
        assert_eq!(
            relay_error_nack(&RelayError::PendingDependencies {
                change_ids: vec![missing],
            }),
            (
                "PendingDependencies",
                format!("unresolved={}", missing.to_hex())
            )
        );
        for provider_error in [
            ProviderError::Io("disk unplugged at /var/data".into()),
            ProviderError::Database("connection reset by 10.0.0.3".into()),
            ProviderError::LockPoisoned,
            ProviderError::CorruptStore("bad line 4".into()),
        ] {
            assert_eq!(
                relay_error_nack(&RelayError::Provider(provider_error)),
                (
                    "ProviderUnavailable",
                    "the relay could not persist the batch".to_owned()
                )
            );
        }
        let (code, _) = relay_error_nack(&RelayError::SemanticRejected {
            change_id: missing,
            error: CollabError::InvalidRange,
        });
        assert_eq!(code, "Rejected");
    }

    #[test]
    fn unsupported_change_version_has_deterministic_nack_mapping() {
        let error = RelayError::InvalidChange(CollabError::UnsupportedArtifactVersion {
            artifact: ArtifactKind::ChangeBody,
            requested: 3,
            supported: &[2],
        });
        assert_eq!(
            relay_error_nack(&error),
            (
                "UnsupportedArtifactVersion",
                "artifact=change-body;requested=3;supported=2".into(),
            )
        );
    }

    #[test]
    fn limit_exceeded_has_deterministic_nack_mapping() {
        let error = RelayError::InvalidChange(CollabError::LimitExceeded {
            limit: LimitKind::ChangeBytes,
            actual: 1_048_577,
            maximum: 1_048_576,
        });
        assert_eq!(
            relay_error_nack(&error),
            (
                "LimitExceeded",
                "limit=max_change_bytes;actual=1048577;maximum=1048576".into(),
            )
        );
    }

    #[tokio::test]
    async fn duplicate_live_session_keeps_original_owner_registered() {
        let relay = test_relay(document(8), scope(8)).await;
        let (original_sender, mut original_receiver) =
            SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (original_terminal, _original_terminal_receiver) = oneshot::channel();
        relay
            .register_session(actor(80), original_sender, original_terminal, true, false)
            .unwrap();

        let (duplicate_sender, mut duplicate_receiver) =
            SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (duplicate_terminal, _duplicate_terminal_receiver) = oneshot::channel();
        assert!(matches!(
            relay.register_session(actor(80), duplicate_sender, duplicate_terminal, true, false,),
            Err(WsRelayError::Protocol(_))
        ));

        relay
            .sessions
            .lock()
            .unwrap()
            .get(&actor(80))
            .unwrap()
            .sender
            .try_send_binary(Arc::new(vec![7]))
            .unwrap();
        assert_eq!(*original_receiver.try_recv().unwrap(), vec![7]);
        assert!(duplicate_receiver.try_recv().is_err());
    }

    #[tokio::test]
    async fn malformed_frame_cleanup_allows_same_session_to_reconnect() {
        let document_id = document(9);
        let scope_id = scope(9);
        let relay = test_relay(document_id, scope_id).await;
        let (server, url) = serve_two_connections(relay.clone()).await;
        let mut first = connect_client(&url, actor(90), document_id, scope_id).await;

        first.send(Message::Text("not-cbor".into())).await.unwrap();
        for _ in 0..100 {
            if !relay.sessions.lock().unwrap().contains_key(&actor(90)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(!relay.sessions.lock().unwrap().contains_key(&actor(90)));

        let _replacement = connect_client(&url, actor(90), document_id, scope_id).await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn stale_cleanup_cannot_remove_replacement_session_or_presence() {
        let relay = test_relay(document(10), scope(10)).await;
        let (old_sender, _old_receiver) =
            SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (old_terminal, _old_terminal_receiver) = oneshot::channel();
        let old_registration = relay
            .register_session(actor(100), old_sender, old_terminal, true, false)
            .unwrap();
        assert!(relay
            .remove_session_if_owner(actor(100), old_registration)
            .is_some());

        let (new_sender, _new_receiver) =
            SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        let (new_terminal, _new_terminal_receiver) = oneshot::channel();
        let new_registration = relay
            .register_session(actor(100), new_sender, new_terminal, true, false)
            .unwrap();
        relay.presence.lock().unwrap().insert(
            actor(100),
            RegisteredPresence {
                registration_id: new_registration,
                state: PresenceState {
                    session_id: actor(100),
                    sequence: 1,
                    body: b"new".to_vec(),
                },
            },
        );

        assert!(relay
            .remove_session_if_owner(actor(100), old_registration)
            .is_none());
        relay.remove_presence_if_owner(actor(100), old_registration);
        {
            let sessions = relay.sessions.lock().unwrap();
            assert_eq!(
                sessions.get(&actor(100)).unwrap().registration_id,
                new_registration
            );
        }
        assert_eq!(relay.presence_for(actor(100)).await.unwrap().body, b"new");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn multi_thread_concurrent_submissions_from_many_sessions_converge() {
        let document_id = document(60);
        let scope_id = scope(60);
        let relay = test_relay(document_id, scope_id).await;
        let (server, url) = serve_connections(relay.clone(), 4).await;

        // Four independent authors, one valid change each, submitted
        // concurrently from four sessions racing on the multi-thread runtime.
        let mut handles = Vec::new();
        for index in 0..4u8 {
            let url = url.clone();
            handles.push(tokio::spawn(async move {
                let session = actor(160 + index);
                let mut client = connect_client(&url, session, document_id, scope_id).await;
                let mut author = DocumentRuntime::new(document_id, scope_id, actor(170 + index));
                let seed = author.seed_root_text("concurrent").unwrap();
                let request = WireFrame::change_batch(
                    session,
                    document_id,
                    scope_id,
                    1,
                    vec![seed.outbound_change.clone()],
                );
                write_frame(&mut client, &request).await;
                // The session may receive peer fan-out before its own ack;
                // scan until the ack arrives (bounded so a regression fails
                // instead of hanging the test binary).
                tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        let frame = read_frame(&mut client).await;
                        if frame.frame_type == FrameType::Ack {
                            let FramePayload::Ack { durable_ids, .. } = frame.payload else {
                                panic!("expected Ack payload");
                            };
                            assert_eq!(durable_ids, vec![seed.change_id]);
                            break;
                        }
                        assert_eq!(frame.frame_type, FrameType::ChangeBatch);
                    }
                })
                .await
                .expect("submission ack must arrive");
                seed.outbound_change
            }));
        }
        let mut submitted = Vec::new();
        for handle in handles {
            submitted.push(handle.await.unwrap());
        }

        // The room must converge with a reference replica that applied the
        // same four changes; order independence makes the hash deterministic.
        let mut reference = DocumentRuntime::new(document_id, scope_id, actor(180));
        for change in &submitted {
            reference.apply_change_silent_deferred_hash(change).unwrap();
        }
        let room = relay.room.read().await;
        assert_eq!(room.runtime().graph().accepted().len(), 4);
        assert_eq!(room.state_hash().unwrap(), reference.state_hash().unwrap());
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn multi_thread_presence_races_submissions_without_deadlock() {
        let document_id = document(61);
        let scope_id = scope(61);
        let relay = test_relay(document_id, scope_id).await;
        let (server, url) = serve_connections(relay.clone(), 2).await;
        let submitter = actor(190);
        let presence_peer = actor(191);
        // Both handshakes complete before the race starts, so the fan-out
        // target is registered; the race is presence traffic against a
        // concurrent submission on the multi-thread runtime.
        let mut client_a = connect_client(&url, submitter, document_id, scope_id).await;
        let mut client_b = connect_client(&url, presence_peer, document_id, scope_id).await;
        let presence_task = tokio::spawn(async move {
            for sequence in 1..=16u64 {
                let update = WireFrame::presence_update(
                    presence_peer,
                    document_id,
                    scope_id,
                    sequence,
                    format!("cursor-{sequence}").into_bytes(),
                );
                write_frame(&mut client_b, &update).await;
            }
            client_b
        });

        let mut author = DocumentRuntime::new(document_id, scope_id, actor(192));
        let seed = author.seed_root_text("raced").unwrap();
        let request = WireFrame::change_batch(
            submitter,
            document_id,
            scope_id,
            1,
            vec![seed.outbound_change.clone()],
        );
        write_frame(&mut client_a, &request).await;
        // The submitter may interleave presence broadcasts with its ack.
        let ack = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let frame = read_frame(&mut client_a).await;
                if frame.frame_type == FrameType::Ack {
                    return frame;
                }
                assert_eq!(frame.frame_type, FrameType::PresenceUpdate);
            }
        })
        .await
        .expect("submission must not deadlock against presence updates");
        let FramePayload::Ack { durable_ids, .. } = ack.payload else {
            panic!("expected Ack payload");
        };
        assert_eq!(durable_ids, vec![seed.change_id]);
        let mut client_b = presence_task.await.unwrap();
        // The presence peer receives the durable fan-out.
        let fanout = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let frame = read_frame(&mut client_b).await;
                if frame.frame_type == FrameType::ChangeBatch {
                    return frame;
                }
            }
        })
        .await
        .expect("fan-out must reach the presence peer");
        let FramePayload::ChangeBatch { changes } = fanout.payload else {
            panic!("expected ChangeBatch payload");
        };
        assert_eq!(changes, vec![seed.outbound_change.clone()]);
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn multi_thread_slow_consumer_is_dropped_while_submission_succeeds() {
        let document_id = document(62);
        let scope_id = scope(62);
        let relay = test_relay(document_id, scope_id)
            .await
            .with_outbound_queue_frames(1);
        let (server, url) = serve_connections(relay.clone(), 1).await;

        // A synthetic slow consumer with a full one-slot queue.
        let (slow_sender, _slow_receiver_kept_full) =
            SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
        slow_sender
            .try_send_binary(Arc::new(vec![0u8]))
            .expect("prefill the slow consumer queue");
        let (terminal_sender, terminal_receiver) = oneshot::channel();
        relay
            .register_session(actor(220), slow_sender, terminal_sender, true, false)
            .unwrap();

        let submitter = actor(221);
        let mut client = connect_client(&url, submitter, document_id, scope_id).await;
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(222));
        let seed = author.seed_root_text("durable-under-pressure").unwrap();
        let request = WireFrame::change_batch(
            submitter,
            document_id,
            scope_id,
            1,
            vec![seed.outbound_change.clone()],
        );
        write_frame(&mut client, &request).await;
        let ack = read_frame(&mut client).await;
        assert_eq!(ack.frame_type, FrameType::Ack);

        // The slow consumer receives the structured terminal pair and is
        // deregistered; the submitting session survives.
        let signal = tokio::time::timeout(Duration::from_secs(5), terminal_receiver)
            .await
            .expect("slow consumer must be dropped promptly")
            .expect("terminal frames must arrive");
        let [nack_bytes, close_bytes] = signal.frames.as_slice() else {
            panic!("expected (Nack, Close) terminal frames");
        };
        let nack = WireFrame::decode(nack_bytes).unwrap();
        let FramePayload::Nack(Nack { code, .. }) = nack.payload else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "SlowConsumer");
        assert_eq!(
            WireFrame::decode(close_bytes).unwrap().frame_type,
            FrameType::Close
        );
        assert!(relay.sessions.lock().unwrap().get(&actor(220)).is_none());
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn blocking_permit_exhaustion_rejects_with_typed_nack_and_recovers() {
        let document_id = document(63);
        let scope_id = scope(63);
        let shared = Arc::new(Semaphore::new(1));
        let relay = test_relay(document_id, scope_id)
            .await
            .with_blocking_permit_semaphore(shared.clone());
        let (server, url) = serve_connections(relay.clone(), 1).await;
        let session = actor(230);
        let mut client = connect_client(&url, session, document_id, scope_id).await;

        let mut author = DocumentRuntime::new(document_id, scope_id, actor(231));
        let seed = author.seed_root_text("permit").unwrap();

        // Hold the only permit: the submission must be rejected with the
        // typed capacity Nack without touching the room.
        let held = shared.clone().try_acquire_owned().unwrap();
        let before_hash = relay.room.read().await.state_hash().unwrap();
        let request = WireFrame::change_batch(
            session,
            document_id,
            scope_id,
            1,
            vec![seed.outbound_change.clone()],
        );
        write_frame(&mut client, &request).await;
        let rejection = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut client))
            .await
            .expect("typed capacity rejection must arrive");
        let FramePayload::Nack(Nack {
            code,
            artifact,
            offered_versions,
            supported_versions,
            ..
        }) = rejection.payload
        else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "BlockingCapacityExhausted");
        assert!(artifact.is_none());
        assert!(offered_versions.is_empty());
        assert!(supported_versions.is_empty());
        assert_eq!(relay.room.read().await.state_hash().unwrap(), before_hash);

        // Releasing the permit restores service on the same session.
        drop(held);
        let request = WireFrame::change_batch(
            session,
            document_id,
            scope_id,
            2,
            vec![seed.outbound_change.clone()],
        );
        write_frame(&mut client, &request).await;
        let ack = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut client))
            .await
            .expect("post-release ack must arrive");
        assert_eq!(ack.frame_type, FrameType::Ack);
        let FramePayload::Ack { durable_ids, .. } = ack.payload else {
            panic!("expected Ack payload");
        };
        assert_eq!(durable_ids, vec![seed.change_id]);
        server.abort();
    }

    #[tokio::test]
    async fn websocket_budget_refusal_is_a_terminal_limit_exceeded_and_session_survives() {
        // RM4.6 P4 (rule B-3, ADR-0022 decision 8.5): a batch that would push the room past a budget
        // is refused with the terminal Nack `LimitExceeded` whose diagnostic names the budget. The
        // room, the provider, and the other sessions are untouched, and the session stays usable.
        let document_id = document(15);
        let scope_id = scope(15);
        // The remote author holds the hard budgets, so it authors the three components.
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(150));
        let mut datasets = Vec::new();
        for _ in 0..3 {
            let create = collab_runtime::sugar::create_dataset_command(
                &author,
                &[collab_types::DatasetField {
                    field_id: "score".into(),
                    field_type: collab_types::DatasetFieldType::Int,
                }],
            )
            .unwrap();
            datasets.push(
                author
                    .transact_deferred_hash(collab_types::TransactionMetadata::default(), &[create])
                    .unwrap(),
            );
        }
        let mut other = DocumentRuntime::new(document_id, scope_id, actor(151));
        let small = other.seed_root_text("ok").unwrap();

        let _lowered = collab_snapshot::kernel::budget_override(collab_snapshot::kernel::Budgets {
            live_components: 2,
            ..collab_snapshot::kernel::Budgets::HARD
        });
        let relay = test_relay(document_id, scope_id).await;
        let (server, url) = serve_two_connections(relay.clone()).await;
        let mut client_a = connect_client(&url, actor(152), document_id, scope_id).await;
        let mut client_b = connect_client(&url, actor(153), document_id, scope_id).await;

        let request = WireFrame::change_batch(
            actor(152),
            document_id,
            scope_id,
            1,
            vec![
                datasets[0].outbound_change.clone(),
                datasets[1].outbound_change.clone(),
            ],
        );
        write_frame(&mut client_a, &request).await;
        assert_eq!(read_frame(&mut client_a).await.frame_type, FrameType::Ack);
        assert_eq!(
            read_frame(&mut client_b).await.frame_type,
            FrameType::ChangeBatch
        );

        let (before_hash, before_cursor) = {
            let room = relay.room.read().await;
            (room.state_hash().unwrap(), room.recovered_cursor())
        };
        let request = WireFrame::change_batch(
            actor(152),
            document_id,
            scope_id,
            2,
            vec![datasets[2].outbound_change.clone()],
        );
        write_frame(&mut client_a, &request).await;
        let rejection = read_frame(&mut client_a).await;
        let FramePayload::Nack(Nack {
            code, diagnostic, ..
        }) = rejection.payload
        else {
            panic!("expected Nack payload");
        };
        assert_eq!(code, "LimitExceeded");
        assert_eq!(diagnostic, "limit=live-components;actual=3;maximum=2");
        assert!(
            ![
                "PendingDependencies",
                "ProviderUnavailable",
                "AllocationFailed",
                "BlockingCapacityExhausted"
            ]
            .contains(&code.as_str()),
            "a budget refusal is not a transient code, so the client must not resubmit"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), client_b.next())
                .await
                .is_err(),
            "a refused batch must not fan out"
        );
        {
            let room = relay.room.read().await;
            assert_eq!(room.state_hash().unwrap(), before_hash);
            assert_eq!(room.recovered_cursor(), before_cursor);
        }

        // The session is usable: a ping is answered, and a change within the budget is accepted.
        write_frame(
            &mut client_a,
            &WireFrame::ping(actor(152), document_id, scope_id),
        )
        .await;
        assert_eq!(read_frame(&mut client_a).await.frame_type, FrameType::Pong);
        let request = WireFrame::change_batch(
            actor(152),
            document_id,
            scope_id,
            3,
            vec![small.outbound_change.clone()],
        );
        write_frame(&mut client_a, &request).await;
        let ack = read_frame(&mut client_a).await;
        let FramePayload::Ack { durable_ids, .. } = ack.payload else {
            panic!("expected Ack payload");
        };
        assert_eq!(durable_ids, vec![small.change_id]);
        server.abort();
    }

    #[test]
    fn a_policy_refusal_names_its_policy_and_a_budget_refusal_is_a_limit() {
        // Rule B-3 and the R-e policy: both are terminal (neither code is in the transient set).
        let budget = RelayError::BudgetExceeded {
            error: CollabError::limit_exceeded(LimitKind::SnapshotValues, 1_048_577, 1_048_576),
        };
        assert_eq!(
            relay_error_nack(&budget),
            (
                "LimitExceeded",
                "limit=snapshot-values;actual=1048577;maximum=1048576".to_owned()
            )
        );
        for (kind, name) in [
            (LimitKind::LiveComponents, "live-components"),
            (LimitKind::TombstonedComponents, "tombstoned-components"),
            (LimitKind::ComponentDefinitions, "component-definitions"),
            (LimitKind::SnapshotBytes, "max_snapshot_bytes"),
        ] {
            let (code, diagnostic) = relay_error_nack(&RelayError::BudgetExceeded {
                error: CollabError::limit_exceeded(kind, 5, 4),
            });
            assert_eq!(code, "LimitExceeded");
            assert_eq!(diagnostic, format!("limit={name};actual=5;maximum=4"));
        }
        assert_eq!(
            relay_error_nack(&RelayError::PolicyRefused {
                code: "DefinitionKeyConflict",
                detail: "the batch appends a definition whose key another definition holds"
                    .to_owned(),
            }),
            (
                "DefinitionKeyConflict",
                "the batch appends a definition whose key another definition holds".to_owned()
            )
        );
    }

    async fn test_relay(
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> WebSocketRelay<MemoryProvider> {
        let room = RelayRoom::recover(
            MemoryProvider::default(),
            document_id,
            scope_id,
            actor(250),
            RelayRoomConfig::default(),
        )
        .unwrap();
        WebSocketRelay::new(room)
    }

    async fn serve_two_connections(
        relay: WebSocketRelay<MemoryProvider>,
    ) -> (tokio::task::JoinHandle<()>, String) {
        serve_connections(relay, 2).await
    }

    async fn serve_connections(
        relay: WebSocketRelay<MemoryProvider>,
        connections: usize,
    ) -> (tokio::task::JoinHandle<()>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..connections {
                let (stream, _) = listener.accept().await.unwrap();
                let ws = accept_async(stream).await.unwrap();
                let relay = relay.clone();
                tokio::spawn(async move {
                    // Test clients may drop their sockets abruptly after
                    // their assertions; transport errors here are expected.
                    let _ = relay.handle_socket(ws).await;
                });
            }
        });
        (server, format!("ws://{addr}"))
    }

    async fn connect_client(
        url: &str,
        session_id: ActorId,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ClientSocket {
        let (mut socket, _) = connect_async(url).await.unwrap();
        let mut client_hello = WireFrame::client_hello(
            session_id,
            document_id,
            scope_id,
            1024 * 1024,
            official_registry(),
        );
        client_hello.request_id = Some(1);
        write_frame(&mut socket, &client_hello).await;
        let hello = read_frame(&mut socket).await;
        assert_eq!(hello.frame_type, FrameType::ServerHello);
        hello.validate_server_hello(&client_hello).unwrap();
        socket
    }

    async fn write_frame(socket: &mut ClientSocket, frame: &WireFrame) {
        socket
            .send(Message::Binary(frame.encode().unwrap()))
            .await
            .unwrap();
    }

    async fn read_frame(socket: &mut ClientSocket) -> WireFrame {
        loop {
            let message = socket.next().await.unwrap().unwrap();
            if let Message::Binary(bytes) = message {
                return WireFrame::decode(&bytes).unwrap();
            }
        }
    }

    /// The root text that a commit created (ADR-0022 decision 2.3, RT1): a host reads the identity
    /// that the operation 36 derived and never chooses one.
    fn root_text_id(result: &collab_runtime::CommitResult) -> collab_types::TextId {
        match result.created.as_slice() {
            [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
            other => panic!("a root text creation reports exactly one root text, got {other:?}"),
        }
    }

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn document(byte: u8) -> DocumentId {
        DocumentId::from_bytes([byte; 16])
    }

    fn scope(byte: u8) -> ScopeId {
        ScopeId::from_bytes([byte; 16])
    }

    fn official_registry() -> ComponentRegistryIdentity {
        ComponentRegistryIdentity {
            hash: collab_types::ComponentRegistryHash::from_bytes(
                collab_snapshot::kernel::official_registry_sha256(),
            ),
        }
    }

    #[tokio::test]
    async fn relay_sync_persists_snapshot_and_recovers_the_same_state() {
        let document_id = document(71);
        let scope_id = scope(71);
        let provider = MemoryProvider::default();
        let room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(70),
            RelayRoomConfig {
                snapshot_every_changes: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(room.component_registry_identity(), official_registry());
        let relay = WebSocketRelay::new(room);
        let (server, url) = serve_two_connections(relay.clone()).await;
        let mut sender = connect_client(&url, actor(71), document_id, scope_id).await;
        let mut peer = connect_client(&url, actor(72), document_id, scope_id).await;
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(73));
        let change = author.seed_root_text("kernel").unwrap();
        let text_id = root_text_id(&change);
        write_frame(
            &mut sender,
            &WireFrame::change_batch(
                actor(71),
                document_id,
                scope_id,
                1,
                vec![change.outbound_change],
            ),
        )
        .await;
        let ack = read_frame(&mut sender).await;
        assert_eq!(
            (ack.protocol_version, ack.frame_type),
            (WIRE_PROTOCOL_VERSION, FrameType::Ack)
        );
        let fanout = read_frame(&mut peer).await;
        assert_eq!(fanout.protocol_version, WIRE_PROTOCOL_VERSION);
        let FramePayload::ChangeBatch { changes } = fanout.payload else {
            panic!("expected ChangeBatch payload");
        };
        let mut replica = DocumentRuntime::new(document_id, scope_id, actor(74));
        for bytes in changes {
            replica.apply_change_deferred_hash(&bytes).unwrap();
        }
        assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
        for _ in 0..200 {
            if relay.room.read().await.snapshot_generation() >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(relay.room.read().await.snapshot_generation(), 1);
        let snapshot = provider
            .read_latest_snapshot(document_id, scope_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                snapshot.snapshot_format_version,
                snapshot.canonical_state_epoch
            ),
            (
                collab_snapshot::SNAPSHOT_FORMAT_VERSION,
                collab_snapshot::CANONICAL_STATE_EPOCH
            )
        );
        let recovered = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(75),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(
            recovered.state_hash().unwrap(),
            author.state_hash().unwrap()
        );
        let change = author
            .transact(
                collab_types::TransactionMetadata::default(),
                &[collab_types::Command::InsertText {
                    text_id,
                    scalar_index: 6,
                    text: "!".into(),
                }],
            )
            .unwrap();
        write_frame(
            &mut sender,
            &WireFrame::change_batch(
                actor(71),
                document_id,
                scope_id,
                2,
                vec![change.outbound_change],
            ),
        )
        .await;
        assert_eq!(read_frame(&mut sender).await.frame_type, FrameType::Ack);
        assert_eq!(
            read_frame(&mut peer).await.frame_type,
            FrameType::ChangeBatch
        );
        assert_eq!(
            relay.room.read().await.state_hash().unwrap(),
            author.state_hash().unwrap()
        );
        server.abort();
    }

    #[tokio::test]
    async fn registry_mismatch_is_typed_before_session_join() {
        let document_id = document(81);
        let scope_id = scope(81);
        let room = RelayRoom::recover(
            MemoryProvider::default(),
            document_id,
            scope_id,
            actor(80),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let required = room.component_registry_identity();
        let relay = WebSocketRelay::new(room);
        let (server, url) = serve_two_connections(relay.clone()).await;
        for offered in [
            ComponentRegistryIdentity {
                hash: collab_types::ComponentRegistryHash::from_bytes([1; 32]),
            },
            ComponentRegistryIdentity {
                hash: collab_types::ComponentRegistryHash::from_bytes([0; 32]),
            },
        ] {
            let (mut socket, _) = connect_async(&url).await.unwrap();
            write_frame(
                &mut socket,
                &WireFrame::client_hello(actor(81), document_id, scope_id, 1024, offered),
            )
            .await;
            let rejected = read_frame(&mut socket).await;
            let FramePayload::Nack(nack) = rejected.payload else {
                panic!("expected Nack payload");
            };
            assert_eq!(nack.code, "ComponentRegistryMismatch");
            assert_eq!(nack.required_official_registry, Some(required));
            assert!(nack.required_state_profiles.is_empty());
            assert_eq!(read_frame(&mut socket).await.frame_type, FrameType::Close);
            assert!(relay.sessions.lock().unwrap().is_empty());
        }
        server.abort();
    }

    #[tokio::test]
    async fn unsupported_state_profile_is_typed_before_session_join() {
        // Rule H3: the room uses core.dataset.v3 (official definitions always do), so a
        // client that does not execute it is refused before the session joins.
        let document_id = document(82);
        let scope_id = scope(82);
        let room = RelayRoom::recover(
            MemoryProvider::default(),
            document_id,
            scope_id,
            actor(82),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let relay = WebSocketRelay::new(room);
        let (server, url) = serve_two_connections(relay.clone()).await;
        let mut hello =
            WireFrame::client_hello(actor(82), document_id, scope_id, 1024, official_registry());
        let FramePayload::ClientHello(value) = &mut hello.payload else {
            unreachable!();
        };
        value
            .state_profiles
            .retain(|profile| profile != "core.dataset.v3");
        let (mut socket, _) = connect_async(&url).await.unwrap();
        write_frame(&mut socket, &hello).await;
        let rejected = read_frame(&mut socket).await;
        let FramePayload::Nack(nack) = rejected.payload else {
            panic!("expected Nack payload");
        };
        assert_eq!(nack.code, "UnsupportedStateProfile");
        assert_eq!(nack.required_state_profiles, ["core.dataset.v3"]);
        assert_eq!(nack.required_official_registry, None);
        assert_eq!(read_frame(&mut socket).await.frame_type, FrameType::Close);
        assert!(relay.sessions.lock().unwrap().is_empty());
        server.abort();
    }

    #[test]
    fn state_profile_identifiers_follow_the_identifier_grammar_at_the_wire() {
        // ADR-0022 decision 6 and the RM4.4 run 7 planner ruling: the wire admits every
        // identifier of the type-id grammar. The closed set of executed profiles is enforced
        // at admission (rule R-f step 2), so a grammar-valid profile this build does not run
        // still decodes and round-trips.
        let registry = official_registry();
        let open = "core.generic.v1".to_owned();
        let mut hello = WireFrame::client_hello(actor(95), document(95), scope(95), 1024, registry);
        let FramePayload::ClientHello(offered) = &mut hello.payload else {
            unreachable!();
        };
        offered.state_profiles = vec!["core.dataset.v2".to_owned(), open.clone()];
        offered.state_profiles.sort();
        assert_eq!(WireFrame::decode(&hello.encode().unwrap()).unwrap(), hello);

        let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
        let server = WireFrame {
            protocol_version: WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::ServerHello,
            session_id: actor(95),
            document_id: document(95),
            scope_id: Some(scope(95)),
            request_id: None,
            payload: FramePayload::ServerHello(ServerHello {
                max_frame_bytes: 1024,
                presence: true,
                change_body_version: change_body,
                canonical_state_epoch: canonical_state,
                snapshot_blob_version: snapshot_blob,
                state_hash: KernelStateHash::default(),
                official_registry: registry,
                state_profiles: vec![open.clone()],
            }),
            checksum: None,
        };
        assert_eq!(
            WireFrame::decode(&server.encode().unwrap()).unwrap(),
            server
        );

        let mut unsupported = hello.clone();
        unsupported.frame_type = FrameType::Nack;
        unsupported.payload = FramePayload::Nack(Nack {
            required_state_profiles: vec![open.clone()],
            ..Nack::new("UnsupportedStateProfile", "no")
        });
        assert_eq!(
            WireFrame::decode(&unsupported.encode().unwrap()).unwrap(),
            unsupported
        );

        // Identifiers outside the grammar are refused by the encoder and by the decoder.
        let valid = match negotiation::client_hello_to_cbor(match &hello.payload {
            FramePayload::ClientHello(value) => value,
            _ => unreachable!(),
        })
        .unwrap()
        {
            CborValue::Array(items) => items,
            _ => unreachable!(),
        };
        for refused in [
            "Core.Generic.v1".to_owned(),
            "core".to_owned(),
            "core..v1".to_owned(),
            format!("core.{}", "a".repeat(124)),
        ] {
            let mut bad = hello.clone();
            let FramePayload::ClientHello(value) = &mut bad.payload else {
                unreachable!();
            };
            value.state_profiles = vec![refused.clone()];
            assert!(
                matches!(bad.encode(), Err(WsRelayError::Protocol(_))),
                "encoder must refuse {refused}"
            );
            let mut items = valid.clone();
            items[6] = CborValue::Array(vec![CborValue::Text(refused.clone())]);
            assert!(
                matches!(
                    negotiation::client_hello_from_cbor(CborValue::Array(items)),
                    Err(WsRelayError::Protocol(_))
                ),
                "decoder must refuse {refused}"
            );
        }
    }

    #[test]
    fn hello_codec_and_client_enforce_registry_identity() {
        let registry = ComponentRegistryIdentity {
            hash: collab_types::ComponentRegistryHash::from_bytes([7; 32]),
        };
        let hello = WireFrame::client_hello(actor(91), document(91), scope(91), 1024, registry);
        assert_eq!(WireFrame::decode(&hello.encode().unwrap()).unwrap(), hello);
        assert_eq!(
            hello.clone().into_encoded().unwrap(),
            hello.encode().unwrap()
        );
        let (change_body, canonical_state, snapshot_blob) = EXECUTABLE_ARTIFACT_TUPLE;
        let mut selected = hello.clone();
        selected.frame_type = FrameType::ServerHello;
        selected.payload = FramePayload::ServerHello(ServerHello {
            max_frame_bytes: 1024,
            presence: true,
            change_body_version: change_body,
            canonical_state_epoch: canonical_state,
            snapshot_blob_version: snapshot_blob,
            state_hash: KernelStateHash::default(),
            official_registry: registry,
            state_profiles: negotiation::supported_state_profiles(),
        });
        selected.validate_server_hello(&hello).unwrap();
        // Rule H5: a room profile that the client does not execute is refused client-side.
        let mut narrow = hello.clone();
        let FramePayload::ClientHello(offered) = &mut narrow.payload else {
            unreachable!();
        };
        offered
            .state_profiles
            .retain(|profile| profile != "core.dataset.v3");
        assert!(matches!(
            selected.validate_server_hello(&narrow),
            Err(WsRelayError::UnsupportedStateProfile { required })
                if required == ["core.dataset.v3"]
        ));
        let mut mismatch = selected.clone();
        let FramePayload::ServerHello(value) = &mut mismatch.payload else {
            unreachable!();
        };
        value.official_registry.hash = collab_types::ComponentRegistryHash::from_bytes([9; 32]);
        assert!(matches!(
            mismatch.validate_server_hello(&hello),
            Err(WsRelayError::ComponentRegistryMismatch { .. })
        ));
        let mut invalid = hello.clone();
        let FramePayload::ClientHello(_) = &mut invalid.payload else {
            unreachable!();
        };
        invalid = hello;
        invalid.protocol_version = WIRE_PROTOCOL_VERSION + 1;
        assert!(invalid.encode().is_err());
        selected.request_id = Some(9);
        assert!(selected.validate_server_hello(&invalid).is_err());
    }

    #[tokio::test]
    async fn relay_sync_fans_out_component_placement_changes() {
        let document_id = document(95);
        let scope_id = scope(95);
        let provider = MemoryProvider::default();
        let room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(95),
            RelayRoomConfig {
                snapshot_every_changes: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let relay = WebSocketRelay::new(room);
        let (server, url) = serve_two_connections(relay.clone()).await;
        let mut sender = connect_client(&url, actor(96), document_id, scope_id).await;
        let mut peer = connect_client(&url, actor(97), document_id, scope_id).await;

        let mut author = DocumentRuntime::new(document_id, scope_id, actor(98));
        // The block is created (operation 129) and attached (operation 128) by the derived identity
        // that the commit reports; the detach and the attach then form a second change (RM4.5 R2b).
        let created = collab_runtime::sugar::transact_text_block(
            &mut author,
            collab_types::TransactionMetadata::default(),
            collab_runtime::sugar::TextBlockKind::Paragraph,
            0,
        )
        .unwrap();
        let component_id = match created.created[0] {
            collab_types::CreatedIdentity::Component(component_id) => component_id,
            ref other => panic!("the first created identity is the component, got {other:?}"),
        };
        let placement = author
            .transact(
                collab_types::TransactionMetadata::default(),
                &[
                    collab_types::Command::DetachComponent { component_id },
                    collab_types::Command::AttachComponent {
                        component_id,
                        target: collab_types::PlacementTarget::ScopeRoot,
                        before: collab_types::BlockRef::Start,
                        after: collab_types::BlockRef::End,
                    },
                ],
            )
            .unwrap();
        write_frame(
            &mut sender,
            &WireFrame::change_batch(
                actor(96),
                document_id,
                scope_id,
                1,
                vec![created.outbound_change, placement.outbound_change],
            ),
        )
        .await;
        assert_eq!(read_frame(&mut sender).await.frame_type, FrameType::Ack);
        let fanout = read_frame(&mut peer).await;
        let FramePayload::ChangeBatch { changes } = fanout.payload else {
            panic!("expected ChangeBatch payload");
        };
        let mut replica = DocumentRuntime::new(document_id, scope_id, actor(99));
        for bytes in changes {
            replica.apply_change_deferred_hash(&bytes).unwrap();
        }
        assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
        assert_eq!(
            relay.room.read().await.state_hash().unwrap(),
            author.state_hash().unwrap()
        );
        for _ in 0..200 {
            if relay.room.read().await.snapshot_generation() >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(relay.room.read().await.snapshot_generation(), 1);
        let recovered = RelayRoom::recover(
            provider,
            document_id,
            scope_id,
            actor(94),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(
            recovered.state_hash().unwrap(),
            author.state_hash().unwrap()
        );
        server.abort();
    }

    mod thin_websocket {
        use super::*;
        use crate::{
            ClientOpen, CommandRequest, CommandResponse, PatchPush, ReadRequest, ReadResponse,
            ServerOpen,
        };
        use collab_history::{
            decode_created_identities, encode_created_identities, encode_host_step,
            encode_read_query, ReadQuery,
        };
        use collab_runtime::sugar::{create_text_block_command, TextBlockKind};
        use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
        use collab_types::inline_catalog::InlineKind;
        use collab_types::{
            BlockRef, CanonicalValue, Command, CommentId, ComponentId, CreatedIdentity,
            MarkBoundaryMode, MetadataValue, Patch, PlacementTarget, TextId, Utf16Range,
        };

        fn host_step_bytes(command: &Command) -> Vec<u8> {
            encode_host_step(command).expect("host step encodes")
        }

        fn build_raw_frame_cbor(tag: u64, payload: CborValue) -> Vec<u8> {
            encode(
                &canonical_map(vec![
                    (
                        CborValue::Text("protocol_version".into()),
                        CborValue::Int(4),
                    ),
                    (
                        CborValue::Text("frame_type".into()),
                        CborValue::Int(tag as i128),
                    ),
                    (CborValue::Text("session_id".into()), actor(9).to_cbor()),
                    (CborValue::Text("document_id".into()), document(1).to_cbor()),
                    (CborValue::Text("scope_id".into()), scope(2).to_cbor()),
                    (CborValue::Text("request_id".into()), CborValue::Int(1)),
                    (CborValue::Text("payload".into()), payload),
                    (CborValue::Text("checksum".into()), CborValue::Null),
                ])
                .unwrap(),
            )
            .unwrap()
        }

        async fn serve_unlimited(
            relay: WebSocketRelay<MemoryProvider>,
        ) -> (
            tokio::task::JoinHandle<()>,
            Arc<SyncMutex<Vec<tokio::task::JoinHandle<WsResult<()>>>>>,
            String,
        ) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handles = Arc::new(SyncMutex::new(Vec::new()));
            let spawned = Arc::clone(&handles);
            let server = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let relay = relay.clone();
                    let handle = tokio::spawn(async move {
                        let ws = accept_async(stream).await?;
                        relay.handle_socket(ws).await
                    });
                    spawned.lock().unwrap().push(handle);
                }
            });
            (server, handles, format!("ws://{addr}"))
        }

        async fn connect_thin_client(
            url: &str,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> (ClientSocket, ActorId, ServerOpen) {
            let (mut socket, _) = connect_async(url).await.unwrap();
            let open = WireFrame::client_open(
                document_id,
                scope_id,
                1,
                DEFAULT_MAX_FRAME_BYTES as u64,
                true,
            );
            assert_eq!(open.session_id, ActorId::from_bytes([0; 16]));
            write_frame(&mut socket, &open).await;
            let response = read_frame(&mut socket).await;
            assert_eq!(response.frame_type, FrameType::ServerOpen);
            assert_ne!(response.session_id, ActorId::from_bytes([0; 16]));
            assert_eq!(response.request_id, Some(1));
            assert_eq!(response.document_id, document_id);
            assert_eq!(response.scope_id, Some(scope_id));
            let FramePayload::ServerOpen(server_open) = response.payload else {
                panic!("expected ServerOpen payload");
            };
            (socket, response.session_id, server_open)
        }

        fn unknown_profile_manifest() -> CanonicalValue {
            let mut manifest = ComponentRegistry::official()
                .definition(&ComponentDefinitionKey {
                    type_id: "core.paragraph".into(),
                    schema_version: 1,
                })
                .unwrap()
                .manifest()
                .unwrap();
            let CanonicalValue::Map(entries) = &mut manifest else {
                panic!("official manifests are maps");
            };
            for (key, value) in entries.iter_mut() {
                if key == &CanonicalValue::Text("type_id".into()) {
                    *value = CanonicalValue::Text("example.unknown-profile".into());
                } else if key == &CanonicalValue::Text("state_profile".into()) {
                    *value = CanonicalValue::Text("unknown.profile".into());
                }
            }
            manifest
        }

        #[test]
        fn wire_frame_round_trips_all_thin_frames_and_rejects_malformed_payloads() {
            assert_eq!(
                WIRE_PROTOCOL_FRAME_TAGS,
                &[
                    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22,
                    23, 24, 25
                ]
            );
            let doc = document(1);
            let sc = scope(2);
            let session = actor(9);
            let state_hash = KernelStateHash::from_bytes([10; 32]);
            let change_id = ChangeId::from_bytes([11; 32]);
            let registry_keys = ComponentRegistry::official().keys_cbor().unwrap();
            let cmd_bytes = host_step_bytes(&Command::CreateRootText);
            let patches = Patch::encode_list_v1(&[]).unwrap();
            let created = encode_created_identities(&[CreatedIdentity::RootText(
                TextId::from_bytes([4; 16]),
            )])
            .unwrap();
            let query_bytes = encode_read_query(&ReadQuery::RootTexts).unwrap();
            let view_bytes =
                encode(&CborValue::Array(vec![CborValue::Bytes([4; 16].to_vec())])).unwrap();

            let valid_frames = vec![
                (14, WireFrame::client_open(doc, sc, 1, 1024, true)),
                (
                    15,
                    WireFrame {
                        protocol_version: WIRE_PROTOCOL_VERSION,
                        frame_type: FrameType::ServerOpen,
                        session_id: session,
                        document_id: doc,
                        scope_id: Some(sc),
                        request_id: Some(1),
                        payload: FramePayload::ServerOpen(ServerOpen {
                            max_frame_bytes: 1024,
                            presence: true,
                            state_hash,
                            registry_keys: registry_keys.clone(),
                        }),
                        checksum: None,
                    },
                ),
                (
                    16,
                    WireFrame::command_execute(session, doc, sc, 2, cmd_bytes.clone(), true, None),
                ),
                (
                    16,
                    WireFrame::command_execute(
                        session,
                        doc,
                        sc,
                        3,
                        cmd_bytes.clone(),
                        false,
                        Some("grp".into()),
                    ),
                ),
                (16, WireFrame::command_undo(session, doc, sc, 4)),
                (16, WireFrame::command_redo(session, doc, sc, 5)),
                (16, WireFrame::command_close_undo_group(session, doc, sc, 6)),
                (
                    17,
                    WireFrame {
                        protocol_version: WIRE_PROTOCOL_VERSION,
                        frame_type: FrameType::CommandResponse,
                        session_id: session,
                        document_id: doc,
                        scope_id: Some(sc),
                        request_id: Some(2),
                        payload: FramePayload::CommandResponse(CommandResponse {
                            change_id: None,
                            state_hash,
                            patches: patches.clone(),
                            created: created.clone(),
                            can_undo: false,
                            can_redo: false,
                        }),
                        checksum: None,
                    },
                ),
                (
                    17,
                    WireFrame {
                        protocol_version: WIRE_PROTOCOL_VERSION,
                        frame_type: FrameType::CommandResponse,
                        session_id: session,
                        document_id: doc,
                        scope_id: Some(sc),
                        request_id: Some(3),
                        payload: FramePayload::CommandResponse(CommandResponse {
                            change_id: Some(change_id),
                            state_hash,
                            patches: patches.clone(),
                            created: created.clone(),
                            can_undo: true,
                            can_redo: false,
                        }),
                        checksum: None,
                    },
                ),
                (
                    18,
                    WireFrame::read_query(session, doc, sc, 7, query_bytes.clone()),
                ),
                (18, WireFrame::read_registry_keys(session, doc, sc, 8)),
                (
                    19,
                    WireFrame {
                        protocol_version: WIRE_PROTOCOL_VERSION,
                        frame_type: FrameType::ReadResponse,
                        session_id: session,
                        document_id: doc,
                        scope_id: Some(sc),
                        request_id: Some(7),
                        payload: FramePayload::ReadResponse(ReadResponse {
                            state_hash,
                            view_bytes: view_bytes.clone(),
                        }),
                        checksum: None,
                    },
                ),
                (
                    20,
                    WireFrame {
                        protocol_version: WIRE_PROTOCOL_VERSION,
                        frame_type: FrameType::PatchPush,
                        session_id: session,
                        document_id: doc,
                        scope_id: Some(sc),
                        request_id: None,
                        payload: FramePayload::PatchPush(PatchPush {
                            change_ids: vec![change_id],
                            state_hash,
                            patches: patches.clone(),
                        }),
                        checksum: None,
                    },
                ),
            ];

            for (expected_tag, frame) in valid_frames {
                assert_eq!(frame.frame_type.tag(), expected_tag);
                let encoded = frame.encode().unwrap();
                assert_eq!(frame.clone().into_encoded().unwrap(), encoded);
                let decoded = WireFrame::decode(&encoded).unwrap();
                assert_eq!(decoded, frame);
            }

            // ClientOpen payload test (ensure public struct fields match).
            assert_eq!(
                WireFrame::client_open(doc, sc, 1, 1024, true).payload,
                FramePayload::ClientOpen(ClientOpen {
                    max_frame_bytes: 1024,
                    presence: true,
                })
            );
            assert_eq!(
                WireFrame::command_undo(session, doc, sc, 1).payload,
                FramePayload::CommandRequest(CommandRequest::Undo)
            );
            assert_eq!(
                WireFrame::read_registry_keys(session, doc, sc, 1).payload,
                FramePayload::ReadRequest(ReadRequest::RegistryKeys)
            );

            // Empty PatchPush must be rejected on encode() and into_encoded().
            let empty_patch_push = WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::PatchPush,
                session_id: session,
                document_id: doc,
                scope_id: Some(sc),
                request_id: None,
                payload: FramePayload::PatchPush(PatchPush {
                    change_ids: Vec::new(),
                    state_hash,
                    patches: patches.clone(),
                }),
                checksum: None,
            };
            assert!(empty_patch_push.encode().is_err());
            assert!(empty_patch_push.into_encoded().is_err());

            // Malformed decode cases across tags 14..=20.
            let malformed_cases = vec![
                // ClientOpen with 1 or 3 array elements
                build_raw_frame_cbor(14, CborValue::Array(vec![CborValue::Int(1024)])),
                build_raw_frame_cbor(
                    14,
                    CborValue::Array(vec![
                        CborValue::Int(1024),
                        CborValue::Bool(true),
                        CborValue::Null,
                    ]),
                ),
                // ServerOpen with 31-byte state_hash
                build_raw_frame_cbor(
                    15,
                    CborValue::Array(vec![
                        CborValue::Int(1024),
                        CborValue::Bool(true),
                        CborValue::Bytes(vec![10; 31]),
                        CborValue::Bytes(registry_keys),
                    ]),
                ),
                // CommandRequest with unknown discriminator 4
                build_raw_frame_cbor(16, CborValue::Array(vec![CborValue::Int(4)])),
                // CommandRequest Undo with extra arg [1, 0]
                build_raw_frame_cbor(
                    16,
                    CborValue::Array(vec![CborValue::Int(1), CborValue::Int(0)]),
                ),
                // CommandRequest Execute with integer undo_group
                build_raw_frame_cbor(
                    16,
                    CborValue::Array(vec![
                        CborValue::Int(0),
                        CborValue::Bytes(cmd_bytes),
                        CborValue::Bool(true),
                        CborValue::Int(7),
                    ]),
                ),
                // CommandResponse with 16-byte change_id
                build_raw_frame_cbor(
                    17,
                    CborValue::Array(vec![
                        CborValue::Bytes(vec![11; 16]),
                        state_hash.to_cbor(),
                        CborValue::Bytes(patches.clone()),
                        CborValue::Bytes(created),
                        CborValue::Bool(true),
                        CborValue::Bool(false),
                    ]),
                ),
                // ReadRequest with discriminator 2
                build_raw_frame_cbor(18, CborValue::Array(vec![CborValue::Int(2)])),
                // ReadRequest RegistryKeys with extra arg [1, h'00']
                build_raw_frame_cbor(
                    18,
                    CborValue::Array(vec![CborValue::Int(1), CborValue::Bytes(vec![0])]),
                ),
                // ReadResponse with 16-byte state_hash
                build_raw_frame_cbor(
                    19,
                    CborValue::Array(vec![
                        CborValue::Bytes(vec![10; 16]),
                        CborValue::Bytes(view_bytes),
                    ]),
                ),
                // PatchPush with empty change_ids list
                build_raw_frame_cbor(
                    20,
                    CborValue::Array(vec![
                        CborValue::Array(Vec::new()),
                        state_hash.to_cbor(),
                        CborValue::Bytes(patches),
                    ]),
                ),
            ];
            for (idx, bad_bytes) in malformed_cases.into_iter().enumerate() {
                assert!(
                    WireFrame::decode(&bad_bytes).is_err(),
                    "malformed case {idx} should fail decode"
                );
            }
        }

        #[tokio::test]
        async fn thin_session_open_executes_commands_reads_undo_redo_and_cleans_up_on_disconnect() {
            let document_id = document(180);
            let scope_id = scope(180);
            let relay = test_relay(document_id, scope_id).await;
            let initial_hash = relay.room.read().await.state_hash().unwrap();
            let expected_registry_keys = ComponentRegistry::official().keys_cbor().unwrap();

            let (server, handles, url) = serve_unlimited(relay.clone()).await;
            let (mut client, session_id, server_open) =
                connect_thin_client(&url, document_id, scope_id).await;
            assert_eq!(server_open.state_hash, initial_hash);
            assert_eq!(server_open.registry_keys, expected_registry_keys);
            assert_eq!(relay.room.read().await.thin_session_count(), 1);

            let create_para = {
                let room = relay.room.read().await;
                create_text_block_command(room.runtime(), TextBlockKind::Paragraph).unwrap()
            };

            // 1. CreateComponent for core.paragraph
            write_frame(
                &mut client,
                &WireFrame::command_execute(
                    session_id,
                    document_id,
                    scope_id,
                    2,
                    host_step_bytes(&create_para),
                    true,
                    Some("create-para".into()),
                ),
            )
            .await;
            let create_resp_frame = read_frame(&mut client).await;
            assert_eq!(create_resp_frame.request_id, Some(2));
            let FramePayload::CommandResponse(create_resp) = create_resp_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert!(create_resp.change_id.is_some());
            assert!(create_resp.can_undo);
            assert!(!create_resp.can_redo);
            assert!(!create_resp.created.is_empty());
            let created_ids = decode_created_identities(&create_resp.created).unwrap();
            let (para_id, text_id): (ComponentId, TextId) = match created_ids.as_slice() {
                [CreatedIdentity::Component(cid), CreatedIdentity::Text(tid)] => (*cid, *tid),
                other => panic!("unexpected paragraph created identities: {other:?}"),
            };

            // 2. AttachComponent for core.paragraph
            write_frame(
                &mut client,
                &WireFrame::command_execute(
                    session_id,
                    document_id,
                    scope_id,
                    3,
                    host_step_bytes(&Command::AttachComponent {
                        component_id: para_id,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    }),
                    true,
                    Some("create-para".into()),
                ),
            )
            .await;
            let attach_resp_frame = read_frame(&mut client).await;
            assert_eq!(attach_resp_frame.request_id, Some(3));
            let FramePayload::CommandResponse(attach_resp) = attach_resp_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert!(attach_resp.change_id.is_some());
            assert!(!Patch::decode_list_v1(&attach_resp.patches)
                .unwrap()
                .is_empty());
            assert!(attach_resp.can_undo);
            assert!(!attach_resp.can_redo);

            // 3. InsertText "Alpha"
            write_frame(
                &mut client,
                &WireFrame::command_execute(
                    session_id,
                    document_id,
                    scope_id,
                    4,
                    host_step_bytes(&Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "Alpha".into(),
                    }),
                    true,
                    Some("alpha".into()),
                ),
            )
            .await;
            let insert_resp_frame = read_frame(&mut client).await;
            assert_eq!(insert_resp_frame.request_id, Some(4));
            let FramePayload::CommandResponse(insert_resp) = insert_resp_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert!(insert_resp.change_id.is_some());
            assert!(!Patch::decode_list_v1(&insert_resp.patches)
                .unwrap()
                .is_empty());
            assert!(insert_resp.can_undo);
            assert!(!insert_resp.can_redo);

            // 4. SetMark "core.bold"
            write_frame(
                &mut client,
                &WireFrame::command_execute(
                    session_id,
                    document_id,
                    scope_id,
                    5,
                    host_step_bytes(&Command::SetMark {
                        text_id,
                        start_scalar: 0,
                        end_scalar: 5,
                        key: "core.bold".into(),
                        value: CanonicalValue::Bool(true),
                        boundary_mode: MarkBoundaryMode::Expanding,
                    }),
                    true,
                    Some("bold".into()),
                ),
            )
            .await;
            let mark_resp_frame = read_frame(&mut client).await;
            assert_eq!(mark_resp_frame.request_id, Some(5));
            let FramePayload::CommandResponse(mark_resp) = mark_resp_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert!(mark_resp.change_id.is_some());
            assert!(!Patch::decode_list_v1(&mark_resp.patches)
                .unwrap()
                .is_empty());
            assert!(mark_resp.can_undo);
            assert!(!mark_resp.can_redo);

            // 5. CreateComment (CreateTextComment) on "Alpha"
            write_frame(
                &mut client,
                &WireFrame::command_execute(
                    session_id,
                    document_id,
                    scope_id,
                    6,
                    host_step_bytes(&Command::CreateTextComment {
                        text_id,
                        start_scalar: 0,
                        end_scalar: 5,
                        body: "Looks good".into(),
                        created_by: MetadataValue::Text("ada".into()),
                        quoted_context: Some("Alpha".into()),
                    }),
                    true,
                    None,
                ),
            )
            .await;
            let comment_resp_frame = read_frame(&mut client).await;
            assert_eq!(comment_resp_frame.request_id, Some(6));
            let FramePayload::CommandResponse(comment_resp) = comment_resp_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert!(comment_resp.change_id.is_some());
            assert!(!Patch::decode_list_v1(&comment_resp.patches)
                .unwrap()
                .is_empty());
            assert!(!comment_resp.created.is_empty());
            let comment_id: CommentId = match decode_created_identities(&comment_resp.created)
                .unwrap()
                .as_slice()
            {
                [CreatedIdentity::Comment(cid)] => *cid,
                other => panic!("expected one created comment, got {other:?}"),
            };
            assert!(comment_resp.can_undo);
            assert!(!comment_resp.can_redo);

            // 6. InsertInline Mention at index 5
            write_frame(
                &mut client,
                &WireFrame::command_execute(
                    session_id,
                    document_id,
                    scope_id,
                    7,
                    host_step_bytes(&Command::InsertInline {
                        text_id,
                        scalar_index: 5,
                        kind: InlineKind::Mention,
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
                    }),
                    true,
                    Some("inline".into()),
                ),
            )
            .await;
            let inline_resp_frame = read_frame(&mut client).await;
            assert_eq!(inline_resp_frame.request_id, Some(7));
            let FramePayload::CommandResponse(inline_resp) = inline_resp_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert!(inline_resp.change_id.is_some());
            assert!(!Patch::decode_list_v1(&inline_resp.patches)
                .unwrap()
                .is_empty());
            assert!(inline_resp.can_undo);
            assert!(!inline_resp.can_redo);

            let hash_after_writes = inline_resp.state_hash;
            assert_eq!(
                relay.room.read().await.runtime().visible_text(text_id),
                "Alpha\u{FFFC}"
            );

            // Read queries and registry keys match room runtime byte-for-byte and leave state_hash unchanged.
            let queries = [
                ReadQuery::Children(PlacementTarget::ScopeRoot),
                ReadQuery::Component(para_id),
                ReadQuery::Text(text_id),
                ReadQuery::CommentIds,
                ReadQuery::Comment(comment_id),
            ];
            let mut next_req_id = 10_u64;
            for query in &queries {
                let query_cbor = encode_read_query(query).unwrap();
                write_frame(
                    &mut client,
                    &WireFrame::read_query(
                        session_id,
                        document_id,
                        scope_id,
                        next_req_id,
                        query_cbor.clone(),
                    ),
                )
                .await;
                let read_resp_frame = read_frame(&mut client).await;
                assert_eq!(read_resp_frame.request_id, Some(next_req_id));
                let FramePayload::ReadResponse(read_resp) = read_resp_frame.payload else {
                    panic!("expected ReadResponse");
                };
                let expected_view = relay.room.read().await.runtime().read(&query_cbor).unwrap();
                assert_eq!(read_resp.state_hash, hash_after_writes);
                assert_eq!(read_resp.view_bytes, expected_view);
                next_req_id += 1;
            }

            write_frame(
                &mut client,
                &WireFrame::read_registry_keys(session_id, document_id, scope_id, next_req_id),
            )
            .await;
            let reg_resp_frame = read_frame(&mut client).await;
            assert_eq!(reg_resp_frame.request_id, Some(next_req_id));
            let FramePayload::ReadResponse(reg_resp) = reg_resp_frame.payload else {
                panic!("expected ReadResponse for RegistryKeys");
            };
            assert_eq!(reg_resp.state_hash, hash_after_writes);
            assert_eq!(reg_resp.view_bytes, expected_registry_keys);

            // CloseUndoGroup -> Undo -> Redo
            write_frame(
                &mut client,
                &WireFrame::command_close_undo_group(session_id, document_id, scope_id, 30),
            )
            .await;
            let close_grp_frame = read_frame(&mut client).await;
            assert_eq!(close_grp_frame.request_id, Some(30));
            let FramePayload::CommandResponse(close_grp_resp) = close_grp_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert_eq!(close_grp_resp.change_id, None);
            assert_eq!(close_grp_resp.state_hash, hash_after_writes);
            assert!(close_grp_resp.can_undo);
            assert!(!close_grp_resp.can_redo);

            write_frame(
                &mut client,
                &WireFrame::command_undo(session_id, document_id, scope_id, 31),
            )
            .await;
            let undo_frame = read_frame(&mut client).await;
            assert_eq!(undo_frame.request_id, Some(31));
            let FramePayload::CommandResponse(undo_resp) = undo_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert!(undo_resp.change_id.is_some());
            assert!(undo_resp.can_undo);
            assert!(undo_resp.can_redo);
            assert_eq!(
                relay.room.read().await.runtime().visible_text(text_id),
                "Alpha"
            );

            write_frame(
                &mut client,
                &WireFrame::command_redo(session_id, document_id, scope_id, 32),
            )
            .await;
            let redo_frame = read_frame(&mut client).await;
            assert_eq!(redo_frame.request_id, Some(32));
            let FramePayload::CommandResponse(redo_resp) = redo_frame.payload else {
                panic!("expected CommandResponse");
            };
            assert!(redo_resp.change_id.is_some());
            assert!(redo_resp.can_undo);
            assert!(!redo_resp.can_redo);
            assert_eq!(
                relay.room.read().await.runtime().visible_text(text_id),
                "Alpha\u{FFFC}"
            );

            // Close session and await handle_socket cleanup.
            write_frame(
                &mut client,
                &WireFrame::close(session_id, document_id, scope_id),
            )
            .await;
            let _ = client.close(None).await;
            let conn_handles = std::mem::take(&mut *handles.lock().unwrap());
            for handle in conn_handles {
                let _ = handle.await;
            }
            assert_eq!(relay.room.read().await.thin_session_count(), 0);
            server.abort();
        }

        #[tokio::test]
        async fn mixed_thin_and_embedded_sessions_converge_bidirectionally_via_patch_push_and_change_batch(
        ) {
            let document_id = document(181);
            let scope_id = scope(181);
            let relay = test_relay(document_id, scope_id).await;
            let (server, handles, url) = serve_unlimited(relay.clone()).await;

            let (mut t1, t1_id, _) = connect_thin_client(&url, document_id, scope_id).await;
            let (mut t2, t2_id, _) = connect_thin_client(&url, document_id, scope_id).await;
            let e1_session_id = actor(42);
            let mut e1 = connect_client(&url, e1_session_id, document_id, scope_id).await;
            let mut e1_runtime = DocumentRuntime::new(document_id, scope_id, e1_session_id);

            let create_para = {
                let room = relay.room.read().await;
                create_text_block_command(room.runtime(), TextBlockKind::Paragraph).unwrap()
            };

            // T1 creates paragraph.
            write_frame(
                &mut t1,
                &WireFrame::command_execute(
                    t1_id,
                    document_id,
                    scope_id,
                    2,
                    host_step_bytes(&create_para),
                    true,
                    Some("para".into()),
                ),
            )
            .await;
            let FramePayload::CommandResponse(c1_resp) = read_frame(&mut t1).await.payload else {
                panic!("expected CommandResponse");
            };
            let c1_cid = c1_resp.change_id.unwrap();
            let (para_id, text_id) = match decode_created_identities(&c1_resp.created)
                .unwrap()
                .as_slice()
            {
                [CreatedIdentity::Component(cid), CreatedIdentity::Text(tid)] => (*cid, *tid),
                other => panic!("unexpected created identities: {other:?}"),
            };

            let t2_push_1 = read_frame(&mut t2).await;
            assert_eq!(t2_push_1.session_id, t1_id);
            assert_eq!(t2_push_1.request_id, None);
            let FramePayload::PatchPush(push_1) = t2_push_1.payload else {
                panic!("expected PatchPush on T2");
            };
            assert_eq!(push_1.change_ids, vec![c1_cid]);
            assert_eq!(push_1.state_hash, c1_resp.state_hash);
            assert_eq!(
                Patch::decode_list_v1(&push_1.patches).unwrap(),
                Patch::decode_list_v1(&c1_resp.patches).unwrap()
            );

            let e1_batch_1 = read_frame(&mut e1).await;
            assert_eq!(e1_batch_1.session_id, t1_id);
            let FramePayload::ChangeBatch { changes } = e1_batch_1.payload else {
                panic!("expected ChangeBatch on E1");
            };
            for bytes in &changes {
                e1_runtime.apply_change(bytes).unwrap();
            }
            assert_eq!(e1_runtime.state_hash().unwrap(), c1_resp.state_hash);

            // T1 attaches paragraph and closes group.
            write_frame(
                &mut t1,
                &WireFrame::command_execute(
                    t1_id,
                    document_id,
                    scope_id,
                    3,
                    host_step_bytes(&Command::AttachComponent {
                        component_id: para_id,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    }),
                    true,
                    Some("para".into()),
                ),
            )
            .await;
            let FramePayload::CommandResponse(c2_resp) = read_frame(&mut t1).await.payload else {
                panic!("expected CommandResponse");
            };
            let c2_cid = c2_resp.change_id.unwrap();

            let t2_push_2 = read_frame(&mut t2).await;
            assert_eq!(t2_push_2.session_id, t1_id);
            assert_eq!(t2_push_2.request_id, None);
            let FramePayload::PatchPush(push_2) = t2_push_2.payload else {
                panic!("expected PatchPush on T2");
            };
            assert_eq!(push_2.change_ids, vec![c2_cid]);
            assert_eq!(push_2.state_hash, c2_resp.state_hash);
            assert_eq!(
                Patch::decode_list_v1(&push_2.patches).unwrap(),
                Patch::decode_list_v1(&c2_resp.patches).unwrap()
            );

            let e1_batch_2 = read_frame(&mut e1).await;
            assert_eq!(e1_batch_2.session_id, t1_id);
            let FramePayload::ChangeBatch { changes } = e1_batch_2.payload else {
                panic!("expected ChangeBatch on E1");
            };
            for bytes in &changes {
                e1_runtime.apply_change(bytes).unwrap();
            }
            assert_eq!(e1_runtime.state_hash().unwrap(), c2_resp.state_hash);

            write_frame(
                &mut t1,
                &WireFrame::command_close_undo_group(t1_id, document_id, scope_id, 4),
            )
            .await;
            let FramePayload::CommandResponse(close_1) = read_frame(&mut t1).await.payload else {
                panic!("expected CommandResponse");
            };
            assert_eq!(close_1.change_id, None);

            // T1 inserts "Hello" and closes group.
            write_frame(
                &mut t1,
                &WireFrame::command_execute(
                    t1_id,
                    document_id,
                    scope_id,
                    5,
                    host_step_bytes(&Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "Hello".into(),
                    }),
                    true,
                    None,
                ),
            )
            .await;
            let FramePayload::CommandResponse(c3_resp) = read_frame(&mut t1).await.payload else {
                panic!("expected CommandResponse");
            };
            let c3_cid = c3_resp.change_id.unwrap();

            let t2_push_3 = read_frame(&mut t2).await;
            assert_eq!(t2_push_3.session_id, t1_id);
            assert_eq!(t2_push_3.request_id, None);
            let FramePayload::PatchPush(push_3) = t2_push_3.payload else {
                panic!("expected PatchPush on T2");
            };
            assert_eq!(push_3.change_ids, vec![c3_cid]);
            assert_eq!(push_3.state_hash, c3_resp.state_hash);
            assert_eq!(
                Patch::decode_list_v1(&push_3.patches).unwrap(),
                Patch::decode_list_v1(&c3_resp.patches).unwrap()
            );

            let e1_batch_3 = read_frame(&mut e1).await;
            assert_eq!(e1_batch_3.session_id, t1_id);
            let FramePayload::ChangeBatch { changes } = e1_batch_3.payload else {
                panic!("expected ChangeBatch on E1");
            };
            for bytes in &changes {
                e1_runtime.apply_change(bytes).unwrap();
            }
            assert_eq!(e1_runtime.state_hash().unwrap(), c3_resp.state_hash);

            write_frame(
                &mut t1,
                &WireFrame::command_close_undo_group(t1_id, document_id, scope_id, 6),
            )
            .await;
            let _ = read_frame(&mut t1).await;

            // E1 authors InsertText " world" at scalar index 5 locally and submits ChangeBatch.
            let e1_commit = e1_runtime
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 5,
                        text: " world".into(),
                    }],
                )
                .unwrap();
            let e1_hash = e1_runtime.state_hash().unwrap();
            write_frame(
                &mut e1,
                &WireFrame::change_batch(
                    e1_session_id,
                    document_id,
                    scope_id,
                    10,
                    vec![e1_commit.outbound_change.clone()],
                ),
            )
            .await;
            let ack = read_frame(&mut e1).await;
            assert_eq!(ack.frame_type, FrameType::Ack);
            assert_eq!(ack.request_id, Some(10));

            for receiver in [&mut t1, &mut t2] {
                let push_frame = read_frame(receiver).await;
                assert_eq!(push_frame.session_id, e1_session_id);
                assert_eq!(push_frame.request_id, None);
                let FramePayload::PatchPush(push) = push_frame.payload else {
                    panic!("expected PatchPush from E1 commit");
                };
                assert_eq!(push.change_ids, vec![e1_commit.change_id]);
                assert_eq!(push.state_hash, e1_hash);
                assert_eq!(
                    Patch::decode_list_v1(&push.patches).unwrap(),
                    vec![Patch::TextInserted {
                        text_id,
                        range: Utf16Range::new(5, 6),
                        text: " world".into(),
                    }]
                );
            }

            // T1 sends Undo #1: undoes "Hello" while preserving E1's " world" -> " world".
            write_frame(
                &mut t1,
                &WireFrame::command_undo(t1_id, document_id, scope_id, 7),
            )
            .await;
            let FramePayload::CommandResponse(undo_1) = read_frame(&mut t1).await.payload else {
                panic!("expected CommandResponse");
            };
            let undo_1_cid = undo_1.change_id.expect("first undo commits a change");

            let t2_undo_push = read_frame(&mut t2).await;
            let FramePayload::PatchPush(undo_push) = t2_undo_push.payload else {
                panic!("expected PatchPush on T2");
            };
            assert_eq!(undo_push.change_ids, vec![undo_1_cid]);
            assert_eq!(undo_push.state_hash, undo_1.state_hash);

            let e1_undo_batch = read_frame(&mut e1).await;
            let FramePayload::ChangeBatch { changes } = e1_undo_batch.payload else {
                panic!("expected ChangeBatch on E1");
            };
            for bytes in &changes {
                e1_runtime.apply_change(bytes).unwrap();
            }
            assert_eq!(e1_runtime.visible_text(text_id), " world");

            // T1 sends Undo #2: attempts to retire paragraph creation -> no-op because " world" is foreign!
            write_frame(
                &mut t1,
                &WireFrame::command_undo(t1_id, document_id, scope_id, 8),
            )
            .await;
            let FramePayload::CommandResponse(undo_2) = read_frame(&mut t1).await.payload else {
                panic!("expected CommandResponse");
            };
            assert_eq!(undo_2.change_id, None);
            assert_eq!(undo_2.state_hash, undo_1.state_hash);

            // Verify E1's local DocumentRuntime, T1 reads, T2 reads, and room state_hash agree byte-for-byte.
            let room_final_hash = relay.room.read().await.state_hash().unwrap();
            assert_eq!(e1_runtime.state_hash().unwrap(), room_final_hash);

            for query in [
                ReadQuery::Children(PlacementTarget::ScopeRoot),
                ReadQuery::Component(para_id),
                ReadQuery::Text(text_id),
            ] {
                let query_cbor = encode_read_query(&query).unwrap();
                let expected = e1_runtime.read(&query_cbor).unwrap();

                for (sock, sid) in [(&mut t1, t1_id), (&mut t2, t2_id)] {
                    write_frame(
                        sock,
                        &WireFrame::read_query(sid, document_id, scope_id, 99, query_cbor.clone()),
                    )
                    .await;
                    let FramePayload::ReadResponse(read_resp) = read_frame(sock).await.payload
                    else {
                        panic!("expected ReadResponse");
                    };
                    assert_eq!(read_resp.state_hash, room_final_hash);
                    assert_eq!(read_resp.view_bytes, expected);
                }
            }

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[tokio::test]
        async fn concurrent_client_open_serializes_with_room_commits_without_missing_or_reordering_patch_push(
        ) {
            let document_id = document(182);
            let scope_id = scope(182);
            let relay = test_relay(document_id, scope_id).await;
            let (server, handles, url) = serve_unlimited(relay.clone()).await;

            let (mut writer, writer_id, _) = connect_thin_client(&url, document_id, scope_id).await;
            write_frame(
                &mut writer,
                &WireFrame::command_execute(
                    writer_id,
                    document_id,
                    scope_id,
                    2,
                    host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                ),
            )
            .await;
            let FramePayload::CommandResponse(seed_resp) = read_frame(&mut writer).await.payload
            else {
                panic!("expected CommandResponse");
            };
            let text_id = match decode_created_identities(&seed_resp.created)
                .unwrap()
                .as_slice()
            {
                [CreatedIdentity::RootText(tid)] => *tid,
                other => panic!("expected root text, got {other:?}"),
            };

            let joiner_count = 12usize;
            let mut join_tasks = Vec::with_capacity(joiner_count);
            for idx in 0..joiner_count {
                let join_url = url.clone();
                join_tasks.push(tokio::spawn(async move {
                    if idx % 2 == 1 {
                        tokio::task::yield_now().await;
                    }
                    let (mut socket, _) = connect_async(&join_url).await.unwrap();
                    let open = WireFrame::client_open(
                        document_id,
                        scope_id,
                        1,
                        DEFAULT_MAX_FRAME_BYTES as u64,
                        true,
                    );
                    write_frame(&mut socket, &open).await;
                    let first = read_frame(&mut socket).await;
                    assert_eq!(
                        first.frame_type,
                        FrameType::ServerOpen,
                        "ServerOpen must be the very first frame on every joiner"
                    );
                    let FramePayload::ServerOpen(server_open) = first.payload else {
                        panic!("expected ServerOpen payload");
                    };
                    (socket, first.session_id, server_open.state_hash)
                }));
            }

            let writer_task = tokio::spawn(async move {
                for step in 0..16_usize {
                    write_frame(
                        &mut writer,
                        &WireFrame::command_execute(
                            writer_id,
                            document_id,
                            scope_id,
                            10 + step as u64,
                            host_step_bytes(&Command::InsertText {
                                text_id,
                                scalar_index: step,
                                text: "x".into(),
                            }),
                            true,
                            None,
                        ),
                    )
                    .await;
                    let resp = read_frame(&mut writer).await;
                    assert_eq!(resp.frame_type, FrameType::CommandResponse);
                }
                writer
            });

            let writer = writer_task.await.unwrap();
            let final_room_hash = relay.room.read().await.state_hash().unwrap();

            for task in join_tasks {
                let (mut socket, joiner_id, open_hash) = task.await.unwrap();
                // Send a Ping after writer has finished so Pong acts as an exact fence on socket's outbound queue.
                write_frame(
                    &mut socket,
                    &WireFrame::ping(joiner_id, document_id, scope_id),
                )
                .await;
                let mut latest_hash = open_hash;
                loop {
                    let frame = read_frame(&mut socket).await;
                    match frame.payload {
                        FramePayload::PatchPush(push) => {
                            assert!(!push.change_ids.is_empty());
                            latest_hash = push.state_hash;
                        }
                        FramePayload::Pong => break,
                        other => panic!("unexpected frame while draining joiner: {other:?}"),
                    }
                }
                assert_eq!(latest_hash, final_room_hash);
            }

            drop(writer);
            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[tokio::test]
        async fn thin_session_handshake_header_mode_and_semantic_refusals_emit_valid_nacks_and_keep_session_alive(
        ) {
            let document_id = document(183);
            let scope_id = scope(183);
            let room = RelayRoom::recover(
                MemoryProvider::default(),
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let relay = WebSocketRelay::new(room).with_blocking_permits(1);
            let (server, handles, url) = serve_unlimited(relay.clone()).await;

            // 1. Handshake rejections -> InvalidHello Nack + Close.
            let mut non_zero_open = WireFrame::client_open(document_id, scope_id, 1, 1024, true);
            non_zero_open.session_id = actor(9);

            let mut null_scope_open = WireFrame::client_open(document_id, scope_id, 2, 1024, true);
            null_scope_open.scope_id = None;

            let wrong_doc_open = WireFrame::client_open(document(199), scope_id, 3, 1024, true);

            let post_handshake_first = WireFrame::read_registry_keys(
                ActorId::from_bytes([0; 16]),
                document_id,
                scope_id,
                4,
            );

            for bad_open in [
                non_zero_open,
                null_scope_open,
                wrong_doc_open,
                post_handshake_first,
            ] {
                let expected_req = bad_open.request_id;
                let (mut sock, _) = connect_async(&url).await.unwrap();
                write_frame(&mut sock, &bad_open).await;
                let nack_frame = read_frame(&mut sock).await;
                assert_eq!(nack_frame.request_id, expected_req);
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!("expected handshake Nack");
                };
                assert_eq!(nack.code, "InvalidHello");
                let close_frame = read_frame(&mut sock).await;
                assert_eq!(close_frame.frame_type, FrameType::Close);
            }
            assert_eq!(relay.room.read().await.thin_session_count(), 0);

            // 2. Open one thin session and one embedded session.
            let (mut thin, thin_id, _) = connect_thin_client(&url, document_id, scope_id).await;
            let embedded_id = actor(55);
            let mut embedded = connect_client(&url, embedded_id, document_id, scope_id).await;

            let expect_nack = |frame: WireFrame, expected_req: Option<u64>, expected_code: &str| {
                assert_eq!(frame.request_id, expected_req);
                let FramePayload::Nack(nack) = frame.payload else {
                    panic!("expected Nack({expected_code}), got {:?}", frame.payload);
                };
                assert_eq!(nack.code, expected_code);
                assert!(nack.required_state_profiles.is_empty());
                assert_eq!(nack.required_official_registry, None);
            };

            // ChangeBatch on an open thin session -> UnexpectedFrame.
            write_frame(
                &mut thin,
                &WireFrame::change_batch(thin_id, document_id, scope_id, 10, Vec::new()),
            )
            .await;
            expect_nack(read_frame(&mut thin).await, Some(10), "UnexpectedFrame");

            // CommandRequest and ReadRequest on an open embedded session -> UnexpectedFrame.
            write_frame(
                &mut embedded,
                &WireFrame::command_undo(embedded_id, document_id, scope_id, 11),
            )
            .await;
            expect_nack(read_frame(&mut embedded).await, Some(11), "UnexpectedFrame");

            write_frame(
                &mut embedded,
                &WireFrame::read_registry_keys(embedded_id, document_id, scope_id, 12),
            )
            .await;
            expect_nack(read_frame(&mut embedded).await, Some(12), "UnexpectedFrame");

            // CommandRequest and ReadRequest with request_id: None on a thin session -> UnexpectedFrame.
            let mut cmd_no_req = WireFrame::command_undo(thin_id, document_id, scope_id, 13);
            cmd_no_req.request_id = None;
            write_frame(&mut thin, &cmd_no_req).await;
            expect_nack(read_frame(&mut thin).await, None, "UnexpectedFrame");

            let mut read_no_req = WireFrame::read_registry_keys(thin_id, document_id, scope_id, 14);
            read_no_req.request_id = None;
            write_frame(&mut thin, &read_no_req).await;
            expect_nack(read_frame(&mut thin).await, None, "UnexpectedFrame");

            // Mismatched session_id -> SessionMismatch.
            write_frame(
                &mut thin,
                &WireFrame::command_undo(actor(99), document_id, scope_id, 15),
            )
            .await;
            expect_nack(read_frame(&mut thin).await, Some(15), "SessionMismatch");

            // Mismatched document_id / scope_id -> DocumentScopeMismatch.
            write_frame(
                &mut thin,
                &WireFrame::command_undo(thin_id, document(199), scope_id, 16),
            )
            .await;
            expect_nack(
                read_frame(&mut thin).await,
                Some(16),
                "DocumentScopeMismatch",
            );

            write_frame(
                &mut thin,
                &WireFrame::read_registry_keys(thin_id, document_id, scope(199), 17),
            )
            .await;
            expect_nack(
                read_frame(&mut thin).await,
                Some(17),
                "DocumentScopeMismatch",
            );

            // Malformed command_bytes -> Codec.
            write_frame(
                &mut thin,
                &WireFrame::command_execute(
                    thin_id,
                    document_id,
                    scope_id,
                    18,
                    vec![0xff],
                    true,
                    None,
                ),
            )
            .await;
            expect_nack(read_frame(&mut thin).await, Some(18), "Codec");

            // Out-of-range DeleteText -> InvalidRange.
            write_frame(
                &mut thin,
                &WireFrame::command_execute(
                    thin_id,
                    document_id,
                    scope_id,
                    19,
                    host_step_bytes(&Command::DeleteText {
                        text_id: TextId::from_bytes([77; 16]),
                        start_scalar: 0,
                        end_scalar: 5,
                    }),
                    true,
                    None,
                ),
            )
            .await;
            expect_nack(read_frame(&mut thin).await, Some(19), "InvalidRange");

            // Unknown TextId in ReadRequest::Query -> InvalidRange; unknown query tag -> Structural.
            write_frame(
                &mut thin,
                &WireFrame::read_query(
                    thin_id,
                    document_id,
                    scope_id,
                    20,
                    encode_read_query(&ReadQuery::Text(TextId::from_bytes([77; 16]))).unwrap(),
                ),
            )
            .await;
            expect_nack(read_frame(&mut thin).await, Some(20), "InvalidRange");

            write_frame(
                &mut thin,
                &WireFrame::read_query(
                    thin_id,
                    document_id,
                    scope_id,
                    21,
                    encode(&CborValue::Array(vec![CborValue::Int(99)])).unwrap(),
                ),
            )
            .await;
            expect_nack(read_frame(&mut thin).await, Some(21), "Structural");

            // AppendRegistryDefinitions naming an unexecuted profile "unknown.profile" ->
            // InvalidComponentDefinition (never bare UnsupportedStateProfile!).
            write_frame(
                &mut thin,
                &WireFrame::command_execute(
                    thin_id,
                    document_id,
                    scope_id,
                    22,
                    host_step_bytes(&Command::AppendRegistryDefinitions {
                        definitions: vec![unknown_profile_manifest()],
                    }),
                    false,
                    None,
                ),
            )
            .await;
            expect_nack(
                read_frame(&mut thin).await,
                Some(22),
                "InvalidComponentDefinition",
            );

            // Exhausted blocking_permits -> BlockingCapacityExhausted; releasing recovers session.
            let held_permit = relay
                .blocking_permits
                .clone()
                .try_acquire_owned()
                .expect("single blocking permit available");
            write_frame(
                &mut thin,
                &WireFrame::command_execute(
                    thin_id,
                    document_id,
                    scope_id,
                    23,
                    host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                ),
            )
            .await;
            expect_nack(
                read_frame(&mut thin).await,
                Some(23),
                "BlockingCapacityExhausted",
            );
            drop(held_permit);

            write_frame(
                &mut thin,
                &WireFrame::command_execute(
                    thin_id,
                    document_id,
                    scope_id,
                    24,
                    host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                ),
            )
            .await;
            let ok_frame = read_frame(&mut thin).await;
            assert_eq!(ok_frame.request_id, Some(24));
            let FramePayload::CommandResponse(ok_resp) = ok_frame.payload else {
                panic!("expected CommandResponse after permit release");
            };
            assert!(ok_resp.change_id.is_some());

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[tokio::test]
        async fn slow_thin_consumer_receives_slow_consumer_nack_and_close_and_cleans_up_room_session(
        ) {
            use std::pin::Pin;
            use std::sync::atomic::AtomicBool;
            use std::task::{Context, Poll, Waker};
            use tokio::io::ReadBuf;

            struct PausableWriteStream {
                inner: TcpStream,
                paused: Arc<AtomicBool>,
                write_waker: Arc<SyncMutex<Option<Waker>>>,
            }

            impl AsyncRead for PausableWriteStream {
                fn poll_read(
                    mut self: Pin<&mut Self>,
                    cx: &mut Context<'_>,
                    buf: &mut ReadBuf<'_>,
                ) -> Poll<std::io::Result<()>> {
                    Pin::new(&mut self.inner).poll_read(cx, buf)
                }
            }

            impl AsyncWrite for PausableWriteStream {
                fn poll_write(
                    mut self: Pin<&mut Self>,
                    cx: &mut Context<'_>,
                    buf: &[u8],
                ) -> Poll<std::io::Result<usize>> {
                    if self.paused.load(Ordering::Acquire) {
                        *self.write_waker.lock().unwrap() = Some(cx.waker().clone());
                        return Poll::Pending;
                    }
                    Pin::new(&mut self.inner).poll_write(cx, buf)
                }

                fn poll_flush(
                    mut self: Pin<&mut Self>,
                    cx: &mut Context<'_>,
                ) -> Poll<std::io::Result<()>> {
                    if self.paused.load(Ordering::Acquire) {
                        *self.write_waker.lock().unwrap() = Some(cx.waker().clone());
                        return Poll::Pending;
                    }
                    Pin::new(&mut self.inner).poll_flush(cx)
                }

                fn poll_shutdown(
                    mut self: Pin<&mut Self>,
                    cx: &mut Context<'_>,
                ) -> Poll<std::io::Result<()>> {
                    Pin::new(&mut self.inner).poll_shutdown(cx)
                }
            }

            let document_id = document(184);
            let scope_id = scope(184);
            let room = RelayRoom::recover(
                MemoryProvider::default(),
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let relay = WebSocketRelay::new(room).with_outbound_queue_frames(1);

            let paused = Arc::new(AtomicBool::new(false));
            let write_waker: Arc<SyncMutex<Option<Waker>>> = Arc::new(SyncMutex::new(None));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());

            let relay_server = relay.clone();
            let paused_server = Arc::clone(&paused);
            let waker_server = Arc::clone(&write_waker);
            let server = tokio::spawn(async move {
                // First connection: T_writer (unthrottled).
                let (writer_tcp, _) = listener.accept().await.unwrap();
                let relay_writer = relay_server.clone();
                let writer_handle = tokio::spawn(async move {
                    let ws = accept_async(writer_tcp).await.unwrap();
                    let _ = relay_writer.handle_socket(ws).await;
                });

                // Second connection: T_slow (write-pausable to simulate zero TCP window).
                let (slow_tcp, _) = listener.accept().await.unwrap();
                let slow_stream = PausableWriteStream {
                    inner: slow_tcp,
                    paused: paused_server,
                    write_waker: waker_server,
                };
                let slow_handle = tokio::spawn(async move {
                    let ws = accept_async(slow_stream).await.unwrap();
                    let _ = relay_server.handle_socket(ws).await;
                });

                let _ = (writer_handle.await, slow_handle.await);
            });

            let (mut t_writer, writer_id, _) =
                connect_thin_client(&url, document_id, scope_id).await;
            let (mut t_slow, slow_id, _) = connect_thin_client(&url, document_id, scope_id).await;
            assert!(relay.room.read().await.has_thin_session(slow_id));

            // T_slow stops reading (backpressuring its socket writes) while T_writer commits 3 changes.
            paused.store(true, Ordering::Release);
            for req_id in 2..=4 {
                write_frame(
                    &mut t_writer,
                    &WireFrame::command_execute(
                        writer_id,
                        document_id,
                        scope_id,
                        req_id,
                        host_step_bytes(&Command::CreateRootText),
                        true,
                        None,
                    ),
                )
                .await;
                let resp = read_frame(&mut t_writer).await;
                assert_eq!(resp.frame_type, FrameType::CommandResponse);
            }
            // Fence on T_writer so the 3rd commit's post-response broadcast_commit_fanout has completed.
            write_frame(
                &mut t_writer,
                &WireFrame::ping(writer_id, document_id, scope_id),
            )
            .await;
            assert_eq!(read_frame(&mut t_writer).await.frame_type, FrameType::Pong);

            assert!(
                !relay.room.read().await.has_thin_session(slow_id),
                "close_slow_consumer must immediately clean up the room thin session"
            );
            assert!(relay.room.read().await.has_thin_session(writer_id));

            // Resume socket drains so T_slow's writer flushes the terminal SlowConsumer Nack + Close.
            paused.store(false, Ordering::Release);
            if let Some(waker) = write_waker.lock().unwrap().take() {
                waker.wake();
            }

            let mut saw_slow_nack = false;
            let mut saw_close = false;
            while let Some(Ok(message)) = t_slow.next().await {
                if let Message::Binary(bytes) = message {
                    let frame = WireFrame::decode(&bytes).unwrap();
                    match frame.payload {
                        FramePayload::Nack(nack) if nack.code == "SlowConsumer" => {
                            saw_slow_nack = true;
                        }
                        FramePayload::Close => {
                            saw_close = true;
                            break;
                        }
                        FramePayload::PatchPush(_) => {}
                        other => panic!("unexpected frame on slow consumer: {other:?}"),
                    }
                }
            }
            assert!(saw_slow_nack, "expected SlowConsumer Nack on t_slow");
            assert!(saw_close, "expected Close frame on t_slow");

            drop(t_writer);
            server.abort();
        }

        #[tokio::test]
        async fn duplicate_client_hello_against_live_thin_or_embedded_session_receives_invalid_hello_nack_and_close(
        ) {
            let document_id = document(185);
            let scope_id = scope(185);
            let relay = test_relay(document_id, scope_id).await;
            let (server, handles, url) = serve_unlimited(relay.clone()).await;

            // 1. Live embedded session E1 (no changes submitted) and live thin session T1.
            let e1_actor_id = actor(88);
            let mut e1 = connect_client(&url, e1_actor_id, document_id, scope_id).await;
            let (mut t1, t1_actor_id, _) = connect_thin_client(&url, document_id, scope_id).await;
            assert_ne!(t1_actor_id, e1_actor_id);

            // 2. Third socket sends ClientHello colliding with live thin session T1, and fourth
            // socket sends ClientHello colliding with live embedded session E1.
            for (colliding_id, req_id) in [(t1_actor_id, 301u64), (e1_actor_id, 302u64)] {
                let (mut dup_sock, _) = connect_async(&url).await.unwrap();
                let mut dup_hello = WireFrame::client_hello(
                    colliding_id,
                    document_id,
                    scope_id,
                    1024 * 1024,
                    official_registry(),
                );
                dup_hello.request_id = Some(req_id);
                write_frame(&mut dup_sock, &dup_hello).await;

                let nack_frame = read_frame(&mut dup_sock).await;
                assert_eq!(nack_frame.session_id, colliding_id);
                assert_eq!(nack_frame.request_id, Some(req_id));
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!(
                        "expected InvalidHello Nack on duplicate ClientHello, got {:?}",
                        nack_frame.payload
                    );
                };
                assert_eq!(nack.code, "InvalidHello");

                let close_frame = read_frame(&mut dup_sock).await;
                assert_eq!(close_frame.frame_type, FrameType::Close);
                assert_eq!(close_frame.session_id, colliding_id);
            }

            // 3. E1 and T1 remain alive and continue serving requests and fan-out.
            write_frame(
                &mut e1,
                &WireFrame::ping(e1_actor_id, document_id, scope_id),
            )
            .await;
            assert_eq!(read_frame(&mut e1).await.frame_type, FrameType::Pong);

            write_frame(
                &mut t1,
                &WireFrame::read_registry_keys(t1_actor_id, document_id, scope_id, 401),
            )
            .await;
            let reg_resp = read_frame(&mut t1).await;
            assert_eq!(reg_resp.request_id, Some(401));
            assert_eq!(reg_resp.frame_type, FrameType::ReadResponse);

            write_frame(
                &mut t1,
                &WireFrame::command_execute(
                    t1_actor_id,
                    document_id,
                    scope_id,
                    402,
                    host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                ),
            )
            .await;
            let cmd_resp = read_frame(&mut t1).await;
            assert_eq!(cmd_resp.request_id, Some(402));
            assert_eq!(cmd_resp.frame_type, FrameType::CommandResponse);

            let fanout_batch = read_frame(&mut e1).await;
            assert_eq!(fanout_batch.frame_type, FrameType::ChangeBatch);
            assert_eq!(fanout_batch.session_id, t1_actor_id);

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[tokio::test]
        async fn relay_error_nack_frame_falls_back_to_rejected_for_non_negotiable_artifact_kind() {
            let document_id = document(186);
            let scope_id = scope(186);
            let relay = test_relay(document_id, scope_id).await;
            let sample_req = WireFrame::read_registry_keys(actor(91), document_id, scope_id, 500);
            let non_negotiable_err =
                RelayError::CommandRejected(CollabError::UnsupportedArtifactVersion {
                    artifact: ArtifactKind::TextAnchor,
                    requested: 99,
                    supported: &[1],
                });
            let nack_frame = relay.relay_error_nack_frame(&sample_req, &non_negotiable_err);
            let encoded = nack_frame
                .encode()
                .expect("non-negotiable ArtifactKind Nack must encode cleanly");
            let decoded = WireFrame::decode(&encoded).unwrap();
            let FramePayload::Nack(decoded_nack) = decoded.payload else {
                panic!("expected Nack payload");
            };
            assert_eq!(decoded_nack.code, "Rejected");
            assert_eq!(decoded_nack.artifact, None);
            assert!(decoded_nack.offered_versions.is_empty());
            assert!(decoded_nack.supported_versions.is_empty());

            let empty_supported_err =
                RelayError::CommandRejected(CollabError::UnsupportedArtifactVersion {
                    artifact: ArtifactKind::ChangeBody,
                    requested: 99,
                    supported: &[],
                });
            let empty_nack_frame = relay.relay_error_nack_frame(&sample_req, &empty_supported_err);
            let empty_encoded = empty_nack_frame
                .encode()
                .expect("empty supported versions Nack must fall back to Rejected and encode");
            let FramePayload::Nack(empty_decoded_nack) =
                WireFrame::decode(&empty_encoded).unwrap().payload
            else {
                panic!("expected Nack payload");
            };
            assert_eq!(empty_decoded_nack.code, "Rejected");
            assert_eq!(empty_decoded_nack.artifact, None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn embedded_only_submit_deferred_skips_state_hash_and_patches_and_async_snapshot_runs_outside_room_lock(
        ) {
            #[derive(Clone)]
            struct GatedSnapshotProvider {
                inner: MemoryProvider,
                cas_entered: Arc<tokio::sync::Notify>,
                cas_gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
            }

            impl DurableDocumentStore for GatedSnapshotProvider {
                fn append_batch(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    changes: &[Vec<u8>],
                ) -> collab_provider::ProviderResult<collab_provider::AppendReceipt>
                {
                    self.inner.append_batch(document_id, scope_id, changes)
                }

                fn append_validated_batch(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    changes: &[Arc<collab_history::ChangeRecord>],
                ) -> collab_provider::ProviderResult<collab_provider::AppendReceipt>
                {
                    self.inner
                        .append_validated_batch(document_id, scope_id, changes)
                }

                fn load_actor_range(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    actor_id: ActorId,
                    start_sequence: u64,
                    end_sequence: u64,
                ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
                    self.inner.load_actor_range(
                        document_id,
                        scope_id,
                        actor_id,
                        start_sequence,
                        end_sequence,
                    )
                }

                fn load_by_ids(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    change_ids: &[ChangeId],
                ) -> collab_provider::ProviderResult<Vec<collab_provider::StoredChange>>
                {
                    self.inner.load_by_ids(document_id, scope_id, change_ids)
                }

                fn load_after_cursor(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    cursor: Option<u64>,
                    limit: usize,
                ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
                    self.inner
                        .load_after_cursor(document_id, scope_id, cursor, limit)
                }

                fn read_latest_snapshot(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> collab_provider::ProviderResult<Option<collab_provider::SnapshotRecord>>
                {
                    self.inner.read_latest_snapshot(document_id, scope_id)
                }

                fn compare_and_swap_snapshot(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    expected_generation: u64,
                    snapshot: collab_provider::SnapshotRecord,
                ) -> collab_provider::ProviderResult<bool> {
                    self.cas_entered.notify_waiters();
                    let (lock, cvar) = &*self.cas_gate;
                    let mut open = lock.lock().unwrap();
                    while !*open {
                        open = cvar.wait(open).unwrap();
                    }
                    self.inner.compare_and_swap_snapshot(
                        document_id,
                        scope_id,
                        expected_generation,
                        snapshot,
                    )
                }

                fn list_scopes(
                    &self,
                    document_id: DocumentId,
                ) -> collab_provider::ProviderResult<Vec<ScopeId>> {
                    self.inner.list_scopes(document_id)
                }

                fn health_check(
                    &self,
                ) -> collab_provider::ProviderResult<collab_provider::ProviderHealth>
                {
                    self.inner.health_check()
                }

                fn read_scope_lineage(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> collab_provider::ProviderResult<collab_provider::ScopeLineage>
                {
                    self.inner.read_scope_lineage(document_id, scope_id)
                }

                fn record_scope_predecessor(
                    &self,
                    record: collab_provider::ScopePredecessorRecord,
                ) -> collab_provider::ProviderResult<()> {
                    self.inner.record_scope_predecessor(record)
                }

                fn seal_scope(
                    &self,
                    record: collab_provider::ScopeSealRecord,
                ) -> collab_provider::ProviderResult<()> {
                    self.inner.seal_scope(record)
                }
            }

            let document_id = document(187);
            let scope_id = scope(187);
            let cas_entered = Arc::new(tokio::sync::Notify::new());
            let cas_gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let provider = GatedSnapshotProvider {
                inner: MemoryProvider::default(),
                cas_entered: Arc::clone(&cas_entered),
                cas_gate: Arc::clone(&cas_gate),
            };
            let room = RelayRoom::recover(
                provider.clone(),
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig {
                    recovery_page_limit: 16,
                    snapshot_every_changes: 2,
                    compact_after_snapshot: true,
                    refuse_conflicting_definitions: false,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            let relay = WebSocketRelay::new(room);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let relay_srv = relay.clone();
            let server = tokio::spawn(async move {
                for _ in 0..2 {
                    let (stream, _) = listener.accept().await.unwrap();
                    let ws = accept_async(stream).await.unwrap();
                    let r = relay_srv.clone();
                    tokio::spawn(async move {
                        let _ = r.handle_socket(ws).await;
                    });
                }
            });

            let mut client_a = connect_client(&url, actor(188), document_id, scope_id).await;
            let mut client_b = connect_client(&url, actor(189), document_id, scope_id).await;

            let mut author = DocumentRuntime::new(document_id, scope_id, actor(190));
            let c1 = author.seed_root_text("hello").unwrap();
            let text_id = root_text_id(&c1);
            let c2 = author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[collab_types::Command::InsertText {
                        text_id,
                        scalar_index: 5,
                        text: " world".into(),
                    }],
                )
                .unwrap();
            let c3 = author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[collab_types::Command::InsertText {
                        text_id,
                        scalar_index: 11,
                        text: "!".into(),
                    }],
                )
                .unwrap();

            let cas_notified = cas_entered.notified();
            tokio::pin!(cas_notified);

            write_frame(
                &mut client_a,
                &WireFrame::change_batch(
                    actor(188),
                    document_id,
                    scope_id,
                    1,
                    vec![c1.outbound_change.clone()],
                ),
            )
            .await;
            assert_eq!(read_frame(&mut client_a).await.frame_type, FrameType::Ack);
            assert_eq!(
                read_frame(&mut client_b).await.frame_type,
                FrameType::ChangeBatch
            );

            // Submit c2: crosses snapshot_every_changes == 2. Ack + fanout must arrive BEFORE
            // compare_and_swap_snapshot is released!
            write_frame(
                &mut client_a,
                &WireFrame::change_batch(
                    actor(188),
                    document_id,
                    scope_id,
                    2,
                    vec![c2.outbound_change.clone()],
                ),
            )
            .await;
            let ack_c2 = tokio::time::timeout(Duration::from_secs(2), read_frame(&mut client_a))
                .await
                .expect("ChangeBatch Ack must return before slow async snapshot CAS completes");
            assert_eq!(ack_c2.frame_type, FrameType::Ack);
            let fanout_c2 = tokio::time::timeout(Duration::from_secs(2), read_frame(&mut client_b))
                .await
                .expect("ChangeBatch fanout must arrive before slow async snapshot CAS completes");
            assert_eq!(fanout_c2.frame_type, FrameType::ChangeBatch);

            tokio::time::timeout(Duration::from_secs(2), &mut cas_notified)
                .await
                .expect("background snapshot persist must enter compare_and_swap_snapshot");

            // While snapshot CAS is STILL blocked, submit c3 concurrently and prove room lock is free
            // and snapshot_cache was never populated by embedded-only submits!
            write_frame(
                &mut client_a,
                &WireFrame::change_batch(
                    actor(188),
                    document_id,
                    scope_id,
                    3,
                    vec![c3.outbound_change.clone()],
                ),
            )
            .await;
            let ack_c3 = tokio::time::timeout(Duration::from_secs(2), read_frame(&mut client_a))
                .await
                .expect("tail submit c3 must proceed while snapshot CAS is blocked");
            assert_eq!(ack_c3.frame_type, FrameType::Ack);
            let fanout_c3 = tokio::time::timeout(Duration::from_secs(2), read_frame(&mut client_b))
                .await
                .expect("tail fanout c3 must proceed while snapshot CAS is blocked");
            assert_eq!(fanout_c3.frame_type, FrameType::ChangeBatch);
            assert!(
                !relay.room.read().await.runtime().has_cached_snapshot(),
                "embedded-only submits must not populate snapshot_cache inside room lock"
            );

            // Release gated snapshot CAS and verify partial compaction kept c3 and exact state.
            {
                let (lock, cvar) = &*cas_gate;
                *lock.lock().unwrap() = true;
                cvar.notify_all();
            }
            for _ in 0..200 {
                if relay.room.read().await.snapshot_generation() == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            {
                let room = relay.room.read().await;
                assert_eq!(room.snapshot_generation(), 1);
                assert!(!room
                    .runtime()
                    .graph()
                    .accepted()
                    .contains_key(&c1.change_id));
                assert!(!room
                    .runtime()
                    .graph()
                    .accepted()
                    .contains_key(&c2.change_id));
                assert!(room
                    .runtime()
                    .graph()
                    .accepted()
                    .contains_key(&c3.change_id));
                assert_eq!(room.runtime().visible_text(text_id), "hello world!");
                assert_eq!(room.state_hash().unwrap(), author.state_hash().unwrap());
            }

            server.abort();
        }

        #[tokio::test]
        async fn accept_socket_enforces_prebuffer_websocket_config_and_handshake_deadline() {
            let document_id = document(191);
            let scope_id = scope(191);
            let relay = test_relay(document_id, scope_id)
                .await
                .with_max_frame_bytes(1024)
                .with_handshake_timeout(Duration::from_millis(80));

            let cfg = relay.websocket_config();
            assert_eq!(cfg.max_message_size, Some(1024));
            assert_eq!(cfg.max_frame_size, Some(1024));
            assert_eq!(DEFAULT_OUTBOUND_QUEUE_BYTES, 8 * 1024 * 1024);
            assert_eq!(DEFAULT_HANDSHAKE_TIMEOUT, Duration::from_secs(10));
            assert_eq!(DEFAULT_HEARTBEAT_INTERVAL, Duration::from_secs(20));
            assert_eq!(DEFAULT_IDLE_TIMEOUT, Duration::from_secs(60));
            assert_eq!(DEFAULT_PRESENCE_BURST, 16);
            assert_eq!(DEFAULT_PRESENCE_PER_SECOND, 20);
            assert_eq!(MIN_PEER_MAX_FRAME_BYTES, 512);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let url = format!("ws://{addr}");
            let relay_srv = relay.clone();
            let server = tokio::spawn(async move {
                let mut outcomes = Vec::new();
                for _ in 0..3 {
                    let (stream, _) = listener.accept().await.unwrap();
                    outcomes.push(relay_srv.accept_socket(stream).await);
                }
                outcomes
            });

            // 1. Stalled raw TCP socket (never sends HTTP upgrade) times out at handshake_timeout.
            let _raw_tcp = TcpStream::connect(addr).await.unwrap();
            tokio::time::sleep(Duration::from_millis(120)).await;

            // 2. Upgraded WebSocket that never sends ClientHello times out at handshake_timeout.
            let (mut idle_ws, _) = connect_async(&url).await.unwrap();
            let closed_msg = tokio::time::timeout(Duration::from_secs(1), idle_ws.next())
                .await
                .expect("handshake deadline must close stalled post-upgrade socket");
            assert!(
                closed_msg.is_none()
                    || matches!(closed_msg, Some(Ok(Message::Close(_))) | Some(Err(_)))
            );

            // 3. Oversized binary frame (> 1024 bytes) rejected at tungstenite framing layer.
            let (mut over_ws, _) = connect_async(&url).await.unwrap();
            let _ = over_ws.send(Message::Binary(vec![0xa0; 2048])).await;
            let over_outcome = tokio::time::timeout(Duration::from_secs(1), over_ws.next())
                .await
                .expect("oversized frame must terminate socket promptly");
            assert!(
                over_outcome.is_none()
                    || matches!(over_outcome, Some(Ok(Message::Close(_))) | Some(Err(_)))
            );

            let outcomes = tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .expect("accept_socket tasks must complete")
                .unwrap();
            assert!(outcomes.iter().all(Result::is_err));
        }

        #[tokio::test]
        async fn websocket_control_frames_heartbeats_pong_tolerance_and_idle_timeout_evict_zombie_sessions(
        ) {
            let document_id = document(192);
            let scope_id = scope(192);
            let relay = test_relay(document_id, scope_id)
                .await
                .with_heartbeat_interval(Duration::from_millis(40))
                .with_idle_timeout(Duration::from_millis(180));

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let relay_srv = relay.clone();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                relay_srv.accept_socket(stream).await
            });

            let (mut ws, _) = connect_async(&url).await.unwrap();
            // Send WS Ping and Pong BEFORE ClientHello: must be tolerated and answered cleanly.
            ws.send(Message::Ping(b"pre-hello".to_vec())).await.unwrap();
            ws.send(Message::Pong(b"pre-pong".to_vec())).await.unwrap();

            let mut client_hello = WireFrame::client_hello(
                actor(192),
                document_id,
                scope_id,
                1024 * 1024,
                official_registry(),
            );
            client_hello.request_id = Some(1);
            ws.send(Message::Binary(client_hello.encode().unwrap()))
                .await
                .unwrap();

            let mut saw_pre_pong = false;
            let server_hello = loop {
                match tokio::time::timeout(Duration::from_secs(1), ws.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap()
                {
                    Message::Pong(payload) => {
                        if payload == b"pre-hello" {
                            saw_pre_pong = true;
                        }
                    }
                    Message::Binary(bytes) => break WireFrame::decode(&bytes).unwrap(),
                    other => panic!("unexpected pre-hello message: {other:?}"),
                }
            };
            assert!(saw_pre_pong, "server must reply to pre-hello WS Ping");
            assert_eq!(server_hello.frame_type, FrameType::ServerHello);

            // Set presence so we can verify idle eviction removes both session and presence.
            write_frame(
                &mut ws,
                &WireFrame::presence_update(actor(192), document_id, scope_id, 1, b"live".to_vec()),
            )
            .await;

            // Wait for server heartbeat WireFrame::Ping and reply with WireFrame::Pong + WS Ping.
            let heartbeat = tokio::time::timeout(Duration::from_secs(1), read_frame(&mut ws))
                .await
                .expect("server must emit periodic heartbeat Ping frame");
            assert_eq!(heartbeat.frame_type, FrameType::Ping);

            let pong_frame = WireFrame {
                protocol_version: WIRE_PROTOCOL_VERSION,
                frame_type: FrameType::Pong,
                session_id: actor(192),
                document_id,
                scope_id: Some(scope_id),
                request_id: heartbeat.request_id,
                payload: FramePayload::Pong,
                checksum: None,
            };
            write_frame(&mut ws, &pong_frame).await;
            ws.send(Message::Ping(b"post-hello".to_vec()))
                .await
                .unwrap();
            ws.send(Message::Pong(Vec::new())).await.unwrap();

            // Prove FramePayload::Pong did NOT trigger an UnexpectedFrame Nack: send a Ping and read
            // until our Pong arrives (any Nack would fail here).
            let mut ping_req = WireFrame::ping(actor(192), document_id, scope_id);
            ping_req.request_id = Some(77);
            write_frame(&mut ws, &ping_req).await;
            loop {
                match tokio::time::timeout(Duration::from_secs(1), ws.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap()
                {
                    Message::Pong(_) => {}
                    Message::Binary(bytes) => {
                        let f = WireFrame::decode(&bytes).unwrap();
                        assert_ne!(
                            f.frame_type,
                            FrameType::Nack,
                            "FramePayload::Pong must not produce UnexpectedFrame Nack"
                        );
                        if f.frame_type == FrameType::Pong && f.request_id == Some(77) {
                            break;
                        }
                    }
                    other => panic!("unexpected message: {other:?}"),
                }
            }
            assert!(relay.presence_for(actor(192)).await.is_some());

            // Now stop sending completely so idle_timeout (180ms) evicts the session.
            let _ = tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .expect("idle session must be evicted by idle_timeout");
            assert!(!relay.sessions.lock().unwrap().contains_key(&actor(192)));
            assert!(relay.presence_for(actor(192)).await.is_none());
        }

        #[tokio::test]
        async fn byte_bounded_outbound_queue_and_peer_max_frame_bytes_chunking_and_enforcement() {
            let document_id = document(193);
            let scope_id = scope(193);

            // Part A: Reject ClientHello / ClientOpen with max_frame_bytes < MIN_PEER_MAX_FRAME_BYTES (512).
            let relay_min = test_relay(document_id, scope_id).await;
            let (srv_min, url_min) = serve_two_connections(relay_min).await;
            let (mut ws_small_hello, _) = connect_async(&url_min).await.unwrap();
            write_frame(
                &mut ws_small_hello,
                &WireFrame::client_hello(
                    actor(193),
                    document_id,
                    scope_id,
                    511,
                    official_registry(),
                ),
            )
            .await;
            let nack_hello = read_frame(&mut ws_small_hello).await;
            let FramePayload::Nack(nack_h) = nack_hello.payload else {
                panic!("expected InvalidHello Nack");
            };
            assert_eq!(nack_h.code, "InvalidHello");
            assert_eq!(
                read_frame(&mut ws_small_hello).await.frame_type,
                FrameType::Close
            );

            let (mut ws_small_open, _) = connect_async(&url_min).await.unwrap();
            write_frame(
                &mut ws_small_open,
                &WireFrame::client_open(document_id, scope_id, 1, 256, false),
            )
            .await;
            let nack_open = read_frame(&mut ws_small_open).await;
            let FramePayload::Nack(nack_o) = nack_open.payload else {
                panic!("expected InvalidHello Nack");
            };
            assert_eq!(nack_o.code, "InvalidHello");
            assert_eq!(
                read_frame(&mut ws_small_open).await.frame_type,
                FrameType::Close
            );
            srv_min.abort();

            // Part B: Peer max_frame_bytes ChangeBatch splitting & thin ReadResponse LimitExceeded Nack.
            let relay_chunk = test_relay(document_id, scope_id)
                .await
                .with_outbound_queue_bytes(16 * 1024);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url_chunk = format!("ws://{}", listener.local_addr().unwrap());
            let relay_srv = relay_chunk.clone();
            let srv_chunk = tokio::spawn(async move {
                for _ in 0..3 {
                    let (stream, _) = listener.accept().await.unwrap();
                    let r = relay_srv.clone();
                    tokio::spawn(async move {
                        let _ = r.accept_socket(stream).await;
                    });
                }
            });

            let mut sender_client =
                connect_client(&url_chunk, actor(194), document_id, scope_id).await;

            // Peer advertises max_frame_bytes = 560: single changes (~260B) fit, combined 3 changes (~850B) must split!
            let (mut constrained_peer, _) = connect_async(&url_chunk).await.unwrap();
            let mut peer_hello = WireFrame::client_hello(
                actor(195),
                document_id,
                scope_id,
                560,
                official_registry(),
            );
            peer_hello.request_id = Some(1);
            write_frame(&mut constrained_peer, &peer_hello).await;
            assert_eq!(
                read_frame(&mut constrained_peer).await.frame_type,
                FrameType::ServerHello
            );

            // Thin client advertises max_frame_bytes = 560 (< ServerOpen ~2600B) -> rejected with InvalidHello Nack + Close!
            let (mut constrained_thin, _) = connect_async(&url_chunk).await.unwrap();
            write_frame(
                &mut constrained_thin,
                &WireFrame::client_open(document_id, scope_id, 1, 560, false),
            )
            .await;
            let open_resp = read_frame(&mut constrained_thin).await;
            assert_eq!(open_resp.frame_type, FrameType::Nack);
            assert_eq!(
                read_frame(&mut constrained_thin).await.frame_type,
                FrameType::Close
            );
            drop(constrained_thin);

            let mut author = DocumentRuntime::new(document_id, scope_id, actor(196));
            let c1 = author.seed_root_text(&"a".repeat(120)).unwrap();
            let text_id = root_text_id(&c1);
            let c2 = author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 120,
                        text: "b".repeat(120),
                    }],
                )
                .unwrap();
            let c3 = author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 240,
                        text: "c".repeat(120),
                    }],
                )
                .unwrap();

            write_frame(
                &mut sender_client,
                &WireFrame::change_batch(
                    actor(194),
                    document_id,
                    scope_id,
                    2,
                    vec![
                        c1.outbound_change.clone(),
                        c2.outbound_change.clone(),
                        c3.outbound_change.clone(),
                    ],
                ),
            )
            .await;
            assert_eq!(
                read_frame(&mut sender_client).await.frame_type,
                FrameType::Ack
            );

            let mut received_changes = Vec::new();
            let mut batch_frames = 0usize;
            while received_changes.len() < 3 {
                let raw =
                    match tokio::time::timeout(Duration::from_secs(2), constrained_peer.next())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap()
                    {
                        Message::Binary(bytes) => bytes,
                        other => panic!("expected binary ChangeBatch, got {other:?}"),
                    };
                assert!(
                    raw.len() <= 560,
                    "outbound frame len {} exceeded peer max_frame_bytes 560",
                    raw.len()
                );
                let decoded = WireFrame::decode(&raw).unwrap();
                let FramePayload::ChangeBatch { changes } = decoded.payload else {
                    panic!("expected ChangeBatch");
                };
                batch_frames += 1;
                received_changes.extend(changes);
            }
            assert!(
                batch_frames >= 2,
                "3 changes exceeding 560B combined must split into >= 2 ChangeBatch frames"
            );
            assert_eq!(received_changes.len(), 3);
            let mut peer_replica = DocumentRuntime::new(document_id, scope_id, actor(197));
            for change in &received_changes {
                peer_replica.apply_change_deferred_hash(change).unwrap();
            }
            assert_eq!(
                peer_replica.state_hash().unwrap(),
                author.state_hash().unwrap()
            );

            // Single change exceeding constrained_peer's 560B limit closes constrained_peer with LimitExceeded Nack + Close!
            let mut big_author = author.clone();
            let c4 = big_author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 360,
                        text: "d".repeat(5000),
                    }],
                )
                .unwrap();

            write_frame(
                &mut sender_client,
                &WireFrame::change_batch(
                    actor(194),
                    document_id,
                    scope_id,
                    3,
                    vec![c4.outbound_change.clone()],
                ),
            )
            .await;
            assert_eq!(
                read_frame(&mut sender_client).await.frame_type,
                FrameType::Ack
            );
            let peer_limit_nack = read_frame(&mut constrained_peer).await;
            let FramePayload::Nack(peer_nack) = peer_limit_nack.payload else {
                panic!("expected LimitExceeded Nack for unchunkable oversized single change");
            };
            assert_eq!(peer_nack.code, "LimitExceeded");
            assert_eq!(
                read_frame(&mut constrained_peer).await.frame_type,
                FrameType::Close
            );

            // Open fresh thin client with max_frame_bytes = 4096 (ServerOpen ~2600B fits) and request the 5360-char TextView (> 4096B).
            let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url2 = format!("ws://{}", listener2.local_addr().unwrap());
            let r2 = relay_chunk.clone();
            let srv2 = tokio::spawn(async move {
                let (stream, _) = listener2.accept().await.unwrap();
                let _ = r2.accept_socket(stream).await;
            });
            let (mut thin2, _) = connect_async(&url2).await.unwrap();
            write_frame(
                &mut thin2,
                &WireFrame::client_open(document_id, scope_id, 10, 4096, false),
            )
            .await;
            let open2 = read_frame(&mut thin2).await;
            assert_eq!(open2.frame_type, FrameType::ServerOpen);
            let query_bytes = encode_read_query(&ReadQuery::Text(text_id)).unwrap();
            write_frame(
                &mut thin2,
                &WireFrame::read_query(open2.session_id, document_id, scope_id, 11, query_bytes),
            )
            .await;
            let Some(Ok(Message::Binary(resp_raw))) = thin2.next().await else {
                panic!("expected binary Nack response");
            };
            assert!(resp_raw.len() <= 4096);
            let resp_frame = WireFrame::decode(&resp_raw).unwrap();
            assert_eq!(resp_frame.request_id, Some(11));
            let FramePayload::Nack(limit_nack) = resp_frame.payload else {
                panic!(
                    "expected LimitExceeded Nack when ReadResponse exceeds peer max_frame_bytes"
                );
            };
            assert_eq!(limit_nack.code, "LimitExceeded");

            // Part C: Byte-bounded outbound queue (256 frame slots, 500-byte cap) drops stalled peer
            // via SlowConsumer while presence frames are dropped harmlessly and RAII frees bytes.
            let relay_bytes = test_relay(document_id, scope_id)
                .await
                .with_outbound_queue_frames(256)
                .with_outbound_queue_bytes(500);
            let (client_io, server_io) = tokio::io::duplex(128);
            let r_bytes = relay_bytes.clone();
            let stalled_task = tokio::spawn(async move { r_bytes.accept_socket(server_io).await });
            let (mut stalled_ws, _) = tokio_tungstenite::client_async("ws://localhost/", client_io)
                .await
                .unwrap();
            stalled_ws
                .send(Message::Binary(
                    WireFrame::client_hello(
                        actor(190),
                        document_id,
                        scope_id,
                        1024,
                        official_registry(),
                    )
                    .encode()
                    .unwrap(),
                ))
                .await
                .unwrap();
            let Some(Ok(Message::Binary(sh_bytes))) = stalled_ws.next().await else {
                panic!("expected ServerHello");
            };
            assert_eq!(
                WireFrame::decode(&sh_bytes).unwrap().frame_type,
                FrameType::ServerHello
            );
            // Stop reading `stalled_ws` so writer fills the 128B duplex + 500B queue!
            // Presence overflows byte cap without disconnecting the session:
            for seq in 1..=20 {
                relay_bytes
                    .broadcast_except(
                        actor(191),
                        WireFrame::presence_update(
                            actor(191),
                            document_id,
                            scope_id,
                            seq,
                            vec![b'p'; 120],
                        ),
                        false,
                    )
                    .await
                    .unwrap();
            }
            assert!(
                relay_bytes
                    .sessions
                    .lock()
                    .unwrap()
                    .contains_key(&actor(190)),
                "ephemeral presence overflow on byte cap must drop frames without evicting session"
            );
            // Durable broadcast overflows 500B byte cap long before 256 frame cap -> SlowConsumer!
            for _ in 0..10 {
                relay_bytes
                    .broadcast_except(
                        actor(191),
                        WireFrame {
                            protocol_version: WIRE_PROTOCOL_VERSION,
                            frame_type: FrameType::ChangeBatch,
                            session_id: actor(191),
                            document_id,
                            scope_id: Some(scope_id),
                            request_id: None,
                            payload: FramePayload::ChangeBatch {
                                changes: vec![vec![b'x'; 200]],
                            },
                            checksum: None,
                        },
                        true,
                    )
                    .await
                    .unwrap();
            }
            assert!(
                !relay_bytes
                    .sessions
                    .lock()
                    .unwrap()
                    .contains_key(&actor(190)),
                "byte-bounded queue overflow must evict stalled durable consumer as SlowConsumer"
            );
            drop(stalled_ws);
            let _ = stalled_task.await;

            srv_chunk.abort();
            srv2.abort();
        }

        #[tokio::test]
        async fn presence_token_bucket_drops_excess_updates_without_disconnecting_and_refills() {
            let document_id = document(197);
            let scope_id = scope(197);
            let relay = test_relay(document_id, scope_id)
                .await
                .with_presence_rate_limit(3, 25);
            let (server, url) = serve_two_connections(relay.clone()).await;
            let mut sender = connect_client(&url, actor(197), document_id, scope_id).await;
            let mut receiver = connect_client(&url, actor(198), document_id, scope_id).await;

            for seq in 1..=6 {
                write_frame(
                    &mut sender,
                    &WireFrame::presence_update(
                        actor(197),
                        document_id,
                        scope_id,
                        seq,
                        format!("p{seq}").into_bytes(),
                    ),
                )
                .await;
            }

            for expected_seq in 1..=3 {
                let frame = read_frame(&mut receiver).await;
                let FramePayload::PresenceUpdate { sequence, .. } = frame.payload else {
                    panic!("expected PresenceUpdate");
                };
                assert_eq!(sequence, expected_seq);
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(25), receiver.next())
                    .await
                    .is_err(),
                "burst-exceeding presence updates 4..=6 must be rate-limited"
            );
            assert_eq!(relay.presence_for(actor(197)).await.unwrap().sequence, 3);

            // Sender session remains alive and after token refill (~60ms at 25/sec) seq 7 is accepted!
            tokio::time::sleep(Duration::from_millis(60)).await;
            write_frame(
                &mut sender,
                &WireFrame::presence_update(actor(197), document_id, scope_id, 7, b"p7".to_vec()),
            )
            .await;
            let refilled = read_frame(&mut receiver).await;
            let FramePayload::PresenceUpdate { sequence, .. } = refilled.payload else {
                panic!("expected PresenceUpdate after token refill");
            };
            assert_eq!(sequence, 7);
            server.abort();
        }

        #[test]
        fn all_relay_and_ws_errors_produce_sanitized_prose_diagnostics_without_rust_debug_syntax() {
            let cid = ChangeId::from_bytes([0xab; 32]);
            let aid = actor(42);
            let relay_errors = vec![
                RelayError::InvalidConfig("recovery_page_limit must be greater than zero"),
                RelayError::WrongDocumentScope { change_id: cid },
                RelayError::DuplicateChangeIdCollision(cid),
                RelayError::SemanticRejected {
                    change_id: cid,
                    error: CollabError::InvalidRange,
                },
                RelayError::SemanticRejected {
                    change_id: cid,
                    error: CollabError::Structural("bad causal edge".into()),
                },
                RelayError::PendingDependencies {
                    change_ids: vec![cid],
                },
                RelayError::RecoveryPendingDependencies {
                    change_ids: vec![cid],
                },
                RelayError::UnknownThinSession(aid),
                RelayError::Provider(ProviderError::DocumentScopeMismatch),
                RelayError::Provider(ProviderError::ChangeIdCollision(cid)),
                RelayError::Provider(ProviderError::ActorClockConflict {
                    known: cid,
                    attempted: ChangeId::from_bytes([0xcd; 32]),
                }),
            ];

            for err in &relay_errors {
                let (_, diag) = relay_error_nack(err);
                assert!(
                    !diag.contains('{')
                        && !diag.contains('}')
                        && !diag.contains("Some(")
                        && !diag.contains("ChangeId("),
                    "unsanitized Debug diagnostic for {err:?}: {diag}"
                );
                let ws_text = WsRelayError::Relay(err.clone()).to_string();
                assert!(
                    !ws_text.contains('{') && !ws_text.contains('}') && !ws_text.contains("Some("),
                    "unsanitized WsRelayError::Display for {err:?}: {ws_text}"
                );
            }

            let mismatch_text = WsRelayError::ComponentRegistryMismatch {
                offered: official_registry(),
                required: official_registry(),
            }
            .to_string();
            assert!(
                !mismatch_text.contains('{') && !mismatch_text.contains('}'),
                "unsanitized ComponentRegistryMismatch Display: {mismatch_text}"
            );
            let profile_text = WsRelayError::UnsupportedStateProfile {
                required: vec!["core.generic.v1".into()],
            }
            .to_string();
            assert!(
                !profile_text.contains('[') && !profile_text.contains('{'),
                "unsanitized UnsupportedStateProfile Display: {profile_text}"
            );
        }

        #[tokio::test]
        async fn protocol_version_mismatch_and_malformed_frames_emit_sync_protocol_nack_and_rfc6455_close_frame(
        ) {
            use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

            let document_id = document(199);
            let scope_id = scope(199);
            let relay = test_relay(document_id, scope_id).await;
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let relay_srv = relay.clone();
            let server = tokio::spawn(async move {
                for _ in 0..2 {
                    let (stream, _) = listener.accept().await.unwrap();
                    let r = relay_srv.clone();
                    tokio::spawn(async move {
                        let _ = r.accept_socket(stream).await;
                    });
                }
            });

            // 1. Send protocol_version = 2 frame with legacy-shaped payload before handshake.
            let (mut ws_v2, _) = connect_async(&url).await.unwrap();
            let legacy_v2 = encode(
                &canonical_map(vec![
                    (
                        CborValue::Text("protocol_version".into()),
                        CborValue::Int(2),
                    ),
                    (CborValue::Text("frame_type".into()), CborValue::Int(1)),
                    (
                        CborValue::Text("session_id".into()),
                        CborValue::Bytes(actor(199).as_bytes().to_vec()),
                    ),
                    (
                        CborValue::Text("document_id".into()),
                        CborValue::Bytes(document_id.as_bytes().to_vec()),
                    ),
                    (
                        CborValue::Text("scope_id".into()),
                        CborValue::Bytes(scope_id.as_bytes().to_vec()),
                    ),
                    (CborValue::Text("request_id".into()), CborValue::Int(9)),
                    (
                        CborValue::Text("payload".into()),
                        CborValue::Text("legacy-v2-hello-shape".into()),
                    ),
                    (CborValue::Text("checksum".into()), CborValue::Null),
                ])
                .unwrap(),
            )
            .unwrap();
            ws_v2.send(Message::Binary(legacy_v2)).await.unwrap();

            let nack_frame = read_frame(&mut ws_v2).await;
            assert_eq!(nack_frame.session_id, actor(199));
            assert_eq!(nack_frame.request_id, Some(9));
            let FramePayload::Nack(nack) = nack_frame.payload else {
                panic!("expected UnsupportedArtifactVersion Nack");
            };
            assert_eq!(nack.code, "UnsupportedArtifactVersion");
            assert_eq!(nack.artifact, Some(ArtifactKind::SyncProtocolFrame));
            assert_eq!(nack.offered_versions, vec![2]);
            assert_eq!(nack.supported_versions, vec![WIRE_PROTOCOL_VERSION]);
            assert_eq!(
                nack.diagnostic,
                format!(
                    "artifact=sync-protocol-frame;requested=2;supported={WIRE_PROTOCOL_VERSION}"
                )
            );

            let close_wire = read_frame(&mut ws_v2).await;
            assert_eq!(close_wire.frame_type, FrameType::Close);

            let ws_close = tokio::time::timeout(Duration::from_secs(1), ws_v2.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let Message::Close(Some(close_frame)) = ws_close else {
                panic!("expected RFC 6455 CloseFrame, got {ws_close:?}");
            };
            assert_eq!(close_frame.code, CloseCode::Protocol);
            assert!(close_frame.reason.contains(
                "UnsupportedArtifactVersion: sync-protocol-frame requested=2 supported=[4]"
            ));

            // 2. Malformed CBOR after handshake sends RFC 6455 CloseFrame(Protocol).
            let mut ws_bad = connect_client(&url, actor(200), document_id, scope_id).await;
            ws_bad
                .send(Message::Binary(vec![0xff, 0x00, 0x01]))
                .await
                .unwrap();
            let bad_close = tokio::time::timeout(Duration::from_secs(1), ws_bad.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let Message::Close(Some(bad_cf)) = bad_close else {
                panic!("expected RFC 6455 CloseFrame on malformed CBOR, got {bad_close:?}");
            };
            assert_eq!(bad_cf.code, CloseCode::Protocol);

            server.abort();
        }

        #[test]
        fn wire_frame_round_trips_catch_up_frames_and_rejects_non_canonical_shapes() {
            assert_eq!(
                WIRE_PROTOCOL_FRAME_TAGS,
                &[
                    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22,
                    23, 24, 25
                ]
            );
            assert_eq!(FrameType::VersionSummary.tag(), 3);
            assert_eq!(FrameType::CatchUpBatch.tag(), 4);
            assert_eq!(FrameType::SnapshotStart.tag(), 6);
            assert_eq!(FrameType::SnapshotChunk.tag(), 7);

            let session = actor(9);
            let doc = document(1);
            let sc = scope(2);
            let frames = vec![
                WireFrame::version_summary(
                    session,
                    doc,
                    sc,
                    1,
                    crate::CatchUpMode::Auto,
                    vec![(actor(3), 1), (actor(4), 5)],
                    vec![ChangeId::from_bytes([1; 32]), ChangeId::from_bytes([2; 32])],
                ),
                WireFrame::version_summary(
                    session,
                    doc,
                    sc,
                    2,
                    crate::CatchUpMode::Snapshot,
                    Vec::new(),
                    Vec::new(),
                ),
                WireFrame::catch_up_batch(
                    session,
                    doc,
                    sc,
                    1,
                    vec![b"change".to_vec()],
                    true,
                    KernelStateHash::from_bytes([10; 32]),
                ),
                WireFrame::snapshot_start(
                    session,
                    doc,
                    sc,
                    1,
                    1,
                    collab_types::SnapshotBlobHash::from_bytes([12; 32]),
                    64,
                    KernelStateHash::from_bytes([10; 32]),
                ),
                WireFrame::snapshot_chunk(session, doc, sc, 1, 0, b"chunk".to_vec(), true),
            ];
            for frame in frames {
                let encoded = frame.encode().unwrap();
                assert_eq!(frame.clone().into_encoded().unwrap(), encoded);
                let decoded = WireFrame::decode(&encoded).unwrap();
                assert_eq!(decoded, frame);
            }

            // Invalid VersionSummary invariants rejected on encode:
            assert!(WireFrame::version_summary(
                session,
                doc,
                sc,
                1,
                crate::CatchUpMode::Auto,
                vec![(actor(3), 0)],
                Vec::new(),
            )
            .encode()
            .is_err());
            assert!(WireFrame::version_summary(
                session,
                doc,
                sc,
                1,
                crate::CatchUpMode::Auto,
                vec![(actor(4), 1), (actor(3), 1)],
                Vec::new(),
            )
            .encode()
            .is_err());
            assert!(WireFrame::version_summary(
                session,
                doc,
                sc,
                1,
                crate::CatchUpMode::Auto,
                Vec::new(),
                vec![ChangeId::from_bytes([2; 32]), ChangeId::from_bytes([1; 32])],
            )
            .encode()
            .is_err());

            // Invalid SnapshotStart (total_bytes = 0) and SnapshotChunk (empty data) rejected:
            assert!(WireFrame::snapshot_start(
                session,
                doc,
                sc,
                1,
                1,
                collab_types::SnapshotBlobHash::from_bytes([12; 32]),
                0,
                KernelStateHash::from_bytes([10; 32]),
            )
            .encode()
            .is_err());
            assert!(
                WireFrame::snapshot_chunk(session, doc, sc, 1, 0, Vec::new(), true)
                    .encode()
                    .is_err()
            );

            // Invalid CBOR payloads rejected on decode:
            let bad_mode = build_raw_frame_cbor(
                3,
                CborValue::Array(vec![
                    CborValue::Int(2),
                    CborValue::Array(Vec::new()),
                    CborValue::Array(Vec::new()),
                ]),
            );
            assert!(WireFrame::decode(&bad_mode).is_err());
        }

        #[tokio::test]
        async fn catch_up_synchronization_already_caught_up_and_delta_below_threshold() {
            let document_id = document(201);
            let scope_id = scope(201);
            let relay = test_relay(document_id, scope_id)
                .await
                .with_catch_up_snapshot_threshold_bytes(64 * 1024);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let relay_srv = relay.clone();
            let server = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let r = relay_srv.clone();
                    tokio::spawn(async move {
                        let _ = r.accept_socket(stream).await;
                    });
                }
            });

            // Populate room with 3 changes from two actors.
            let mut author1 = DocumentRuntime::new(document_id, scope_id, actor(10));
            let c1 = author1.seed_root_text(&"a".repeat(120)).unwrap();
            let text_id = root_text_id(&c1);
            let c2 = author1
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 120,
                        text: "b".repeat(120),
                    }],
                )
                .unwrap();
            let mut author2 = author1.clone();
            author2.set_actor(actor(11));
            let c3 = author2
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 240,
                        text: "c".repeat(120),
                    }],
                )
                .unwrap();

            let mut writer_ws = connect_client(&url, actor(201), document_id, scope_id).await;
            write_frame(
                &mut writer_ws,
                &WireFrame::change_batch(
                    actor(201),
                    document_id,
                    scope_id,
                    1,
                    vec![
                        c1.outbound_change.clone(),
                        c2.outbound_change.clone(),
                        c3.outbound_change.clone(),
                    ],
                ),
            )
            .await;
            assert_eq!(read_frame(&mut writer_ws).await.frame_type, FrameType::Ack);

            // Thin session rejects VersionSummary with UnexpectedFrame Nack:
            let (mut thin_ws, _) = connect_async(&url).await.unwrap();
            write_frame(
                &mut thin_ws,
                &WireFrame::client_open(document_id, scope_id, 1, 8192, false),
            )
            .await;
            let thin_open = read_frame(&mut thin_ws).await;
            write_frame(
                &mut thin_ws,
                &WireFrame::version_summary(
                    thin_open.session_id,
                    document_id,
                    scope_id,
                    2,
                    crate::CatchUpMode::Auto,
                    Vec::new(),
                    Vec::new(),
                ),
            )
            .await;
            let thin_rej = read_frame(&mut thin_ws).await;
            let FramePayload::Nack(thin_nack) = thin_rej.payload else {
                panic!("expected UnexpectedFrame Nack on thin session");
            };
            assert_eq!(thin_nack.code, "UnexpectedFrame");

            // Embedded session with null request_id receives UnexpectedFrame Nack:
            let mut null_req_vs = WireFrame::version_summary(
                actor(201),
                document_id,
                scope_id,
                99,
                crate::CatchUpMode::Auto,
                Vec::new(),
                Vec::new(),
            );
            null_req_vs.request_id = None;
            write_frame(&mut writer_ws, &null_req_vs).await;
            let null_rej = read_frame(&mut writer_ws).await;
            let FramePayload::Nack(null_nack) = null_rej.payload else {
                panic!("expected UnexpectedFrame Nack on null request_id");
            };
            assert_eq!(null_nack.code, "UnexpectedFrame");

            // Already caught-up client gets single empty CatchUpBatch { done: true }:
            let full_ver = author2.graph().version();
            write_frame(
                &mut writer_ws,
                &WireFrame::version_summary(
                    actor(201),
                    document_id,
                    scope_id,
                    10,
                    crate::CatchUpMode::Auto,
                    full_ver.actor_max.into_iter().collect(),
                    full_ver.heads.into_iter().collect(),
                ),
            )
            .await;
            let caught_up = read_frame(&mut writer_ws).await;
            assert_eq!(caught_up.request_id, Some(10));
            let FramePayload::CatchUpBatch(batch0) = caught_up.payload else {
                panic!("expected CatchUpBatch");
            };
            assert!(batch0.changes.is_empty());
            assert!(batch0.done);
            assert_eq!(batch0.state_hash, author2.state_hash().unwrap());

            // Client that already has c1 (actor 10 seq 1) with constrained max_frame_bytes = 560
            // receives ONLY c2 and c3 chunked across multiple CatchUpBatch frames <= 560 bytes!
            let mut client_replica = DocumentRuntime::new(document_id, scope_id, actor(202));
            client_replica.apply_change(&c1.outbound_change).unwrap();
            let v1 = client_replica.graph().version();

            let (mut delta_ws, _) = connect_async(&url).await.unwrap();
            let mut delta_hello = WireFrame::client_hello(
                actor(202),
                document_id,
                scope_id,
                560,
                official_registry(),
            );
            delta_hello.request_id = Some(1);
            write_frame(&mut delta_ws, &delta_hello).await;
            assert_eq!(
                read_frame(&mut delta_ws).await.frame_type,
                FrameType::ServerHello
            );

            write_frame(
                &mut delta_ws,
                &WireFrame::version_summary(
                    actor(202),
                    document_id,
                    scope_id,
                    20,
                    crate::CatchUpMode::Auto,
                    v1.actor_max.into_iter().collect(),
                    v1.heads.into_iter().collect(),
                ),
            )
            .await;

            let mut frames_seen = 0usize;
            let mut changes_seen = 0usize;
            let final_hash = loop {
                let Some(Ok(Message::Binary(raw))) = delta_ws.next().await else {
                    panic!("expected CatchUpBatch binary frame");
                };
                assert!(raw.len() <= 560, "CatchUpBatch len {} > 560", raw.len());
                let decoded = WireFrame::decode(&raw).unwrap();
                assert_eq!(decoded.request_id, Some(20));
                let FramePayload::CatchUpBatch(batch) = decoded.payload else {
                    panic!("expected CatchUpBatch, got {:?}", decoded.frame_type);
                };
                frames_seen += 1;
                for ch in batch.changes {
                    changes_seen += 1;
                    client_replica.apply_change(&ch).unwrap();
                }
                if batch.done {
                    break batch.state_hash;
                }
            };
            assert!(
                frames_seen >= 2,
                "expected multi-frame chunked CatchUpBatch"
            );
            assert_eq!(changes_seen, 2);
            assert_eq!(client_replica.state_hash().unwrap(), final_hash);
            assert_eq!(final_hash, author2.state_hash().unwrap());

            server.abort();
        }

        #[tokio::test]
        async fn catch_up_synchronization_multi_chunk_snapshot_plus_tail_above_threshold_and_forced_snapshot(
        ) {
            let document_id = document(203);
            let scope_id = scope(203);
            let room = RelayRoom::recover(
                MemoryProvider::default(),
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig {
                    recovery_page_limit: 16,
                    snapshot_every_changes: 2,
                    compact_after_snapshot: true,
                    refuse_conflicting_definitions: false,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            let relay = WebSocketRelay::new(room).with_catch_up_snapshot_threshold_bytes(350);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let relay_srv = relay.clone();
            let server = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let r = relay_srv.clone();
                    tokio::spawn(async move {
                        let _ = r.accept_socket(stream).await;
                    });
                }
            });

            let mut author = DocumentRuntime::new(document_id, scope_id, actor(30));
            let c1 = author.seed_root_text(&"alpha ".repeat(40)).unwrap();
            let text_id = root_text_id(&c1);
            let c2 = author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 240,
                        text: "beta ".repeat(40),
                    }],
                )
                .unwrap();
            let snap_expected_hash = author.state_hash().unwrap();
            let c3 = author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 440,
                        text: "tail!".into(),
                    }],
                )
                .unwrap();

            let mut writer_ws = connect_client(&url, actor(203), document_id, scope_id).await;
            write_frame(
                &mut writer_ws,
                &WireFrame::change_batch(
                    actor(203),
                    document_id,
                    scope_id,
                    1,
                    vec![c1.outbound_change.clone(), c2.outbound_change.clone()],
                ),
            )
            .await;
            assert_eq!(read_frame(&mut writer_ws).await.frame_type, FrameType::Ack);
            for _ in 0..200 {
                if relay.room.read().await.snapshot_generation() == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(relay.room.read().await.snapshot_generation(), 1);

            write_frame(
                &mut writer_ws,
                &WireFrame::change_batch(
                    actor(203),
                    document_id,
                    scope_id,
                    2,
                    vec![c3.outbound_change.clone()],
                ),
            )
            .await;
            assert_eq!(read_frame(&mut writer_ws).await.frame_type, FrameType::Ack);

            // Connect catching-up peer with max_frame_bytes = 600 so snapshot blob splits into multiple chunks!
            let (mut sync_ws, _) = connect_async(&url).await.unwrap();
            let mut sync_hello = WireFrame::client_hello(
                actor(204),
                document_id,
                scope_id,
                600,
                official_registry(),
            );
            sync_hello.request_id = Some(1);
            write_frame(&mut sync_ws, &sync_hello).await;
            assert_eq!(
                read_frame(&mut sync_ws).await.frame_type,
                FrameType::ServerHello
            );

            write_frame(
                &mut sync_ws,
                &WireFrame::version_summary(
                    actor(204),
                    document_id,
                    scope_id,
                    30,
                    crate::CatchUpMode::Auto,
                    Vec::new(),
                    Vec::new(),
                ),
            )
            .await;

            let start_frame = read_frame(&mut sync_ws).await;
            assert_eq!(start_frame.request_id, Some(30));
            let FramePayload::SnapshotStart(start) = start_frame.payload else {
                panic!("expected SnapshotStart, got {:?}", start_frame.frame_type);
            };
            assert_eq!(start.generation, 1);
            assert_eq!(start.state_hash, snap_expected_hash);

            let mut assembled = Vec::new();
            let mut chunk_count = 0usize;
            loop {
                let Some(Ok(Message::Binary(raw))) = sync_ws.next().await else {
                    panic!("expected SnapshotChunk binary message");
                };
                assert!(raw.len() <= 600, "SnapshotChunk frame {} > 600", raw.len());
                let decoded = WireFrame::decode(&raw).unwrap();
                assert_eq!(decoded.request_id, Some(30));
                let FramePayload::SnapshotChunk(chunk) = decoded.payload else {
                    panic!("expected SnapshotChunk, got {:?}", decoded.frame_type);
                };
                assert_eq!(chunk.offset, assembled.len() as u64);
                assembled.extend_from_slice(&chunk.data);
                chunk_count += 1;
                if chunk.done {
                    break;
                }
            }
            assert!(chunk_count >= 2, "expected multi-chunk snapshot stream");
            assert_eq!(assembled.len() as u64, start.total_bytes);
            assert_eq!(
                collab_snapshot::snapshot_blob_hash_for_bytes(&assembled).unwrap(),
                start.snapshot_blob_hash
            );
            let validated = collab_snapshot::Snapshot::decode_canonical(&assembled).unwrap();
            let mut restored = DocumentRuntime::from_snapshot(validated, actor(204)).unwrap();
            assert_eq!(restored.state_hash().unwrap(), start.state_hash);

            let tail_final_hash = loop {
                let tail_frame = read_frame(&mut sync_ws).await;
                assert_eq!(tail_frame.request_id, Some(30));
                let FramePayload::CatchUpBatch(batch) = tail_frame.payload else {
                    panic!("expected trailing CatchUpBatch");
                };
                for ch in batch.changes {
                    restored.apply_change(&ch).unwrap();
                }
                if batch.done {
                    break batch.state_hash;
                }
            };
            assert_eq!(restored.state_hash().unwrap(), tail_final_hash);
            assert_eq!(tail_final_hash, author.state_hash().unwrap());
            assert_eq!(restored.visible_text(text_id), author.visible_text(text_id));

            // Forced CatchUpMode::Snapshot even when already at latest actor_max:
            let cur_ver = restored.graph().version();
            write_frame(
                &mut sync_ws,
                &WireFrame::version_summary(
                    actor(204),
                    document_id,
                    scope_id,
                    31,
                    crate::CatchUpMode::Snapshot,
                    cur_ver.actor_max.into_iter().collect(),
                    cur_ver.heads.into_iter().collect(),
                ),
            )
            .await;
            let forced_first = read_frame(&mut sync_ws).await;
            assert_eq!(forced_first.frame_type, FrameType::SnapshotStart);

            server.abort();
        }

        #[tokio::test]
        async fn catch_up_synchronization_falls_back_to_live_room_snapshot_when_provider_delta_is_pruned(
        ) {
            #[derive(Clone)]
            struct PrunedDeltaProvider {
                inner: MemoryProvider,
            }

            impl DurableDocumentStore for PrunedDeltaProvider {
                fn append_batch(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    changes: &[Vec<u8>],
                ) -> collab_provider::ProviderResult<collab_provider::AppendReceipt>
                {
                    self.inner.append_batch(document_id, scope_id, changes)
                }

                fn append_validated_batch(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    changes: &[Arc<collab_history::ChangeRecord>],
                ) -> collab_provider::ProviderResult<collab_provider::AppendReceipt>
                {
                    self.inner
                        .append_validated_batch(document_id, scope_id, changes)
                }

                fn load_actor_range(
                    &self,
                    _document_id: DocumentId,
                    _scope_id: ScopeId,
                    _actor_id: ActorId,
                    _start_sequence: u64,
                    _end_sequence: u64,
                ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
                    // Simulate pruned historical actor delta!
                    Ok(collab_provider::ChangePage {
                        records: Vec::new(),
                        next_cursor: None,
                    })
                }

                fn load_by_ids(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    change_ids: &[ChangeId],
                ) -> collab_provider::ProviderResult<Vec<collab_provider::StoredChange>>
                {
                    self.inner.load_by_ids(document_id, scope_id, change_ids)
                }

                fn load_after_cursor(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    cursor: Option<u64>,
                    limit: usize,
                ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
                    self.inner
                        .load_after_cursor(document_id, scope_id, cursor, limit)
                }

                fn read_latest_snapshot(
                    &self,
                    _document_id: DocumentId,
                    _scope_id: ScopeId,
                ) -> collab_provider::ProviderResult<Option<collab_provider::SnapshotRecord>>
                {
                    Ok(None)
                }

                fn compare_and_swap_snapshot(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    expected_generation: u64,
                    snapshot: collab_provider::SnapshotRecord,
                ) -> collab_provider::ProviderResult<bool> {
                    self.inner.compare_and_swap_snapshot(
                        document_id,
                        scope_id,
                        expected_generation,
                        snapshot,
                    )
                }

                fn list_scopes(
                    &self,
                    document_id: DocumentId,
                ) -> collab_provider::ProviderResult<Vec<ScopeId>> {
                    self.inner.list_scopes(document_id)
                }

                fn health_check(
                    &self,
                ) -> collab_provider::ProviderResult<collab_provider::ProviderHealth>
                {
                    self.inner.health_check()
                }

                fn read_scope_lineage(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> collab_provider::ProviderResult<collab_provider::ScopeLineage>
                {
                    self.inner.read_scope_lineage(document_id, scope_id)
                }

                fn record_scope_predecessor(
                    &self,
                    record: collab_provider::ScopePredecessorRecord,
                ) -> collab_provider::ProviderResult<()> {
                    self.inner.record_scope_predecessor(record)
                }

                fn seal_scope(
                    &self,
                    record: collab_provider::ScopeSealRecord,
                ) -> collab_provider::ProviderResult<()> {
                    self.inner.seal_scope(record)
                }
            }

            let document_id = document(205);
            let scope_id = scope(205);
            let room = RelayRoom::recover(
                PrunedDeltaProvider {
                    inner: MemoryProvider::default(),
                },
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig {
                    snapshot_every_changes: 0,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            let relay =
                WebSocketRelay::new(room).with_catch_up_snapshot_threshold_bytes(1024 * 1024);

            let (server, url) = serve_pruned(relay.clone()).await;
            let mut writer_ws = connect_client(&url, actor(205), document_id, scope_id).await;
            let mut sync_ws = connect_client(&url, actor(206), document_id, scope_id).await;

            let mut author = DocumentRuntime::new(document_id, scope_id, actor(35));
            let c1 = author.seed_root_text("pruned-delta-fallback").unwrap();
            let text_id = root_text_id(&c1);
            write_frame(
                &mut writer_ws,
                &WireFrame::change_batch(
                    actor(205),
                    document_id,
                    scope_id,
                    1,
                    vec![c1.outbound_change.clone()],
                ),
            )
            .await;
            assert_eq!(read_frame(&mut writer_ws).await.frame_type, FrameType::Ack);
            let _ = read_frame(&mut sync_ws).await;

            // Fresh state summary -> delta attempt sees missing actor records -> falls back to live room snapshot!
            write_frame(
                &mut sync_ws,
                &WireFrame::version_summary(
                    actor(206),
                    document_id,
                    scope_id,
                    40,
                    crate::CatchUpMode::Auto,
                    Vec::new(),
                    Vec::new(),
                ),
            )
            .await;

            let start_frame = read_frame(&mut sync_ws).await;
            let FramePayload::SnapshotStart(start) = start_frame.payload else {
                panic!("expected SnapshotStart fallback");
            };
            let mut bytes = Vec::new();
            loop {
                let chunk_frame = read_frame(&mut sync_ws).await;
                let FramePayload::SnapshotChunk(chunk) = chunk_frame.payload else {
                    panic!("expected SnapshotChunk");
                };
                bytes.extend_from_slice(&chunk.data);
                if chunk.done {
                    break;
                }
            }
            let end_batch = read_frame(&mut sync_ws).await;
            let FramePayload::CatchUpBatch(batch) = end_batch.payload else {
                panic!("expected terminal CatchUpBatch");
            };
            assert!(batch.changes.is_empty());
            assert!(batch.done);
            assert_eq!(batch.state_hash, start.state_hash);

            let snap = collab_snapshot::Snapshot::decode_canonical(&bytes).unwrap();
            let replica = DocumentRuntime::from_snapshot(snap, actor(206)).unwrap();
            assert_eq!(replica.visible_text(text_id), "pruned-delta-fallback");
            assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());

            server.abort();

            async fn serve_pruned<P: DurableDocumentStore + Clone + Send + Sync + 'static>(
                relay: WebSocketRelay<P>,
            ) -> (tokio::task::JoinHandle<()>, String) {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("ws://{}", listener.local_addr().unwrap());
                let handle = tokio::spawn(async move {
                    for _ in 0..2 {
                        let (stream, _) = listener.accept().await.unwrap();
                        let r = relay.clone();
                        tokio::spawn(async move {
                            let _ = r.accept_socket(stream).await;
                        });
                    }
                });
                (handle, url)
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn concurrent_writers_and_client_open_preserve_strict_thin_patch_push_ordering() {
            let document_id = document(207);
            let scope_id = scope(207);
            let room = RelayRoom::recover(
                MemoryProvider::default(),
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig {
                    recovery_page_limit: 64,
                    snapshot_every_changes: 4,
                    compact_after_snapshot: true,
                    refuse_conflicting_definitions: false,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            let relay = WebSocketRelay::new(room);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let relay_srv = relay.clone();
            let server = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let r = relay_srv.clone();
                    tokio::spawn(async move {
                        let _ = r.accept_socket(stream).await;
                    });
                }
            });

            // Seed a ~256 KB root text so `Snapshot::state_hash()` inside `spawn_blocking`
            // takes ~1ms outside `self.room`, deterministically exposing any window between
            // room unlock and `ServerOpen` / `PatchPush` enqueueing.
            let mut author_a = DocumentRuntime::new(document_id, scope_id, actor(41));
            let seed = author_a.seed_root_text(&"s".repeat(250_000)).unwrap();
            let text_id = root_text_id(&seed);

            let mut writer_a = connect_client(&url, actor(210), document_id, scope_id).await;
            write_frame(
                &mut writer_a,
                &WireFrame::change_batch(
                    actor(210),
                    document_id,
                    scope_id,
                    1,
                    vec![seed.outbound_change.clone()],
                ),
            )
            .await;
            assert_eq!(read_frame(&mut writer_a).await.frame_type, FrameType::Ack);

            // Persistent thin observer + thin writer:
            let (mut observer_thin, _) = connect_async(&url).await.unwrap();
            write_frame(
                &mut observer_thin,
                &WireFrame::client_open(
                    document_id,
                    scope_id,
                    1,
                    DEFAULT_MAX_FRAME_BYTES as u64,
                    false,
                ),
            )
            .await;
            let observer_open = read_frame(&mut observer_thin).await;
            let observer_id = observer_open.session_id;
            let FramePayload::ServerOpen(obs_open_payload) = observer_open.payload else {
                panic!("expected ServerOpen for observer_thin");
            };
            let mut observer_expected_hashes_and_ids: Vec<(ChangeId, KernelStateHash)> = Vec::new();
            let initial_hash = obs_open_payload.state_hash;

            let (mut thin_writer, _) = connect_async(&url).await.unwrap();
            write_frame(
                &mut thin_writer,
                &WireFrame::client_open(
                    document_id,
                    scope_id,
                    1,
                    DEFAULT_MAX_FRAME_BYTES as u64,
                    false,
                ),
            )
            .await;
            let thin_writer_open = read_frame(&mut thin_writer).await;
            let thin_writer_id = thin_writer_open.session_id;

            let mut embedded_replica = DocumentRuntime::new(document_id, scope_id, actor(211));
            embedded_replica
                .apply_change(&seed.outbound_change)
                .unwrap();
            assert_eq!(embedded_replica.state_hash().unwrap(), initial_hash);

            let mut embedded_observer =
                connect_client(&url, actor(212), document_id, scope_id).await;

            for round in 0..10u64 {
                let edit_a = author_a
                    .transact(
                        collab_types::TransactionMetadata::default(),
                        &[Command::InsertText {
                            text_id,
                            scalar_index: 0,
                            text: "A".into(),
                        }],
                    )
                    .unwrap();
                let cmd_b = collab_history::encode_host_step(&Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "B".into(),
                })
                .unwrap();

                // Pre-open WebSocket connection for late joiner before racing `ClientOpen`:
                let (mut joiner_ws, _) = connect_async(&url).await.unwrap();

                let batch_frame = WireFrame::change_batch(
                    actor(210),
                    document_id,
                    scope_id,
                    10 + round,
                    vec![edit_a.outbound_change.clone()],
                );
                let cmd_frame = WireFrame::command_execute(
                    thin_writer_id,
                    document_id,
                    scope_id,
                    10 + round,
                    cmd_b,
                    true,
                    None,
                );

                let ((), (), joiner_open) = tokio::join!(
                    async {
                        write_frame(&mut writer_a, &batch_frame).await;
                        let mut got_ack = false;
                        let mut got_fanout = false;
                        while !got_ack || !got_fanout {
                            match read_frame(&mut writer_a).await.frame_type {
                                FrameType::Ack => got_ack = true,
                                FrameType::ChangeBatch => got_fanout = true,
                                FrameType::Ping => {}
                                other => panic!("unexpected frame on writer_a: {other:?}"),
                            }
                        }
                    },
                    async {
                        write_frame(&mut thin_writer, &cmd_frame).await;
                        let mut got_resp = false;
                        let mut got_push = false;
                        while !got_resp || !got_push {
                            match read_frame(&mut thin_writer).await.frame_type {
                                FrameType::CommandResponse => got_resp = true,
                                FrameType::PatchPush => got_push = true,
                                FrameType::Ping => {}
                                other => panic!("unexpected frame on thin_writer: {other:?}"),
                            }
                        }
                    },
                    async {
                        tokio::time::sleep(Duration::from_micros(250)).await;
                        write_frame(
                            &mut joiner_ws,
                            &WireFrame::client_open(
                                document_id,
                                scope_id,
                                1,
                                DEFAULT_MAX_FRAME_BYTES as u64,
                                false,
                            ),
                        )
                        .await;
                        read_frame(&mut joiner_ws).await
                    }
                );

                // Collect the two committed changes in exact room arrival order from embedded_observer:
                let mut round_commits: Vec<(ChangeId, KernelStateHash)> = Vec::new();
                while round_commits.len() < 2 {
                    let f = read_frame(&mut embedded_observer).await;
                    let FramePayload::ChangeBatch { changes } = f.payload else {
                        continue;
                    };
                    for ch in changes {
                        let cid = collab_history::ChangeRecord::decode(&ch).unwrap().id();
                        embedded_replica.apply_change(&ch).unwrap();
                        let h = embedded_replica.state_hash().unwrap();
                        round_commits.push((cid, h));
                        observer_expected_hashes_and_ids.push((cid, h));
                    }
                }

                // Flush joiner_ws with a Ping -> Pong barrier and inspect every PatchPush it received:
                let joiner_id = joiner_open.session_id;
                let FramePayload::ServerOpen(j_open) = joiner_open.payload else {
                    panic!("expected ServerOpen for joiner_ws");
                };
                let mut ping = WireFrame::ping(joiner_id, document_id, scope_id);
                ping.request_id = Some(99);
                write_frame(&mut joiner_ws, &ping).await;

                let mut joiner_pushes = Vec::new();
                loop {
                    let f = read_frame(&mut joiner_ws).await;
                    match f.payload {
                        FramePayload::Pong => break,
                        FramePayload::PatchPush(push) => joiner_pushes.push(push),
                        FramePayload::Ping => {}
                        other => panic!("unexpected frame on joiner_ws: {other:?}"),
                    }
                }

                // Find which prefix of `observer_expected_hashes_and_ids` was ALREADY in `j_open.state_hash`:
                let open_pos = if j_open.state_hash == initial_hash {
                    0
                } else {
                    observer_expected_hashes_and_ids
                        .iter()
                        .position(|(_, h)| *h == j_open.state_hash)
                        .map(|idx| idx + 1)
                        .expect("ServerOpen.state_hash must match a causal room prefix")
                };
                let expected_tail = &observer_expected_hashes_and_ids[open_pos..];
                let actual_tail: Vec<(ChangeId, KernelStateHash)> = joiner_pushes
                    .iter()
                    .map(|p| {
                        assert_eq!(p.change_ids.len(), 1);
                        (p.change_ids[0], p.state_hash)
                    })
                    .collect();
                assert_eq!(
                    actual_tail, expected_tail,
                    "round {round}: joiner thin client must receive exact post-ServerOpen PatchPush tail without duplicate or reordered pushes"
                );
            }

            // Verify persistent observer_thin received all 20 commits in exact causal room order:
            let mut obs_ping = WireFrame::ping(observer_id, document_id, scope_id);
            obs_ping.request_id = Some(100);
            write_frame(&mut observer_thin, &obs_ping).await;
            let mut obs_pushes = Vec::new();
            loop {
                let f = read_frame(&mut observer_thin).await;
                match f.payload {
                    FramePayload::Pong => break,
                    FramePayload::PatchPush(push) => {
                        assert_eq!(push.change_ids.len(), 1);
                        obs_pushes.push((push.change_ids[0], push.state_hash));
                    }
                    FramePayload::Ping => {}
                    other => panic!("unexpected frame on observer_thin: {other:?}"),
                }
            }
            assert_eq!(
                obs_pushes, observer_expected_hashes_and_ids,
                "persistent thin observer must receive every PatchPush in exact causal commit order"
            );

            server.abort();
        }
    }

    mod multi_room {
        use super::*;
        use crate::{MultiRoomRelayConfig, MultiRoomWebSocketRelay};
        use collab_history::{
            decode_created_identities, encode_host_step, encode_read_query, ReadQuery,
        };
        use collab_provider::{
            AppendReceipt, ChangePage, FileSystemProvider, ProviderHealth, ProviderResult,
            SnapshotRecord, StoredChange,
        };
        use collab_runtime::sugar::{create_text_block_command, TextBlockKind};
        use collab_types::{
            BlockRef, Command, ComponentId, CreatedIdentity, PlacementTarget, TextId,
        };
        use std::collections::BTreeSet;
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        fn temp_multi_room_dir(label: &str) -> PathBuf {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            std::env::temp_dir().join(format!(
                "arcanine-multi-room-{label}-{}-{nanos}",
                std::process::id()
            ))
        }

        fn host_step_bytes(command: &Command) -> Vec<u8> {
            encode_host_step(command).expect("host step encodes")
        }

        async fn serve_multi_room<P>(
            relay: MultiRoomWebSocketRelay<P>,
        ) -> (
            tokio::task::JoinHandle<()>,
            Arc<SyncMutex<Vec<tokio::task::JoinHandle<WsResult<()>>>>>,
            String,
        )
        where
            P: DurableDocumentStore + Clone + Send + Sync + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handles = Arc::new(SyncMutex::new(Vec::new()));
            let spawned = Arc::clone(&handles);
            let server = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let relay = relay.clone();
                    let handle = tokio::spawn(async move { relay.accept_socket(stream).await });
                    spawned.lock().unwrap().push(handle);
                }
            });
            (server, handles, format!("ws://{addr}"))
        }

        async fn open_thin_session(
            url: &str,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> (ClientSocket, ActorId, ServerOpen) {
            let (mut socket, _) = connect_async(url).await.unwrap();
            let open = WireFrame::client_open(
                document_id,
                scope_id,
                1,
                DEFAULT_MAX_FRAME_BYTES as u64,
                true,
            );
            write_frame(&mut socket, &open).await;
            let resp = read_frame(&mut socket).await;
            assert_eq!(resp.frame_type, FrameType::ServerOpen);
            assert_eq!(resp.document_id, document_id);
            assert_eq!(resp.scope_id, Some(scope_id));
            assert_ne!(resp.session_id, ActorId::from_bytes([0; 16]));
            let FramePayload::ServerOpen(server_open) = resp.payload else {
                panic!("expected ServerOpen payload");
            };
            (socket, resp.session_id, server_open)
        }

        async fn read_text_view(
            socket: &mut ClientSocket,
            session_id: ActorId,
            document_id: DocumentId,
            scope_id: ScopeId,
            request_id: u64,
            text_id: TextId,
        ) -> (KernelStateHash, String) {
            let query_bytes = encode_read_query(&ReadQuery::Text(text_id)).unwrap();
            write_frame(
                socket,
                &WireFrame::read_query(session_id, document_id, scope_id, request_id, query_bytes),
            )
            .await;
            loop {
                let frame = read_frame(socket).await;
                if frame.frame_type == FrameType::Ping {
                    continue;
                }
                assert_eq!(frame.frame_type, FrameType::ReadResponse);
                assert_eq!(frame.request_id, Some(request_id));
                let FramePayload::ReadResponse(read_resp) = frame.payload else {
                    panic!("expected ReadResponse payload");
                };
                let CborValue::Array(items) = decode_canonical(&read_resp.view_bytes).unwrap()
                else {
                    panic!("expected TextView CBOR array");
                };
                let Some(CborValue::Text(visible)) = items.get(1) else {
                    panic!("expected visible text at index 1, got {items:?}");
                };
                return (read_resp.state_hash, visible.clone());
            }
        }

        #[derive(Clone)]
        struct CountingProvider<P> {
            inner: P,
            snapshot_reads: Arc<AtomicUsize>,
            cold_read_delay: Duration,
        }

        impl<P: DurableDocumentStore> DurableDocumentStore for CountingProvider<P> {
            fn append_batch(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                changes: &[Vec<u8>],
            ) -> ProviderResult<AppendReceipt> {
                self.inner.append_batch(document_id, scope_id, changes)
            }

            fn append_validated_batch(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                changes: &[Arc<collab_history::ChangeRecord>],
            ) -> ProviderResult<AppendReceipt> {
                self.inner
                    .append_validated_batch(document_id, scope_id, changes)
            }

            fn load_actor_range(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                actor_id: ActorId,
                start_sequence: u64,
                end_sequence: u64,
            ) -> ProviderResult<ChangePage> {
                self.inner.load_actor_range(
                    document_id,
                    scope_id,
                    actor_id,
                    start_sequence,
                    end_sequence,
                )
            }

            fn load_by_ids(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                change_ids: &[ChangeId],
            ) -> ProviderResult<Vec<StoredChange>> {
                self.inner.load_by_ids(document_id, scope_id, change_ids)
            }

            fn load_after_cursor(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                cursor: Option<u64>,
                limit: usize,
            ) -> ProviderResult<ChangePage> {
                self.inner
                    .load_after_cursor(document_id, scope_id, cursor, limit)
            }

            fn read_latest_snapshot(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<Option<SnapshotRecord>> {
                self.snapshot_reads.fetch_add(1, Ordering::SeqCst);
                if !self.cold_read_delay.is_zero() {
                    std::thread::sleep(self.cold_read_delay);
                }
                self.inner.read_latest_snapshot(document_id, scope_id)
            }

            fn compare_and_swap_snapshot(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                expected_generation: u64,
                snapshot: SnapshotRecord,
            ) -> ProviderResult<bool> {
                self.inner.compare_and_swap_snapshot(
                    document_id,
                    scope_id,
                    expected_generation,
                    snapshot,
                )
            }

            fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
                self.inner.list_scopes(document_id)
            }

            fn health_check(&self) -> ProviderResult<ProviderHealth> {
                self.inner.health_check()
            }

            fn read_scope_lineage(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<collab_provider::ScopeLineage> {
                self.inner.read_scope_lineage(document_id, scope_id)
            }

            fn record_scope_predecessor(
                &self,
                record: collab_provider::ScopePredecessorRecord,
            ) -> ProviderResult<()> {
                self.inner.record_scope_predecessor(record)
            }

            fn seal_scope(&self, record: collab_provider::ScopeSealRecord) -> ProviderResult<()> {
                self.inner.seal_scope(record)
            }
        }

        #[tokio::test]
        async fn multi_room_isolates_thin_and_embedded_sessions_across_documents() {
            let doc_a = document(201);
            let scope_a = scope(201);
            let doc_b = document(202);
            let scope_b = scope(202);

            let relay = MultiRoomWebSocketRelay::new(
                MemoryProvider::default(),
                MultiRoomRelayConfig::default(),
            );
            assert_eq!(relay.loaded_room_count().await, 0);
            let (server, handles, url) = serve_multi_room(relay.clone()).await;

            // Room A: two thin clients + one embedded client.
            let (mut thin_a1, id_a1, _) = open_thin_session(&url, doc_a, scope_a).await;
            let (mut thin_a2, id_a2, _) = open_thin_session(&url, doc_a, scope_a).await;
            let emb_actor_a = actor(203);
            let mut emb_ws_a = connect_client(&url, emb_actor_a, doc_a, scope_a).await;
            let mut emb_runtime_a = DocumentRuntime::new(doc_a, scope_a, emb_actor_a);

            // Room B: two thin clients.
            let (mut thin_b1, id_b1, _) = open_thin_session(&url, doc_b, scope_b).await;
            let (mut thin_b2, id_b2, _) = open_thin_session(&url, doc_b, scope_b).await;

            assert_eq!(relay.loaded_room_count().await, 2);

            // 1. Seed root text on Room A (non-undoable) so subsequent InsertText undo/redo is clean.
            write_frame(
                &mut thin_a1,
                &WireFrame::command_execute(
                    id_a1,
                    doc_a,
                    scope_a,
                    2,
                    host_step_bytes(&Command::CreateRootText),
                    false,
                    None,
                ),
            )
            .await;
            let FramePayload::CommandResponse(seed_a_resp) = read_frame(&mut thin_a1).await.payload
            else {
                panic!("expected CommandResponse on thin_a1");
            };
            let text_a = match decode_created_identities(&seed_a_resp.created)
                .unwrap()
                .as_slice()
            {
                [CreatedIdentity::RootText(tid)] => *tid,
                other => panic!("expected single RootText, got {other:?}"),
            };
            let push_a2 = read_frame(&mut thin_a2).await;
            assert_eq!(
                (push_a2.frame_type, push_a2.document_id, push_a2.scope_id),
                (FrameType::PatchPush, doc_a, Some(scope_a))
            );
            let batch_a = read_frame(&mut emb_ws_a).await;
            assert_eq!(
                (batch_a.frame_type, batch_a.document_id, batch_a.scope_id),
                (FrameType::ChangeBatch, doc_a, Some(scope_a))
            );
            let FramePayload::ChangeBatch { changes } = batch_a.payload else {
                panic!("expected ChangeBatch");
            };
            for ch in changes {
                emb_runtime_a.apply_change(&ch).unwrap();
            }

            // 2. Undoable InsertText "alpha" by thin_a1 on Room A.
            write_frame(
                &mut thin_a1,
                &WireFrame::command_execute(
                    id_a1,
                    doc_a,
                    scope_a,
                    3,
                    host_step_bytes(&Command::InsertText {
                        text_id: text_a,
                        scalar_index: 0,
                        text: "alpha".into(),
                    }),
                    true,
                    Some("alpha-group".into()),
                ),
            )
            .await;
            let FramePayload::CommandResponse(ins_a_resp) = read_frame(&mut thin_a1).await.payload
            else {
                panic!("expected CommandResponse");
            };
            assert!(ins_a_resp.can_undo);
            assert_eq!(
                read_frame(&mut thin_a2).await.frame_type,
                FrameType::PatchPush
            );
            let FramePayload::ChangeBatch { changes } = read_frame(&mut emb_ws_a).await.payload
            else {
                panic!("expected ChangeBatch");
            };
            for ch in changes {
                emb_runtime_a.apply_change(&ch).unwrap();
            }
            assert_eq!(emb_runtime_a.visible_text(text_a), "alpha");

            // 3. Embedded client on Room A appends "!" via ChangeBatch -> fans out PatchPush to thin_a1 & thin_a2.
            let emb_commit = emb_runtime_a
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: text_a,
                        scalar_index: 5,
                        text: "!".into(),
                    }],
                )
                .unwrap();
            write_frame(
                &mut emb_ws_a,
                &WireFrame::change_batch(
                    emb_actor_a,
                    doc_a,
                    scope_a,
                    4,
                    vec![emb_commit.outbound_change],
                ),
            )
            .await;
            assert_eq!(read_frame(&mut emb_ws_a).await.frame_type, FrameType::Ack);
            assert_eq!(
                read_frame(&mut thin_a1).await.frame_type,
                FrameType::PatchPush
            );
            assert_eq!(
                read_frame(&mut thin_a2).await.frame_type,
                FrameType::PatchPush
            );

            // 4. PresenceUpdate on Room A reaches Room A peers only.
            write_frame(
                &mut thin_a1,
                &WireFrame::presence_update(id_a1, doc_a, scope_a, 1, b"cursor-a".to_vec()),
            )
            .await;
            let pres_a2 = read_frame(&mut thin_a2).await;
            assert_eq!(
                (pres_a2.frame_type, pres_a2.document_id),
                (FrameType::PresenceUpdate, doc_a)
            );
            let pres_emb = read_frame(&mut emb_ws_a).await;
            assert_eq!(
                (pres_emb.frame_type, pres_emb.document_id),
                (FrameType::PresenceUpdate, doc_a)
            );

            // 5. Room B independent authoring ("bravo").
            write_frame(
                &mut thin_b1,
                &WireFrame::command_execute(
                    id_b1,
                    doc_b,
                    scope_b,
                    2,
                    host_step_bytes(&Command::CreateRootText),
                    false,
                    None,
                ),
            )
            .await;
            let FramePayload::CommandResponse(seed_b_resp) = read_frame(&mut thin_b1).await.payload
            else {
                panic!("expected CommandResponse on thin_b1");
            };
            let text_b = match decode_created_identities(&seed_b_resp.created)
                .unwrap()
                .as_slice()
            {
                [CreatedIdentity::RootText(tid)] => *tid,
                other => panic!("expected single RootText on doc_b, got {other:?}"),
            };
            let push_b2 = read_frame(&mut thin_b2).await;
            assert_eq!(
                (push_b2.frame_type, push_b2.document_id, push_b2.scope_id),
                (FrameType::PatchPush, doc_b, Some(scope_b))
            );

            write_frame(
                &mut thin_b1,
                &WireFrame::command_execute(
                    id_b1,
                    doc_b,
                    scope_b,
                    3,
                    host_step_bytes(&Command::InsertText {
                        text_id: text_b,
                        scalar_index: 0,
                        text: "bravo".into(),
                    }),
                    true,
                    None,
                ),
            )
            .await;
            assert_eq!(
                read_frame(&mut thin_b1).await.frame_type,
                FrameType::CommandResponse
            );
            assert_eq!(
                read_frame(&mut thin_b2).await.frame_type,
                FrameType::PatchPush
            );

            // 6. Thin undo & redo on Room A stays strictly isolated to thin_a1's edits in Room A.
            write_frame(
                &mut thin_a1,
                &WireFrame::command_undo(id_a1, doc_a, scope_a, 5),
            )
            .await;
            let FramePayload::CommandResponse(undo_a_resp) = read_frame(&mut thin_a1).await.payload
            else {
                panic!("expected CommandResponse for undo");
            };
            assert!(undo_a_resp.change_id.is_some());
            assert!(undo_a_resp.can_redo);
            assert_eq!(
                read_frame(&mut thin_a2).await.frame_type,
                FrameType::PatchPush
            );
            let FramePayload::ChangeBatch { changes } = read_frame(&mut emb_ws_a).await.payload
            else {
                panic!("expected ChangeBatch for undo");
            };
            for ch in changes {
                emb_runtime_a.apply_change(&ch).unwrap();
            }
            assert_eq!(emb_runtime_a.visible_text(text_a), "!");

            write_frame(
                &mut thin_a1,
                &WireFrame::command_redo(id_a1, doc_a, scope_a, 6),
            )
            .await;
            let FramePayload::CommandResponse(redo_a_resp) = read_frame(&mut thin_a1).await.payload
            else {
                panic!("expected CommandResponse for redo");
            };
            assert!(redo_a_resp.change_id.is_some());
            assert_eq!(
                read_frame(&mut thin_a2).await.frame_type,
                FrameType::PatchPush
            );
            let FramePayload::ChangeBatch { changes } = read_frame(&mut emb_ws_a).await.payload
            else {
                panic!("expected ChangeBatch for redo");
            };
            for ch in changes {
                emb_runtime_a.apply_change(&ch).unwrap();
            }
            assert_eq!(emb_runtime_a.visible_text(text_a), "alpha!");

            // thin_b2 undo is a no-op and Room B never received any Room A frames.
            write_frame(
                &mut thin_b2,
                &WireFrame::command_undo(id_b2, doc_b, scope_b, 4),
            )
            .await;
            let FramePayload::CommandResponse(noop_b2) = read_frame(&mut thin_b2).await.payload
            else {
                panic!("expected CommandResponse on thin_b2");
            };
            assert_eq!(noop_b2.change_id, None);

            let (hash_a_thin, visible_a) =
                read_text_view(&mut thin_a2, id_a2, doc_a, scope_a, 7, text_a).await;
            let (hash_b_thin, visible_b) =
                read_text_view(&mut thin_b2, id_b2, doc_b, scope_b, 5, text_b).await;
            assert_eq!(visible_a, "alpha!");
            assert_eq!(visible_b, "bravo");
            assert_eq!(hash_a_thin, emb_runtime_a.state_hash().unwrap());
            assert_ne!(hash_a_thin, hash_b_thin);

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[tokio::test]
        async fn multi_room_coalesces_concurrent_cold_open_on_same_room() {
            let data_dir = temp_multi_room_dir("coalesce-cold-open");
            let fs_provider = FileSystemProvider::open(&data_dir).unwrap();
            let snapshot_reads = Arc::new(AtomicUsize::new(0));
            let provider = CountingProvider {
                inner: fs_provider,
                snapshot_reads: Arc::clone(&snapshot_reads),
                cold_read_delay: Duration::from_millis(25),
            };
            let relay = MultiRoomWebSocketRelay::new(provider, MultiRoomRelayConfig::default());
            let (server, handles, url) = serve_multi_room(relay.clone()).await;

            let doc_a = document(210);
            let scope_a = scope(210);
            let barrier = Arc::new(tokio::sync::Barrier::new(6));
            let mut join_tasks = Vec::with_capacity(6);
            for _ in 0..6 {
                let url = url.clone();
                let barrier = Arc::clone(&barrier);
                join_tasks.push(tokio::spawn(async move {
                    let (mut socket, _) = connect_async(&url).await.unwrap();
                    barrier.wait().await;
                    let open = WireFrame::client_open(
                        doc_a,
                        scope_a,
                        1,
                        DEFAULT_MAX_FRAME_BYTES as u64,
                        true,
                    );
                    write_frame(&mut socket, &open).await;
                    let resp = read_frame(&mut socket).await;
                    assert_eq!(resp.frame_type, FrameType::ServerOpen);
                    let FramePayload::ServerOpen(server_open) = resp.payload else {
                        panic!("expected ServerOpen");
                    };
                    (socket, resp.session_id, server_open)
                }));
            }

            let mut clients = Vec::with_capacity(6);
            for task in join_tasks {
                clients.push(task.await.unwrap());
            }

            assert_eq!(relay.loaded_room_count().await, 1);
            assert_eq!(
                snapshot_reads.load(Ordering::SeqCst),
                1,
                "concurrent cold opens on the same (DocumentId, ScopeId) must coalesce into one recovery"
            );

            let actor_ids: BTreeSet<ActorId> = clients
                .iter()
                .map(|(_, actor_id, _)| {
                    assert_ne!(*actor_id, ActorId::from_bytes([0; 16]));
                    *actor_id
                })
                .collect();
            assert_eq!(
                actor_ids.len(),
                6,
                "all 6 thin sessions must get distinct ActorIds"
            );

            // Write by client 0 fans out PatchPush to all other 5 clients.
            let (writer_sock, writer_id, _) = &mut clients[0];
            write_frame(
                writer_sock,
                &WireFrame::command_execute(
                    *writer_id,
                    doc_a,
                    scope_a,
                    2,
                    host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                ),
            )
            .await;
            let FramePayload::CommandResponse(cmd_resp) = read_frame(writer_sock).await.payload
            else {
                panic!("expected CommandResponse on client 0");
            };
            let expected_hash = cmd_resp.state_hash;

            for (peer_sock, _, _) in &mut clients[1..] {
                let push_frame = read_frame(peer_sock).await;
                assert_eq!(push_frame.frame_type, FrameType::PatchPush);
                let FramePayload::PatchPush(push) = push_frame.payload else {
                    panic!("expected PatchPush");
                };
                assert_eq!(push.state_hash, expected_hash);
            }

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
            let _ = std::fs::remove_dir_all(data_dir);
        }

        #[tokio::test]
        async fn multi_room_evicts_idle_quiescent_rooms_and_preserves_durable_history_or_nacks_when_all_active(
        ) {
            let data_dir = temp_multi_room_dir("eviction");
            let provider = FileSystemProvider::open(&data_dir).unwrap();
            let config = MultiRoomRelayConfig {
                max_loaded_rooms: 2,
                room_config: RelayRoomConfig {
                    snapshot_every_changes: 1,
                    ..RelayRoomConfig::default()
                },
                ..MultiRoomRelayConfig::default()
            };
            let relay = MultiRoomWebSocketRelay::new(provider.clone(), config);
            let (server, handles, url) = serve_multi_room(relay.clone()).await;

            let doc_1 = document(221);
            let scope_1 = scope(221);
            let doc_2 = document(222);
            let scope_2 = scope(222);
            let doc_3 = document(223);
            let scope_3 = scope(223);
            let doc_4 = document(224);
            let scope_4 = scope(224);

            // 1. Open room 1, create + attach a paragraph block + insert text, await snapshot quiescence, then disconnect.
            let (para_id, para_text_id, expected_room1_hash) = {
                let (mut ws1, id1, _) = open_thin_session(&url, doc_1, scope_1).await;
                let dummy_rt = DocumentRuntime::new(doc_1, scope_1, actor(1));
                let create_para =
                    create_text_block_command(&dummy_rt, TextBlockKind::Paragraph).unwrap();
                write_frame(
                    &mut ws1,
                    &WireFrame::command_execute(
                        id1,
                        doc_1,
                        scope_1,
                        2,
                        host_step_bytes(&create_para),
                        true,
                        None,
                    ),
                )
                .await;
                let FramePayload::CommandResponse(c_resp) = read_frame(&mut ws1).await.payload
                else {
                    panic!("expected CommandResponse for CreateComponent");
                };
                let created = decode_created_identities(&c_resp.created).unwrap();
                let (cid, tid): (ComponentId, TextId) = match created.as_slice() {
                    [CreatedIdentity::Component(cid), CreatedIdentity::Text(tid)] => (*cid, *tid),
                    other => panic!("unexpected paragraph created identities: {other:?}"),
                };

                write_frame(
                    &mut ws1,
                    &WireFrame::command_execute(
                        id1,
                        doc_1,
                        scope_1,
                        3,
                        host_step_bytes(&Command::AttachComponent {
                            component_id: cid,
                            target: PlacementTarget::ScopeRoot,
                            before: BlockRef::Start,
                            after: BlockRef::End,
                        }),
                        true,
                        None,
                    ),
                )
                .await;
                assert_eq!(
                    read_frame(&mut ws1).await.frame_type,
                    FrameType::CommandResponse
                );

                write_frame(
                    &mut ws1,
                    &WireFrame::command_execute(
                        id1,
                        doc_1,
                        scope_1,
                        4,
                        host_step_bytes(&Command::InsertText {
                            text_id: tid,
                            scalar_index: 0,
                            text: "durable evicted paragraph".into(),
                        }),
                        true,
                        None,
                    ),
                )
                .await;
                let FramePayload::CommandResponse(ins_resp) = read_frame(&mut ws1).await.payload
                else {
                    panic!("expected CommandResponse for InsertText");
                };

                // Wait until at least one background snapshot is persisted on disk and any
                // in-flight snapshot write completes (changes 2..=3 submitted while generation 1's
                // fsync is in flight coalesce into the durable change-log tail).
                let room1_relay = match relay.rooms.lock().unwrap().get(&(doc_1, scope_1)) {
                    Some(RoomSlotEntry::Ready { relay: r, .. }) => Arc::clone(r),
                    _ => panic!("expected (doc_1, scope_1) to be Ready"),
                };
                for _ in 0..200 {
                    if !room1_relay.has_in_flight_snapshot().await
                        && provider
                            .read_latest_snapshot(doc_1, scope_1)
                            .unwrap()
                            .is_some_and(|snap| snap.ingest_cursor >= 1)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(!room1_relay.has_in_flight_snapshot().await);
                assert!(provider
                    .read_latest_snapshot(doc_1, scope_1)
                    .unwrap()
                    .is_some_and(|snap| snap.ingest_cursor >= 1));
                drop(room1_relay);

                let _ = ws1.close(None).await;
                (cid, tid, ins_resp.state_hash)
            };
            let _ = para_id;

            // Wait for the server task for room 1 to observe socket close and release its connection guard.
            for _ in 0..200 {
                let is_disconnected = {
                    let map = relay.rooms.lock().unwrap();
                    match map.get(&(doc_1, scope_1)) {
                        Some(RoomSlotEntry::Ready {
                            relay: r,
                            active_connections,
                        }) => {
                            active_connections.load(Ordering::Acquire) == 0
                                && r.active_session_count() == 0
                        }
                        _ => false,
                    }
                };
                if is_disconnected {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(relay.loaded_room_count().await, 1);

            // 2. Open room 2 (active) and room 3 (active) -> room 1 is evicted so loaded_room_count == 2.
            let (mut ws2, _id2, _) = open_thin_session(&url, doc_2, scope_2).await;
            assert_eq!(relay.loaded_room_count().await, 2);
            let (ws3, _id3, _) = open_thin_session(&url, doc_3, scope_3).await;
            assert_eq!(relay.loaded_room_count().await, 2);

            // 3. While rooms 2 and 3 remain active, opening room 4 receives transient BlockingCapacityExhausted Nack + Close.
            {
                let (mut ws4, _) = connect_async(&url).await.unwrap();
                let open4 = WireFrame::client_open(
                    doc_4,
                    scope_4,
                    9,
                    DEFAULT_MAX_FRAME_BYTES as u64,
                    false,
                );
                write_frame(&mut ws4, &open4).await;
                let nack_frame = read_frame(&mut ws4).await;
                assert_eq!(nack_frame.frame_type, FrameType::Nack);
                assert_eq!(nack_frame.document_id, doc_4);
                assert_eq!(nack_frame.scope_id, Some(scope_4));
                assert_eq!(nack_frame.request_id, Some(9));
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!("expected Nack payload");
                };
                assert_eq!(nack.code, "BlockingCapacityExhausted");
                let close_frame = read_frame(&mut ws4).await;
                assert_eq!(close_frame.frame_type, FrameType::Close);
                assert_eq!(close_frame.document_id, doc_4);
                assert_eq!(close_frame.scope_id, Some(scope_4));
            }
            assert_eq!(relay.loaded_room_count().await, 2);

            // 4. Disconnect room 2 and re-open room 1 -> room 2 is evicted and room 1 recovers durable paragraph + state_hash!
            let _ = ws2.close(None).await;
            drop(ws2);
            for _ in 0..200 {
                let is_disconnected = {
                    let map = relay.rooms.lock().unwrap();
                    match map.get(&(doc_2, scope_2)) {
                        Some(RoomSlotEntry::Ready {
                            relay: r,
                            active_connections,
                        }) => {
                            active_connections.load(Ordering::Acquire) == 0
                                && r.active_session_count() == 0
                        }
                        _ => false,
                    }
                };
                if is_disconnected {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            let (mut ws1_reopen, id1_reopen, open1_reopen) =
                open_thin_session(&url, doc_1, scope_1).await;
            assert_eq!(relay.loaded_room_count().await, 2);
            assert_eq!(open1_reopen.state_hash, expected_room1_hash);
            let (read_hash, visible_text) =
                read_text_view(&mut ws1_reopen, id1_reopen, doc_1, scope_1, 2, para_text_id).await;
            assert_eq!(read_hash, expected_room1_hash);
            assert_eq!(visible_text, "durable evicted paragraph");

            drop(ws1_reopen);
            drop(ws3);
            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
            let _ = std::fs::remove_dir_all(data_dir);
        }

        #[tokio::test]
        async fn multi_room_invalid_handshake_creates_zero_phantom_filesystem_scopes() {
            let data_dir = temp_multi_room_dir("zero-phantom");
            let provider = FileSystemProvider::open(&data_dir).unwrap();
            let relay =
                MultiRoomWebSocketRelay::new(provider.clone(), MultiRoomRelayConfig::default());
            let (server, handles, url) = serve_multi_room(relay.clone()).await;

            let doc_bad1 = document(231);
            let scope_bad1 = scope(231);
            let doc_bad2 = document(232);
            let scope_bad2 = scope(232);
            let doc_bad3 = document(233);
            let scope_bad3 = scope(233);

            // 1. Invalid ClientOpen (non-zero session_id).
            {
                let (mut ws, _) = connect_async(&url).await.unwrap();
                let mut bad_open = WireFrame::client_open(doc_bad1, scope_bad1, 11, 1024, true);
                bad_open.session_id = actor(9);
                write_frame(&mut ws, &bad_open).await;
                let nack_frame = read_frame(&mut ws).await;
                assert_eq!(nack_frame.frame_type, FrameType::Nack);
                assert_eq!(nack_frame.document_id, doc_bad1);
                assert_eq!(nack_frame.scope_id, Some(scope_bad1));
                assert_eq!(nack_frame.request_id, Some(11));
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!("expected Nack");
                };
                assert_eq!(nack.code, "InvalidHello");
                let close_frame = read_frame(&mut ws).await;
                assert_eq!(close_frame.frame_type, FrameType::Close);
            }

            // 2. Unsupported protocol_version = 99.
            {
                let (mut ws, _) = connect_async(&url).await.unwrap();
                let v99_bytes = encode(
                    &canonical_map(vec![
                        (
                            CborValue::Text("protocol_version".into()),
                            CborValue::Int(99),
                        ),
                        (CborValue::Text("frame_type".into()), CborValue::Int(14)),
                        (CborValue::Text("session_id".into()), actor(77).to_cbor()),
                        (CborValue::Text("document_id".into()), doc_bad2.to_cbor()),
                        (CborValue::Text("scope_id".into()), scope_bad2.to_cbor()),
                        (CborValue::Text("request_id".into()), CborValue::Int(42)),
                        (
                            CborValue::Text("payload".into()),
                            CborValue::Array(vec![CborValue::Int(1024), CborValue::Bool(true)]),
                        ),
                        (CborValue::Text("checksum".into()), CborValue::Null),
                    ])
                    .unwrap(),
                )
                .unwrap();
                ws.send(Message::Binary(v99_bytes)).await.unwrap();
                let nack_frame = read_frame(&mut ws).await;
                assert_eq!(nack_frame.frame_type, FrameType::Nack);
                assert_eq!(nack_frame.session_id, actor(77));
                assert_eq!(nack_frame.document_id, doc_bad2);
                assert_eq!(nack_frame.scope_id, Some(scope_bad2));
                assert_eq!(nack_frame.request_id, Some(42));
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!("expected Nack");
                };
                assert_eq!(nack.code, "UnsupportedArtifactVersion");
                assert_eq!(nack.artifact, Some(ArtifactKind::SyncProtocolFrame));
                assert_eq!(nack.offered_versions, vec![99]);
                assert_eq!(nack.supported_versions, vec![WIRE_PROTOCOL_VERSION]);
                let close_frame = read_frame(&mut ws).await;
                assert_eq!(close_frame.frame_type, FrameType::Close);
                assert_eq!(close_frame.document_id, doc_bad2);
                assert_eq!(close_frame.scope_id, Some(scope_bad2));
            }

            // 3. Invalid ClientHello (official registry SHA mismatch).
            {
                let (mut ws, _) = connect_async(&url).await.unwrap();
                let wrong_registry = ComponentRegistryIdentity {
                    hash: collab_types::ComponentRegistryHash::from_bytes([0xaa; 32]),
                };
                let bad_hello =
                    WireFrame::client_hello(actor(88), doc_bad3, scope_bad3, 1024, wrong_registry);
                write_frame(&mut ws, &bad_hello).await;
                let nack_frame = read_frame(&mut ws).await;
                assert_eq!(nack_frame.frame_type, FrameType::Nack);
                assert_eq!(nack_frame.document_id, doc_bad3);
                assert_eq!(nack_frame.scope_id, Some(scope_bad3));
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!("expected Nack");
                };
                assert_eq!(nack.code, "ComponentRegistryMismatch");
                let close_frame = read_frame(&mut ws).await;
                assert_eq!(close_frame.frame_type, FrameType::Close);
            }

            assert_eq!(relay.loaded_room_count().await, 0);
            assert!(provider.list_scopes(doc_bad1).unwrap().is_empty());
            assert!(provider.list_scopes(doc_bad2).unwrap().is_empty());
            assert!(provider.list_scopes(doc_bad3).unwrap().is_empty());
            assert_eq!(
                std::fs::read_dir(&data_dir)
                    .unwrap()
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_name() != ".arca9-provider.lock")
                    .count(),
                0,
                "data_dir must contain zero phantom scope directories"
            );
            assert!(
                !data_dir.join("documents").exists(),
                "data_dir/documents must not exist"
            );

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
            let _ = std::fs::remove_dir_all(data_dir);
        }

        struct CasGateState {
            entered: bool,
            released: bool,
        }

        #[derive(Clone)]
        struct BlockingCasProvider<P> {
            inner: P,
            gated_room: (DocumentId, ScopeId),
            armed: Arc<std::sync::atomic::AtomicBool>,
            gate: Arc<(SyncMutex<CasGateState>, std::sync::Condvar)>,
            entered_notify: Arc<Notify>,
        }

        impl<P: DurableDocumentStore> DurableDocumentStore for BlockingCasProvider<P> {
            fn append_batch(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                changes: &[Vec<u8>],
            ) -> ProviderResult<AppendReceipt> {
                self.inner.append_batch(document_id, scope_id, changes)
            }

            fn append_validated_batch(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                changes: &[Arc<collab_history::ChangeRecord>],
            ) -> ProviderResult<AppendReceipt> {
                self.inner
                    .append_validated_batch(document_id, scope_id, changes)
            }

            fn load_actor_range(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                actor_id: ActorId,
                start_sequence: u64,
                end_sequence: u64,
            ) -> ProviderResult<ChangePage> {
                self.inner.load_actor_range(
                    document_id,
                    scope_id,
                    actor_id,
                    start_sequence,
                    end_sequence,
                )
            }

            fn load_by_ids(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                change_ids: &[ChangeId],
            ) -> ProviderResult<Vec<StoredChange>> {
                self.inner.load_by_ids(document_id, scope_id, change_ids)
            }

            fn load_after_cursor(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                cursor: Option<u64>,
                limit: usize,
            ) -> ProviderResult<ChangePage> {
                self.inner
                    .load_after_cursor(document_id, scope_id, cursor, limit)
            }

            fn read_latest_snapshot(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<Option<SnapshotRecord>> {
                self.inner.read_latest_snapshot(document_id, scope_id)
            }

            fn compare_and_swap_snapshot(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                expected_generation: u64,
                snapshot: SnapshotRecord,
            ) -> ProviderResult<bool> {
                if (document_id, scope_id) == self.gated_room && self.armed.load(Ordering::SeqCst) {
                    let (lock, cvar) = &*self.gate;
                    let mut state = lock.lock().unwrap();
                    if !state.entered {
                        state.entered = true;
                        self.entered_notify.notify_waiters();
                    }
                    while !state.released {
                        state = cvar.wait(state).unwrap();
                    }
                }
                self.inner.compare_and_swap_snapshot(
                    document_id,
                    scope_id,
                    expected_generation,
                    snapshot,
                )
            }

            fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
                self.inner.list_scopes(document_id)
            }

            fn health_check(&self) -> ProviderResult<ProviderHealth> {
                self.inner.health_check()
            }

            fn read_scope_lineage(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<collab_provider::ScopeLineage> {
                self.inner.read_scope_lineage(document_id, scope_id)
            }

            fn record_scope_predecessor(
                &self,
                record: collab_provider::ScopePredecessorRecord,
            ) -> ProviderResult<()> {
                self.inner.record_scope_predecessor(record)
            }

            fn seal_scope(&self, record: collab_provider::ScopeSealRecord) -> ProviderResult<()> {
                self.inner.seal_scope(record)
            }
        }

        #[tokio::test]
        async fn multi_room_does_not_evict_idle_room_while_background_snapshot_is_in_flight() {
            let doc_1 = document(241);
            let scope_1 = scope(241);
            let doc_2 = document(242);
            let scope_2 = scope(242);

            let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let gate = Arc::new((
                SyncMutex::new(CasGateState {
                    entered: false,
                    released: false,
                }),
                std::sync::Condvar::new(),
            ));
            let entered_notify = Arc::new(Notify::new());
            let inner_provider = MemoryProvider::default();
            let provider = BlockingCasProvider {
                inner: inner_provider.clone(),
                gated_room: (doc_1, scope_1),
                armed: Arc::clone(&armed),
                gate: Arc::clone(&gate),
                entered_notify: Arc::clone(&entered_notify),
            };

            let config = MultiRoomRelayConfig {
                max_loaded_rooms: 1,
                room_config: RelayRoomConfig {
                    snapshot_every_changes: 1,
                    ..RelayRoomConfig::default()
                },
                ..MultiRoomRelayConfig::default()
            };
            let relay = MultiRoomWebSocketRelay::new(provider, config);
            let (server, handles, url) = serve_multi_room(relay.clone()).await;

            // 1. Open (doc_1, scope_1), create a root text, wait for initial snapshot to settle,
            //    then arm the CAS gate and insert text so generation-2 snapshot blocks in flight.
            let (root_text_id, expected_room1_hash) = {
                let (mut ws1, id1, _) = open_thin_session(&url, doc_1, scope_1).await;
                write_frame(
                    &mut ws1,
                    &WireFrame::command_execute(
                        id1,
                        doc_1,
                        scope_1,
                        2,
                        host_step_bytes(&Command::CreateRootText),
                        true,
                        None,
                    ),
                )
                .await;
                let FramePayload::CommandResponse(create_resp) = read_frame(&mut ws1).await.payload
                else {
                    panic!("expected CommandResponse for CreateRootText");
                };
                let tid = match decode_created_identities(&create_resp.created)
                    .unwrap()
                    .as_slice()
                {
                    [CreatedIdentity::RootText(tid)] => *tid,
                    other => panic!("expected RootText identity, got {other:?}"),
                };

                for _ in 0..200 {
                    if inner_provider
                        .latest_snapshot_generation(doc_1, scope_1)
                        .unwrap()
                        .is_some_and(|generation| generation >= 1)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let room1_relay = match relay.rooms.lock().unwrap().get(&(doc_1, scope_1)) {
                    Some(RoomSlotEntry::Ready { relay, .. }) => Arc::clone(relay),
                    _ => panic!("expected (doc_1, scope_1) to be Ready"),
                };
                for _ in 0..200 {
                    if !room1_relay.has_in_flight_snapshot().await {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                drop(room1_relay);

                let notified = entered_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                armed.store(true, Ordering::SeqCst);

                write_frame(
                    &mut ws1,
                    &WireFrame::command_execute(
                        id1,
                        doc_1,
                        scope_1,
                        3,
                        host_step_bytes(&Command::InsertText {
                            text_id: tid,
                            scalar_index: 0,
                            text: "snapshot-in-flight durable text".into(),
                        }),
                        true,
                        None,
                    ),
                )
                .await;
                let FramePayload::CommandResponse(ins_resp) = read_frame(&mut ws1).await.payload
                else {
                    panic!("expected CommandResponse for InsertText");
                };

                if !gate.0.lock().unwrap().entered {
                    tokio::time::timeout(Duration::from_secs(5), notified)
                        .await
                        .expect("timed out waiting for compare_and_swap_snapshot to enter");
                }

                let _ = ws1.close(None).await;
                (tid, ins_resp.state_hash)
            };

            // Wait until (doc_1, scope_1) has active_connections == 0 && active_session_count == 0
            // while its background snapshot remains blocked in compare_and_swap_snapshot.
            for _ in 0..200 {
                let is_disconnected = {
                    let map = relay.rooms.lock().unwrap();
                    match map.get(&(doc_1, scope_1)) {
                        Some(RoomSlotEntry::Ready {
                            relay: r,
                            active_connections,
                        }) => {
                            active_connections.load(Ordering::Acquire) == 0
                                && r.active_session_count() == 0
                        }
                        _ => false,
                    }
                };
                if is_disconnected {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            {
                let room1_relay = match relay.rooms.lock().unwrap().get(&(doc_1, scope_1)) {
                    Some(RoomSlotEntry::Ready {
                        relay: r,
                        active_connections,
                    }) => {
                        assert_eq!(active_connections.load(Ordering::Acquire), 0);
                        assert_eq!(r.active_session_count(), 0);
                        Arc::clone(r)
                    }
                    _ => panic!("expected (doc_1, scope_1) to remain loaded"),
                };
                assert!(
                    room1_relay.has_in_flight_snapshot().await,
                    "background snapshot must still be in flight while CAS is gated"
                );
            }

            // 2. Attempt ClientOpen on (doc_2, scope_2) at max_loaded_rooms == 1:
            //    (doc_1, scope_1) MUST NOT be evicted, and (doc_2, scope_2) receives transient
            //    BlockingCapacityExhausted Nack + Close.
            {
                let (mut ws2_blocked, _) = connect_async(&url).await.unwrap();
                let open2 = WireFrame::client_open(
                    doc_2,
                    scope_2,
                    7,
                    DEFAULT_MAX_FRAME_BYTES as u64,
                    false,
                );
                write_frame(&mut ws2_blocked, &open2).await;
                let nack_frame = read_frame(&mut ws2_blocked).await;
                assert_eq!(nack_frame.frame_type, FrameType::Nack);
                assert_eq!(nack_frame.document_id, doc_2);
                assert_eq!(nack_frame.scope_id, Some(scope_2));
                assert_eq!(nack_frame.request_id, Some(7));
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!("expected Nack payload");
                };
                assert_eq!(nack.code, "BlockingCapacityExhausted");
                let close_frame = read_frame(&mut ws2_blocked).await;
                assert_eq!(close_frame.frame_type, FrameType::Close);
                assert_eq!(close_frame.document_id, doc_2);
                assert_eq!(close_frame.scope_id, Some(scope_2));
            }
            assert_eq!(relay.loaded_room_count().await, 1);
            assert!(
                relay.rooms.lock().unwrap().contains_key(&(doc_1, scope_1)),
                "(doc_1, scope_1) must not be evicted while snapshot_in_flight == true"
            );

            // 3. Release the blocked CAS and wait until !has_in_flight_snapshot.
            {
                let (lock, cvar) = &*gate;
                let mut state = lock.lock().unwrap();
                state.released = true;
                cvar.notify_all();
            }
            {
                let room1_relay = match relay.rooms.lock().unwrap().get(&(doc_1, scope_1)) {
                    Some(RoomSlotEntry::Ready { relay: r, .. }) => Arc::clone(r),
                    _ => panic!("expected (doc_1, scope_1) to remain loaded"),
                };
                for _ in 0..200 {
                    if !room1_relay.has_in_flight_snapshot().await {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert!(
                    !room1_relay.has_in_flight_snapshot().await,
                    "snapshot_in_flight must clear after CAS completes"
                );
            }
            assert_eq!(
                inner_provider
                    .latest_snapshot_generation(doc_1, scope_1)
                    .unwrap(),
                Some(2)
            );

            // 4. Retry ClientOpen on (doc_2, scope_2): (doc_1, scope_1) is now evicted and (doc_2, scope_2) succeeds.
            let (mut ws2, _id2, _) = open_thin_session(&url, doc_2, scope_2).await;
            assert_eq!(relay.loaded_room_count().await, 1);
            assert!(!relay.rooms.lock().unwrap().contains_key(&(doc_1, scope_1)));
            assert!(relay.rooms.lock().unwrap().contains_key(&(doc_2, scope_2)));

            // 5. Disconnect (doc_2, scope_2) and re-open (doc_1, scope_1) to verify durable recovery.
            let _ = ws2.close(None).await;
            drop(ws2);
            for _ in 0..200 {
                let is_disconnected = {
                    let map = relay.rooms.lock().unwrap();
                    match map.get(&(doc_2, scope_2)) {
                        Some(RoomSlotEntry::Ready {
                            relay: r,
                            active_connections,
                        }) => {
                            active_connections.load(Ordering::Acquire) == 0
                                && r.active_session_count() == 0
                        }
                        _ => false,
                    }
                };
                if is_disconnected {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            let (mut ws1_reopen, id1_reopen, open1_reopen) =
                open_thin_session(&url, doc_1, scope_1).await;
            assert_eq!(relay.loaded_room_count().await, 1);
            assert_eq!(open1_reopen.state_hash, expected_room1_hash);
            let (read_hash, visible_text) =
                read_text_view(&mut ws1_reopen, id1_reopen, doc_1, scope_1, 2, root_text_id).await;
            assert_eq!(read_hash, expected_room1_hash);
            assert_eq!(visible_text, "snapshot-in-flight durable text");

            drop(ws1_reopen);
            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[test]
        fn wire_frames_21_to_25_and_command_execute_reapply_plan_round_trip_and_reject_malformed_cbor(
        ) {
            let expected_tags: Vec<u64> = (1..=25).collect();
            assert_eq!(WIRE_PROTOCOL_FRAME_TAGS, expected_tags.as_slice());

            let sess = actor(31);
            let doc_1 = document(31);
            let scope_1 = scope(31);
            let doc_2 = document(32);
            let scope_2 = scope(32);
            let hash_a = KernelStateHash::from_bytes([0x41; 32]);
            let hash_b = KernelStateHash::from_bytes([0x42; 32]);
            let head_1 = ChangeId::from_bytes([0x11; 32]);
            let head_2 = ChangeId::from_bytes([0x22; 32]);

            let pred = collab_types::PredecessorLink {
                predecessor_document_id: doc_1,
                predecessor_scope_id: scope_1,
                predecessor_state_hash: hash_a,
                predecessor_heads: [head_1, head_2].into_iter().collect(),
            };
            let seal = collab_types::DocumentSeal {
                successor_document_id: doc_2,
                successor_scope_id: scope_2,
                sealed_state_hash: hash_b,
                sealed_heads: [head_1].into_iter().collect(),
            };

            let frames = vec![
                WireFrame::command_execute_reapply_plan(
                    sess,
                    doc_2,
                    scope_2,
                    10,
                    vec![0xa1, 0x01, 0x02],
                    true,
                    Some("reapply-grp".into()),
                ),
                WireFrame::seal_request(sess, doc_1, scope_1, 11, doc_2, scope_2),
                WireFrame::lineage_request(sess, doc_1, scope_1, 12),
                WireFrame::scope_lineage(
                    sess,
                    doc_1,
                    scope_1,
                    Some(12),
                    Some(pred.clone()),
                    Some(seal.clone()),
                ),
                WireFrame::scope_lineage(sess, doc_1, scope_1, None, None, Some(seal)),
                WireFrame::plan_reapply_changes(
                    sess,
                    doc_1,
                    scope_1,
                    13,
                    vec![vec![1, 2, 3], vec![4, 5]],
                ),
                WireFrame::plan_reapply_commands(sess, doc_1, scope_1, 14, vec![vec![9, 8, 7]]),
                WireFrame::plan_reapply_response(sess, doc_1, scope_1, 15, vec![0xca, 0xfe]),
            ];

            for frame in frames {
                let encoded = frame.encode().unwrap();
                let into_encoded = frame.clone().into_encoded().unwrap();
                assert_eq!(encoded, into_encoded);
                let decoded = WireFrame::decode(&encoded).unwrap();
                assert_eq!(decoded, frame);
            }

            // Reject non-null LineageRequest payload:
            let bad_lineage_req = canonical_map(vec![
                (
                    CborValue::Text("protocol_version".into()),
                    CborValue::Int(WIRE_PROTOCOL_VERSION as i128),
                ),
                (CborValue::Text("frame_type".into()), CborValue::Int(22)),
                (CborValue::Text("session_id".into()), sess.to_cbor()),
                (CborValue::Text("document_id".into()), doc_1.to_cbor()),
                (CborValue::Text("scope_id".into()), scope_1.to_cbor()),
                (CborValue::Text("request_id".into()), CborValue::Int(1)),
                (
                    CborValue::Text("payload".into()),
                    CborValue::Array(Vec::new()),
                ),
                (CborValue::Text("checksum".into()), CborValue::Null),
            ])
            .unwrap();
            assert!(WireFrame::decode(&encode(&bad_lineage_req).unwrap()).is_err());

            // Reject unsorted or duplicate heads in ScopeLineage (23):
            for bad_heads in [
                vec![head_2.to_cbor(), head_1.to_cbor()],
                vec![head_1.to_cbor(), head_1.to_cbor()],
            ] {
                let bad_scope_lineage = canonical_map(vec![
                    (
                        CborValue::Text("protocol_version".into()),
                        CborValue::Int(WIRE_PROTOCOL_VERSION as i128),
                    ),
                    (CborValue::Text("frame_type".into()), CborValue::Int(23)),
                    (CborValue::Text("session_id".into()), sess.to_cbor()),
                    (CborValue::Text("document_id".into()), doc_1.to_cbor()),
                    (CborValue::Text("scope_id".into()), scope_1.to_cbor()),
                    (CborValue::Text("request_id".into()), CborValue::Int(1)),
                    (
                        CborValue::Text("payload".into()),
                        CborValue::Array(vec![
                            CborValue::Array(vec![
                                doc_1.to_cbor(),
                                scope_1.to_cbor(),
                                hash_a.to_cbor(),
                                CborValue::Array(bad_heads),
                            ]),
                            CborValue::Null,
                        ]),
                    ),
                    (CborValue::Text("checksum".into()), CborValue::Null),
                ])
                .unwrap();
                assert!(WireFrame::decode(&encode(&bad_scope_lineage).unwrap()).is_err());
            }

            // Reject invalid PlanReapplyRequest discriminator:
            let bad_plan_req = canonical_map(vec![
                (
                    CborValue::Text("protocol_version".into()),
                    CborValue::Int(WIRE_PROTOCOL_VERSION as i128),
                ),
                (CborValue::Text("frame_type".into()), CborValue::Int(24)),
                (CborValue::Text("session_id".into()), sess.to_cbor()),
                (CborValue::Text("document_id".into()), doc_1.to_cbor()),
                (CborValue::Text("scope_id".into()), scope_1.to_cbor()),
                (CborValue::Text("request_id".into()), CborValue::Int(1)),
                (
                    CborValue::Text("payload".into()),
                    CborValue::Array(vec![CborValue::Int(2), CborValue::Array(Vec::new())]),
                ),
                (CborValue::Text("checksum".into()), CborValue::Null),
            ])
            .unwrap();
            assert!(WireFrame::decode(&encode(&bad_plan_req).unwrap()).is_err());
        }

        #[tokio::test]
        async fn multi_room_end_to_end_seal_lineage_push_reapply_planning_and_successor_execution()
        {
            let doc_1 = document(251);
            let scope_1 = scope(251);
            let doc_2 = document(252);
            let doc_3 = document(253);
            let doc_active = document(254);

            let mut emb_author_1 = DocumentRuntime::new(doc_1, scope_1, actor(211));
            let provider = MemoryProvider::default();
            let config = MultiRoomRelayConfig {
                max_loaded_rooms: 8,
                room_config: RelayRoomConfig {
                    seal_policy: collab_relay::SealPolicy::TriggeredByLimit,
                    ..RelayRoomConfig::default()
                },
                ..MultiRoomRelayConfig::default()
            };
            let relay = MultiRoomWebSocketRelay::new(provider.clone(), config);
            let (server, handles, url) = serve_multi_room(relay.clone()).await;

            // Open an active room `(doc_active, scope_1)` so we can prove `SealRequest`
            // refuses targeting an already-active room in `MultiRoomWebSocketRelay`!
            let (_ws_active, _id_active, _) = open_thin_session(&url, doc_active, scope_1).await;

            // Connect embedded peers A & B and thin peer T1 to `(doc_1, scope_1)`.
            let peer_a_id = actor(211);
            let peer_b_id = actor(212);
            let mut ws_a = connect_client(&url, peer_a_id, doc_1, scope_1).await;
            let mut ws_b = connect_client(&url, peer_b_id, doc_1, scope_1).await;
            let (mut ws_t1, t1_id, _) = open_thin_session(&url, doc_1, scope_1).await;

            // 1. LineageRequest (22) on unsealed scope returns empty ScopeLineage (23);
            //    PlanReapplyRequest (24) on unsealed scope returns Nack("Rejected", "scope is not sealed");
            //    SealRequest (21) before hitting limit returns Nack("SealNotAllowed", ...).
            write_frame(
                &mut ws_a,
                &WireFrame::lineage_request(peer_a_id, doc_1, scope_1, 2),
            )
            .await;
            let lin_init = read_frame(&mut ws_a).await;
            assert_eq!(lin_init.frame_type, FrameType::ScopeLineage);
            assert_eq!(lin_init.request_id, Some(2));
            assert_eq!(
                lin_init.payload,
                FramePayload::ScopeLineage(ScopeLineage {
                    predecessor: None,
                    seal: None,
                })
            );

            write_frame(
                &mut ws_t1,
                &WireFrame::plan_reapply_commands(t1_id, doc_1, scope_1, 2, Vec::new()),
            )
            .await;
            let unsealed_plan_nack = read_frame(&mut ws_t1).await;
            assert_eq!(unsealed_plan_nack.frame_type, FrameType::Nack);
            let FramePayload::Nack(nack_unsealed) = unsealed_plan_nack.payload else {
                panic!("expected Nack");
            };
            assert_eq!(nack_unsealed.code, "Rejected");
            assert_eq!(nack_unsealed.diagnostic, "scope is not sealed");

            write_frame(
                &mut ws_a,
                &WireFrame::seal_request(peer_a_id, doc_1, scope_1, 3, doc_2, scope_1),
            )
            .await;
            let premature_seal = read_frame(&mut ws_a).await;
            let FramePayload::Nack(nack_premature) = premature_seal.payload else {
                panic!("expected SealNotAllowed Nack");
            };
            assert_eq!(nack_premature.code, "SealNotAllowed");

            // 2. Seed root text "Hello world" + 1 dataset component on `(doc_1, scope_1)`.
            let seed_text = emb_author_1.seed_root_text("Hello world").unwrap();
            let old_text_id = match seed_text.created.as_slice() {
                [CreatedIdentity::RootText(tid)] => *tid,
                other => panic!("expected RootText, got {other:?}"),
            };
            let ds_fields = [collab_types::DatasetField {
                field_id: "col".into(),
                field_type: collab_types::DatasetFieldType::Text,
            }];
            let ds_cmd_1 =
                collab_runtime::sugar::create_dataset_command(&emb_author_1, &ds_fields).unwrap();
            let c_comp_1 = emb_author_1
                .transact(collab_types::TransactionMetadata::default(), &[ds_cmd_1])
                .unwrap();
            write_frame(
                &mut ws_a,
                &WireFrame::change_batch(
                    peer_a_id,
                    doc_1,
                    scope_1,
                    4,
                    vec![
                        seed_text.outbound_change.clone(),
                        c_comp_1.outbound_change.clone(),
                    ],
                ),
            )
            .await;
            assert_eq!(read_frame(&mut ws_a).await.frame_type, FrameType::Ack);
            assert_eq!(
                read_frame(&mut ws_b).await.frame_type,
                FrameType::ChangeBatch
            );
            assert_eq!(
                read_frame(&mut ws_t1).await.frame_type,
                FrameType::PatchPush
            );

            // Author `refused_change` offline on top of `c_comp_1`, before 256 concurrent
            // frontier heads saturate `MAX_FRONTIER_HEADS_V1` (256) on `(doc_1, scope_1)`!
            let mut offline_author = emb_author_1.clone();
            let refused_change = offline_author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: old_text_id,
                        scalar_index: 5,
                        text: " brave".into(),
                    }],
                )
                .unwrap()
                .outbound_change;

            // 3. Land 256 concurrent MergeBarrier heads -> room hits 256/256 frontier heads,
            //    and submitting `refused_change` (257th head) is refused with `LimitExceeded`!
            let mut barrier_changes = Vec::with_capacity(256);
            for idx in 0u16..256 {
                let mut actor_bytes = [0x88u8; 16];
                actor_bytes[0..2].copy_from_slice(&idx.to_be_bytes());
                let body = ChangeBody::new(ChangeBodyInit {
                    document_id: doc_1,
                    scope_id: scope_1,
                    actor_id: ActorId::from_bytes(actor_bytes),
                    actor_sequence: 1,
                    dependencies: [c_comp_1.change_id].into_iter().collect(),
                    transaction_id: TransactionId::from_bytes(actor_bytes),
                    metadata: ChangeMetadata::default(),
                    operations: vec![Operation::MergeBarrier],
                })
                .unwrap();
                let bytes = body.canonical_bytes().unwrap();
                emb_author_1.apply_change(&bytes).unwrap();
                barrier_changes.push(bytes);
            }
            write_frame(
                &mut ws_a,
                &WireFrame::change_batch(peer_a_id, doc_1, scope_1, 5, barrier_changes),
            )
            .await;
            assert_eq!(read_frame(&mut ws_a).await.frame_type, FrameType::Ack);
            assert_eq!(
                read_frame(&mut ws_b).await.frame_type,
                FrameType::ChangeBatch
            );
            assert_eq!(
                read_frame(&mut ws_t1).await.frame_type,
                FrameType::PatchPush
            );

            let sealed_expected_hash = emb_author_1.state_hash().unwrap();

            write_frame(
                &mut ws_a,
                &WireFrame::change_batch(
                    peer_a_id,
                    doc_1,
                    scope_1,
                    6,
                    vec![refused_change.clone()],
                ),
            )
            .await;
            let limit_nack = read_frame(&mut ws_a).await;
            let FramePayload::Nack(nack_lim) = limit_nack.payload else {
                panic!("expected LimitExceeded Nack");
            };
            assert_eq!(nack_lim.code, "LimitExceeded");
            assert!(nack_lim
                .diagnostic
                .contains(LimitKind::FrontierHeads.registry_name()));

            // 4. Reject SealRequest targeting already-active room `(doc_active, scope_1)`!
            write_frame(
                &mut ws_a,
                &WireFrame::seal_request(peer_a_id, doc_1, scope_1, 60, doc_active, scope_1),
            )
            .await;
            let active_nack = read_frame(&mut ws_a).await;
            let FramePayload::Nack(nack_act) = active_nack.payload else {
                panic!("expected Rejected Nack for active successor room");
            };
            assert_eq!(nack_act.code, "Rejected");
            assert_eq!(nack_act.diagnostic, "successor scope is already active");

            // 5. Seal `(doc_1, scope_1)` -> `(doc_2, scope_1)` via SealRequest (21)!
            write_frame(
                &mut ws_a,
                &WireFrame::seal_request(peer_a_id, doc_1, scope_1, 7, doc_2, scope_1),
            )
            .await;
            let seal_resp = read_frame(&mut ws_a).await;
            assert_eq!(seal_resp.frame_type, FrameType::ScopeLineage);
            assert_eq!(seal_resp.request_id, Some(7));
            let FramePayload::ScopeLineage(ref lineage_1) = seal_resp.payload else {
                panic!("expected ScopeLineage");
            };
            assert!(lineage_1.predecessor.is_none());
            let seal_link = lineage_1.seal.clone().unwrap();
            assert_eq!(seal_link.successor_document_id, doc_2);
            assert_eq!(seal_link.successor_scope_id, scope_1);
            assert_eq!(seal_link.sealed_state_hash, sealed_expected_hash);

            // Both connected peers (embedded B and thin T1) receive live unsolicited ScopeLineage (`request_id = None`)!
            let push_b = read_frame(&mut ws_b).await;
            assert_eq!(push_b.frame_type, FrameType::ScopeLineage);
            assert_eq!(push_b.request_id, None);
            assert_eq!(push_b.payload, seal_resp.payload);

            let push_t1 = read_frame(&mut ws_t1).await;
            assert_eq!(push_t1.frame_type, FrameType::ScopeLineage);
            assert_eq!(push_t1.request_id, None);
            assert_eq!(push_t1.payload, seal_resp.payload);

            // Idempotent repeat SealRequest returns ScopeLineage without duplicate push;
            // conflicting SealRequest returns DocumentSealed Nack!
            write_frame(
                &mut ws_a,
                &WireFrame::seal_request(peer_a_id, doc_1, scope_1, 8, doc_2, scope_1),
            )
            .await;
            let idemp_resp = read_frame(&mut ws_a).await;
            assert_eq!(idemp_resp.request_id, Some(8));
            assert_eq!(idemp_resp.payload, seal_resp.payload);

            let expected_sealed_diag = format!(
                "successor_document_id={};successor_scope_id={};sealed_state_hash={}",
                doc_2.to_hex(),
                scope_1.to_hex(),
                sealed_expected_hash.to_hex()
            );
            write_frame(
                &mut ws_a,
                &WireFrame::seal_request(peer_a_id, doc_1, scope_1, 9, doc_3, scope_1),
            )
            .await;
            let conflict_seal = read_frame(&mut ws_a).await;
            let FramePayload::Nack(nack_conf) = conflict_seal.payload else {
                panic!("expected DocumentSealed Nack");
            };
            assert_eq!(nack_conf.code, "DocumentSealed");
            assert_eq!(nack_conf.diagnostic, expected_sealed_diag);

            // 6. Subsequent mutations on `(doc_1, scope_1)` fail with DocumentSealed, while
            //    VersionSummary catch-up, ReadRequest, and LineageRequest succeed!
            write_frame(
                &mut ws_a,
                &WireFrame::change_batch(
                    peer_a_id,
                    doc_1,
                    scope_1,
                    10,
                    vec![refused_change.clone()],
                ),
            )
            .await;
            let emb_mut_nack = read_frame(&mut ws_a).await;
            let FramePayload::Nack(nack_emb_mut) = emb_mut_nack.payload else {
                panic!("expected DocumentSealed Nack");
            };
            assert_eq!(nack_emb_mut.code, "DocumentSealed");
            assert_eq!(nack_emb_mut.diagnostic, expected_sealed_diag);

            let refused_cmd_bytes = host_step_bytes(&Command::InsertText {
                text_id: old_text_id,
                scalar_index: 11,
                text: "!".into(),
            });
            write_frame(
                &mut ws_t1,
                &WireFrame::command_execute(
                    t1_id,
                    doc_1,
                    scope_1,
                    10,
                    refused_cmd_bytes.clone(),
                    true,
                    None,
                ),
            )
            .await;
            let thin_mut_nack = read_frame(&mut ws_t1).await;
            let FramePayload::Nack(nack_thin_mut) = thin_mut_nack.payload else {
                panic!("expected DocumentSealed Nack");
            };
            assert_eq!(nack_thin_mut.code, "DocumentSealed");
            assert_eq!(nack_thin_mut.diagnostic, expected_sealed_diag);

            // ReadRequest and LineageRequest still succeed on sealed room:
            let (sealed_read_hash, sealed_vis) =
                read_text_view(&mut ws_t1, t1_id, doc_1, scope_1, 11, old_text_id).await;
            assert_eq!(sealed_read_hash, sealed_expected_hash);
            assert_eq!(sealed_vis, "Hello world");

            write_frame(
                &mut ws_t1,
                &WireFrame::lineage_request(t1_id, doc_1, scope_1, 12),
            )
            .await;
            let thin_lin = read_frame(&mut ws_t1).await;
            assert_eq!(thin_lin.request_id, Some(12));
            assert_eq!(thin_lin.payload, seal_resp.payload);

            // Catch-up on sealed room via VersionSummary:
            let peer_c_id = actor(213);
            let mut ws_c = connect_client(&url, peer_c_id, doc_1, scope_1).await;
            write_frame(
                &mut ws_c,
                &WireFrame::version_summary(
                    peer_c_id,
                    doc_1,
                    scope_1,
                    2,
                    CatchUpMode::Auto,
                    Vec::new(),
                    Vec::new(),
                ),
            )
            .await;
            let cu_frame = read_frame(&mut ws_c).await;
            let FramePayload::CatchUpBatch(cu_batch) = cu_frame.payload else {
                panic!("expected CatchUpBatch on sealed room");
            };
            assert!(cu_batch.done);
            assert_eq!(cu_batch.state_hash, sealed_expected_hash);

            // 7. Plan refused changes (embedded peer A) and refused commands (thin peer T1)
            //    via PlanReapplyRequest (24 -> 25)!
            write_frame(
                &mut ws_a,
                &WireFrame::plan_reapply_changes(
                    peer_a_id,
                    doc_1,
                    scope_1,
                    13,
                    vec![refused_change],
                ),
            )
            .await;
            let change_plan_frame = read_frame(&mut ws_a).await;
            assert_eq!(change_plan_frame.frame_type, FrameType::PlanReapplyResponse);
            assert_eq!(change_plan_frame.request_id, Some(13));
            let FramePayload::PlanReapplyResponse(PlanReapplyResponse {
                plan_bytes: change_plan_bytes,
            }) = change_plan_frame.payload
            else {
                panic!("expected PlanReapplyResponse");
            };

            write_frame(
                &mut ws_t1,
                &WireFrame::plan_reapply_commands(
                    t1_id,
                    doc_1,
                    scope_1,
                    14,
                    vec![refused_cmd_bytes],
                ),
            )
            .await;
            let cmd_plan_frame = read_frame(&mut ws_t1).await;
            assert_eq!(cmd_plan_frame.frame_type, FrameType::PlanReapplyResponse);
            assert_eq!(cmd_plan_frame.request_id, Some(14));
            let FramePayload::PlanReapplyResponse(PlanReapplyResponse {
                plan_bytes: cmd_plan_bytes,
            }) = cmd_plan_frame.payload
            else {
                panic!("expected PlanReapplyResponse");
            };

            // 8. Connect embedded peer A2 and thin peers T2 & T3 to successor `(doc_2, scope_1)`!
            let peer_a2_id = actor(221);
            let mut ws_a2 = connect_client(&url, peer_a2_id, doc_2, scope_1).await;
            let (mut ws_t2, t2_id, open_t2) = open_thin_session(&url, doc_2, scope_1).await;
            let (mut ws_t3, t3_id, _) = open_thin_session(&url, doc_2, scope_1).await;

            // Verify LineageRequest (22) on successor reports predecessor link to `(doc_1, scope_1)`!
            write_frame(
                &mut ws_t2,
                &WireFrame::lineage_request(t2_id, doc_2, scope_1, 2),
            )
            .await;
            let succ_lin_frame = read_frame(&mut ws_t2).await;
            let FramePayload::ScopeLineage(succ_lin) = succ_lin_frame.payload else {
                panic!("expected ScopeLineage on successor");
            };
            let pred_link = succ_lin.predecessor.unwrap();
            assert_eq!(pred_link.predecessor_document_id, doc_1);
            assert_eq!(pred_link.predecessor_scope_id, scope_1);
            assert_eq!(pred_link.predecessor_state_hash, sealed_expected_hash);
            assert!(succ_lin.seal.is_none());

            // Catch up embedded peer A2 on `(doc_2, scope_1)` (served from generation-1 snapshot!):
            write_frame(
                &mut ws_a2,
                &WireFrame::version_summary(
                    peer_a2_id,
                    doc_2,
                    scope_1,
                    2,
                    CatchUpMode::Snapshot,
                    Vec::new(),
                    Vec::new(),
                ),
            )
            .await;
            let FramePayload::SnapshotStart(succ_snap_start) = read_frame(&mut ws_a2).await.payload
            else {
                panic!("expected SnapshotStart on successor");
            };
            assert_eq!(succ_snap_start.generation, 1);
            assert_eq!(succ_snap_start.state_hash, open_t2.state_hash);
            let mut succ_snap_bytes = Vec::new();
            loop {
                let FramePayload::SnapshotChunk(chunk) = read_frame(&mut ws_a2).await.payload
                else {
                    panic!("expected SnapshotChunk");
                };
                succ_snap_bytes.extend_from_slice(&chunk.data);
                if chunk.done {
                    break;
                }
            }
            let FramePayload::CatchUpBatch(succ_done) = read_frame(&mut ws_a2).await.payload else {
                panic!("expected CatchUpBatch");
            };
            assert!(succ_done.done);
            let mut emb_succ_runtime = DocumentRuntime::from_snapshot(
                collab_snapshot::Snapshot::decode_canonical(&succ_snap_bytes).unwrap(),
                peer_a2_id,
            )
            .unwrap();

            let seed_actor = collab_runtime::derive_successor_seed_actor(
                doc_1,
                scope_1,
                sealed_expected_hash,
                doc_2,
                scope_1,
            );
            let new_text_id = collab_history::root_text_id_for_create(
                collab_types::OperationId::new(seed_actor, 1, 0).unwrap(),
            )
            .unwrap();
            assert_eq!(emb_succ_runtime.visible_text(new_text_id), "Hello world");

            // Concurrent edit on successor by T3 BEFORE reapply plans execute!
            write_frame(
                &mut ws_t3,
                &WireFrame::command_execute(
                    t3_id,
                    doc_2,
                    scope_1,
                    2,
                    host_step_bytes(&Command::InsertText {
                        text_id: new_text_id,
                        scalar_index: 0,
                        text: ">> ".into(),
                    }),
                    true,
                    None,
                ),
            )
            .await;
            assert_eq!(
                read_frame(&mut ws_t3).await.frame_type,
                FrameType::CommandResponse
            );
            assert_eq!(
                read_frame(&mut ws_t2).await.frame_type,
                FrameType::PatchPush
            );
            let FramePayload::ChangeBatch { changes: prep_ch } =
                read_frame(&mut ws_a2).await.payload
            else {
                panic!("expected ChangeBatch on ws_a2");
            };
            for ch in prep_ch {
                emb_succ_runtime.apply_change(&ch).unwrap();
            }
            assert_eq!(emb_succ_runtime.visible_text(new_text_id), ">> Hello world");

            // Embedded peer A2 executes `change_plan_bytes` locally and submits ChangeBatch!
            let decoded_change_plan =
                collab_history::decode_successor_reapply_plan(&change_plan_bytes).unwrap();
            let emb_commits = emb_succ_runtime
                .apply_reapply_plan(
                    &decoded_change_plan,
                    collab_types::TransactionMetadata::default(),
                )
                .unwrap();
            let emb_outbound: Vec<Vec<u8>> =
                emb_commits.into_iter().map(|c| c.outbound_change).collect();
            write_frame(
                &mut ws_a2,
                &WireFrame::change_batch(peer_a2_id, doc_2, scope_1, 3, emb_outbound),
            )
            .await;
            assert_eq!(read_frame(&mut ws_a2).await.frame_type, FrameType::Ack);
            assert_eq!(
                read_frame(&mut ws_t2).await.frame_type,
                FrameType::PatchPush
            );
            assert_eq!(
                read_frame(&mut ws_t3).await.frame_type,
                FrameType::PatchPush
            );

            // Thin peer T2 executes `cmd_plan_bytes` via `CommandRequest::ExecuteReapplyPlan` ([4, ...])!
            write_frame(
                &mut ws_t2,
                &WireFrame::command_execute_reapply_plan(
                    t2_id,
                    doc_2,
                    scope_1,
                    3,
                    cmd_plan_bytes,
                    true,
                    None,
                ),
            )
            .await;
            let FramePayload::CommandResponse(reapply_cmd_resp) =
                read_frame(&mut ws_t2).await.payload
            else {
                panic!("expected CommandResponse for ExecuteReapplyPlan");
            };
            assert!(reapply_cmd_resp.change_id.is_some());
            assert!(reapply_cmd_resp.can_undo);
            assert_eq!(
                read_frame(&mut ws_t3).await.frame_type,
                FrameType::PatchPush
            );
            let FramePayload::ChangeBatch { changes: t2_ch } = read_frame(&mut ws_a2).await.payload
            else {
                panic!("expected ChangeBatch on ws_a2");
            };
            for ch in t2_ch {
                emb_succ_runtime.apply_change(&ch).unwrap();
            }
            assert_eq!(
                emb_succ_runtime.visible_text(new_text_id),
                ">> Hello brave world!"
            );

            let (_, vis_t2) =
                read_text_view(&mut ws_t2, t2_id, doc_2, scope_1, 4, new_text_id).await;
            assert_eq!(vis_t2, ">> Hello brave world!");

            // Thin Undo + Redo on T2 for the executed reapply plan!
            write_frame(
                &mut ws_t2,
                &WireFrame::command_undo(t2_id, doc_2, scope_1, 5),
            )
            .await;
            let FramePayload::CommandResponse(undo_resp) = read_frame(&mut ws_t2).await.payload
            else {
                panic!("expected CommandResponse on undo");
            };
            assert!(undo_resp.can_redo);
            let _ = read_frame(&mut ws_t3).await;
            if let FramePayload::ChangeBatch { changes } = read_frame(&mut ws_a2).await.payload {
                for ch in changes {
                    emb_succ_runtime.apply_change(&ch).unwrap();
                }
            }
            let (_, vis_undone) =
                read_text_view(&mut ws_t2, t2_id, doc_2, scope_1, 6, new_text_id).await;
            assert_eq!(vis_undone, ">> Hello brave world");

            write_frame(
                &mut ws_t2,
                &WireFrame::command_redo(t2_id, doc_2, scope_1, 7),
            )
            .await;
            let _ = read_frame(&mut ws_t2).await;
            let _ = read_frame(&mut ws_t3).await;
            if let FramePayload::ChangeBatch { changes } = read_frame(&mut ws_a2).await.payload {
                for ch in changes {
                    emb_succ_runtime.apply_change(&ch).unwrap();
                }
            }
            let (_, vis_redone) =
                read_text_view(&mut ws_t2, t2_id, doc_2, scope_1, 8, new_text_id).await;
            assert_eq!(vis_redone, ">> Hello brave world!");

            // B2: 513-step ExecuteReapplyPlan failing at step 512 over WebSocket persists 0 changes,
            // emits 0 fanout frames, and allows subsequent valid commits to converge with 0 pending!
            let cursor_before_ws_b2 = collab_provider::DurableDocumentStore::load_after_cursor(
                &provider,
                doc_2,
                scope_1,
                None,
                usize::MAX,
            )
            .unwrap()
            .next_cursor;
            let mut ws_b2_steps: Vec<collab_history::ReapplyStep> = (0..512)
                .map(|_| collab_history::ReapplyStep::CreateRootText)
                .collect();
            ws_b2_steps.push(collab_history::ReapplyStep::DeleteText {
                text: collab_history::ReapplyIdRef::Created {
                    step_index: 0,
                    slot: 0,
                },
                span: collab_history::ReapplyTextSpan {
                    start: collab_history::ReapplyTextPos::Scalar(0),
                    end: collab_history::ReapplyTextPos::Scalar(10),
                },
            });
            let ws_b2_plan_bytes = collab_history::encode_successor_reapply_plan(
                &collab_history::SuccessorReapplyPlan {
                    plan_format_version: collab_history::SUCCESSOR_REAPPLY_PLAN_VERSION,
                    predecessor_document_id: doc_1,
                    predecessor_scope_id: scope_1,
                    predecessor_state_hash: collab_types::KernelStateHash::from_bytes([0xaa; 32]),
                    successor_document_id: doc_2,
                    successor_scope_id: scope_1,
                    source_change_ids: Vec::new(),
                    steps: ws_b2_steps,
                    skipped: Vec::new(),
                },
            )
            .unwrap();
            write_frame(
                &mut ws_t2,
                &WireFrame::command_execute_reapply_plan(
                    t2_id,
                    doc_2,
                    scope_1,
                    9,
                    ws_b2_plan_bytes,
                    true,
                    None,
                ),
            )
            .await;
            let b2_nack_frame = read_frame(&mut ws_t2).await;
            assert_eq!(b2_nack_frame.frame_type, FrameType::Nack);
            let FramePayload::Nack(b2_nack) = b2_nack_frame.payload else {
                panic!("expected Nack for failing 513-step ExecuteReapplyPlan");
            };
            assert_eq!(b2_nack.code, "InvalidRange");
            assert!(
                collab_provider::DurableDocumentStore::load_after_cursor(
                    &provider,
                    doc_2,
                    scope_1,
                    cursor_before_ws_b2,
                    usize::MAX,
                )
                .unwrap()
                .records
                .is_empty(),
                "failed 513-step ExecuteReapplyPlan must persist 0 changes"
            );

            // Subsequent valid command on ws_t2 fans out cleanly to ws_a2 with 0 PendingDependencies!
            let post_b2_cmd = collab_history::encode_host_command(
                &collab_history::HostCommand::Step(collab_types::Command::InsertText {
                    text_id: new_text_id,
                    scalar_index: 21,
                    text: "?".into(),
                }),
            )
            .unwrap();
            write_frame(
                &mut ws_t2,
                &WireFrame::command_execute(t2_id, doc_2, scope_1, 10, post_b2_cmd, true, None),
            )
            .await;
            assert_eq!(
                read_frame(&mut ws_t2).await.frame_type,
                FrameType::CommandResponse
            );
            assert_eq!(
                read_frame(&mut ws_t3).await.frame_type,
                FrameType::PatchPush
            );
            let FramePayload::ChangeBatch {
                changes: post_b2_ch,
            } = read_frame(&mut ws_a2).await.payload
            else {
                panic!("expected ChangeBatch on ws_a2 after valid post-B2 command");
            };
            for ch in post_b2_ch {
                let res = emb_succ_runtime.apply_change(&ch).unwrap();
                assert_eq!(res.pending_changes, 0);
            }
            assert_eq!(
                emb_succ_runtime.visible_text(new_text_id),
                ">> Hello brave world!?"
            );

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn hot_room_contention_does_not_starve_unrelated_room_blocking_permits() {
            #[derive(Clone)]
            struct GatedRoomAppendProvider {
                inner: MemoryProvider,
                gated_room: (DocumentId, ScopeId),
                armed: Arc<std::sync::atomic::AtomicBool>,
                entered: Arc<tokio::sync::Notify>,
                gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
            }

            impl GatedRoomAppendProvider {
                fn maybe_block(&self, document_id: DocumentId, scope_id: ScopeId) {
                    if (document_id, scope_id) == self.gated_room
                        && self.armed.swap(false, Ordering::AcqRel)
                    {
                        self.entered.notify_one();
                        let (lock, cvar) = &*self.gate;
                        let mut released = lock.lock().unwrap();
                        while !*released {
                            released = cvar.wait(released).unwrap();
                        }
                    }
                }
            }

            impl DurableDocumentStore for GatedRoomAppendProvider {
                fn append_batch(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    changes: &[Vec<u8>],
                ) -> ProviderResult<AppendReceipt> {
                    self.maybe_block(document_id, scope_id);
                    self.inner.append_batch(document_id, scope_id, changes)
                }

                fn append_validated_batch(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    changes: &[Arc<collab_history::ChangeRecord>],
                ) -> ProviderResult<AppendReceipt> {
                    self.maybe_block(document_id, scope_id);
                    self.inner
                        .append_validated_batch(document_id, scope_id, changes)
                }

                fn load_actor_range(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    actor_id: ActorId,
                    start_sequence: u64,
                    end_sequence: u64,
                ) -> ProviderResult<ChangePage> {
                    self.inner.load_actor_range(
                        document_id,
                        scope_id,
                        actor_id,
                        start_sequence,
                        end_sequence,
                    )
                }

                fn load_by_ids(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    change_ids: &[ChangeId],
                ) -> ProviderResult<Vec<StoredChange>> {
                    self.inner.load_by_ids(document_id, scope_id, change_ids)
                }

                fn load_after_cursor(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    cursor: Option<u64>,
                    limit: usize,
                ) -> ProviderResult<ChangePage> {
                    self.inner
                        .load_after_cursor(document_id, scope_id, cursor, limit)
                }

                fn read_latest_snapshot(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> ProviderResult<Option<SnapshotRecord>> {
                    self.inner.read_latest_snapshot(document_id, scope_id)
                }

                fn latest_snapshot_generation(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> ProviderResult<Option<u64>> {
                    self.inner.latest_snapshot_generation(document_id, scope_id)
                }

                fn compare_and_swap_snapshot(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    expected_generation: u64,
                    snapshot: SnapshotRecord,
                ) -> ProviderResult<bool> {
                    self.inner.compare_and_swap_snapshot(
                        document_id,
                        scope_id,
                        expected_generation,
                        snapshot,
                    )
                }

                fn read_scope_lineage(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> ProviderResult<collab_provider::ScopeLineage> {
                    self.inner.read_scope_lineage(document_id, scope_id)
                }

                fn record_scope_predecessor(
                    &self,
                    record: collab_provider::ScopePredecessorRecord,
                ) -> ProviderResult<()> {
                    self.inner.record_scope_predecessor(record)
                }

                fn seal_scope(
                    &self,
                    record: collab_provider::ScopeSealRecord,
                ) -> ProviderResult<()> {
                    self.inner.seal_scope(record)
                }

                fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
                    self.inner.list_scopes(document_id)
                }

                fn health_check(&self) -> ProviderResult<ProviderHealth> {
                    self.inner.health_check()
                }
            }

            let doc_a = document(211);
            let scope_a = scope(211);
            let doc_b = document(212);
            let scope_b = scope(212);

            struct GateReleaseGuard {
                gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
            }

            impl GateReleaseGuard {
                fn release(&self) {
                    let (lock, cvar) = &*self.gate;
                    *lock.lock().unwrap() = true;
                    cvar.notify_all();
                }
            }

            impl Drop for GateReleaseGuard {
                fn drop(&mut self) {
                    self.release();
                }
            }

            let entered = Arc::new(tokio::sync::Notify::new());
            let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let gate_guard = GateReleaseGuard {
                gate: Arc::clone(&gate),
            };
            let provider = GatedRoomAppendProvider {
                inner: MemoryProvider::default(),
                gated_room: (doc_a, scope_a),
                armed: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                entered: Arc::clone(&entered),
                gate: Arc::clone(&gate),
            };

            let config = MultiRoomRelayConfig {
                blocking_permits: 2,
                ..MultiRoomRelayConfig::default()
            };
            let relay = MultiRoomWebSocketRelay::new(provider, config);
            let (server, handles, url) = serve_multi_room(relay).await;

            // Connect 3 clients on hot Room A and 1 client on unrelated Room B so both rooms
            // are already recovered before contention starts.
            let mut ws_a1 = connect_client(&url, actor(1), doc_a, scope_a).await;
            let mut ws_a2 = connect_client(&url, actor(2), doc_a, scope_a).await;
            let mut ws_a3 = connect_client(&url, actor(3), doc_a, scope_a).await;
            let mut ws_b1 = connect_client(&url, actor(4), doc_b, scope_b).await;

            let mut rt_a1 = DocumentRuntime::new(doc_a, scope_a, actor(1));
            let c_a1 = rt_a1.seed_root_text("a1").unwrap();
            let mut rt_a2 = DocumentRuntime::new(doc_a, scope_a, actor(2));
            let c_a2 = rt_a2.seed_root_text("a2").unwrap();
            let mut rt_a3 = DocumentRuntime::new(doc_a, scope_a, actor(3));
            let c_a3 = rt_a3.seed_root_text("a3").unwrap();
            let mut rt_b1 = DocumentRuntime::new(doc_b, scope_b, actor(4));
            let c_b1 = rt_b1.seed_root_text("b1").unwrap();

            // 1. Writer A1 enters spawn_blocking on Room A and blocks inside provider holding
            //    Room A's write lock + 1 of the 2 global blocking permits.
            write_frame(
                &mut ws_a1,
                &WireFrame::change_batch(
                    actor(1),
                    doc_a,
                    scope_a,
                    1,
                    vec![c_a1.outbound_change.clone()],
                ),
            )
            .await;
            tokio::time::timeout(Duration::from_secs(5), entered.notified())
                .await
                .expect("Room A writer 1 must enter provider append");

            // 2. Writers A2 and A3 contend on hot Room A. Under room-first lock ordering they
            //    MUST queue on Room A's lock without consuming the remaining global permit.
            write_frame(
                &mut ws_a2,
                &WireFrame::change_batch(
                    actor(2),
                    doc_a,
                    scope_a,
                    2,
                    vec![c_a2.outbound_change.clone()],
                ),
            )
            .await;
            write_frame(
                &mut ws_a3,
                &WireFrame::change_batch(
                    actor(3),
                    doc_a,
                    scope_a,
                    3,
                    vec![c_a3.outbound_change.clone()],
                ),
            )
            .await;
            tokio::time::sleep(Duration::from_millis(60)).await;

            // 3. Unrelated Room B commits while Room A is blocked + contended: must receive Ack,
            //    NOT BlockingCapacityExhausted!
            write_frame(
                &mut ws_b1,
                &WireFrame::change_batch(
                    actor(4),
                    doc_b,
                    scope_b,
                    4,
                    vec![c_b1.outbound_change.clone()],
                ),
            )
            .await;
            let b_reply = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut ws_b1))
                .await
                .expect("Room B must respond while Room A is blocked");
            assert_eq!(
                b_reply.frame_type,
                FrameType::Ack,
                "unrelated Room B must commit without BlockingCapacityExhausted, got {:?}",
                b_reply.payload
            );

            // 4. Release Room A gate and verify all 3 Room A writers complete with Ack (no Nacks).
            gate_guard.release();
            for (label, ws, expected_req) in [
                ("a1", &mut ws_a1, Some(1)),
                ("a2", &mut ws_a2, Some(2)),
                ("a3", &mut ws_a3, Some(3)),
            ] {
                let mut got_ack = false;
                for _ in 0..4 {
                    let frame = tokio::time::timeout(Duration::from_secs(5), read_frame(ws))
                        .await
                        .unwrap_or_else(|_| panic!("{label} timed out waiting for Ack"));
                    match frame.frame_type {
                        FrameType::Ack => {
                            assert_eq!(frame.request_id, expected_req);
                            got_ack = true;
                            break;
                        }
                        FrameType::ChangeBatch => continue,
                        other => panic!(
                            "{label} expected Ack (or fanout ChangeBatch), got {other:?}: {:?}",
                            frame.payload
                        ),
                    }
                }
                assert!(got_ack, "{label} did not receive Ack");
            }

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        async fn serve_single_room(
            relay: WebSocketRelay<MemoryProvider>,
        ) -> (
            tokio::task::JoinHandle<()>,
            Arc<SyncMutex<Vec<tokio::task::JoinHandle<WsResult<()>>>>>,
            String,
        ) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handles = Arc::new(SyncMutex::new(Vec::new()));
            let spawned = Arc::clone(&handles);
            let server = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let relay = relay.clone();
                    let handle = tokio::spawn(async move { relay.accept_socket(stream).await });
                    spawned.lock().unwrap().push(handle);
                }
            });
            (server, handles, format!("ws://{addr}"))
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn concurrent_thin_read_requests_execute_without_starving_writers_or_async_workers() {
            let doc = document(213);
            let scp = scope(213);
            let room = RelayRoom::recover(
                MemoryProvider::default(),
                doc,
                scp,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let relay = WebSocketRelay::new(room).with_blocking_permits(4);
            let (server, handles, url) = serve_single_room(relay.clone()).await;

            let (mut ws1, id1, _) = open_thin_session(&url, doc, scp).await;
            let (mut ws2, id2, _) = open_thin_session(&url, doc, scp).await;
            let (mut ws3, id3, _) = open_thin_session(&url, doc, scp).await;
            let (mut ws4, id4, _) = open_thin_session(&url, doc, scp).await;

            // Create a root text via ws1 so reads have concrete state.
            write_frame(
                &mut ws1,
                &WireFrame::command_execute(
                    id1,
                    doc,
                    scp,
                    1,
                    host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                ),
            )
            .await;
            let create_resp = read_frame(&mut ws1).await;
            let FramePayload::CommandResponse(cmd_resp) = create_resp.payload else {
                panic!("expected CommandResponse");
            };
            let created = decode_created_identities(&cmd_resp.created).unwrap();
            let CreatedIdentity::RootText(text_id) = created[0] else {
                panic!("expected RootText");
            };
            let expected_hash = cmd_resp.state_hash;
            // Drain PatchPush on peers.
            for ws in [&mut ws2, &mut ws3, &mut ws4] {
                assert_eq!(read_frame(ws).await.frame_type, FrameType::PatchPush);
            }

            // 1. ReadRequest must enforce blocking_permits and emit BlockingCapacityExhausted
            //    when all global blocking permits are held (proves ReadRequest uses spawn_blocking
            //    guarded by blocking_permits!).
            let held = relay
                .blocking_permits
                .clone()
                .try_acquire_many_owned(4)
                .expect("all 4 blocking permits should be idle");
            write_frame(&mut ws1, &WireFrame::read_registry_keys(id1, doc, scp, 2)).await;
            let nack_frame = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut ws1))
                .await
                .expect("ReadRequest capacity rejection must arrive");
            let FramePayload::Nack(nack) = nack_frame.payload else {
                panic!(
                    "expected BlockingCapacityExhausted Nack for ReadRequest, got {:?}",
                    nack_frame.payload
                );
            };
            assert_eq!(nack.code, "BlockingCapacityExhausted");
            assert_eq!(nack_frame.request_id, Some(2));
            drop(held);

            // 2. Fire concurrent ReadRequest::Query + ReadRequest::RegistryKeys + Ping across all
            //    4 thin sessions simultaneously and confirm all succeed with exact canonical hash.
            let query_bytes = encode_read_query(&ReadQuery::Text(text_id)).unwrap();
            let mut read_tasks = Vec::new();
            for (idx, (mut ws, id)) in [(ws1, id1), (ws2, id2), (ws3, id3), (ws4, id4)]
                .into_iter()
                .enumerate()
            {
                let q = query_bytes.clone();
                read_tasks.push(tokio::spawn(async move {
                    let req_q = (idx as u64) * 10 + 10;
                    let req_r = (idx as u64) * 10 + 11;
                    write_frame(&mut ws, &WireFrame::read_query(id, doc, scp, req_q, q)).await;
                    write_frame(&mut ws, &WireFrame::read_registry_keys(id, doc, scp, req_r)).await;
                    write_frame(&mut ws, &WireFrame::ping(id, doc, scp)).await;

                    let f1 = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut ws))
                        .await
                        .expect("ReadResponse query must not hang");
                    let FramePayload::ReadResponse(r1) = f1.payload else {
                        panic!("expected ReadResponse for query, got {:?}", f1.payload);
                    };
                    assert_eq!(f1.request_id, Some(req_q));
                    assert_eq!(r1.state_hash, expected_hash);

                    let f2 = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut ws))
                        .await
                        .expect("ReadResponse registry keys must not hang");
                    let FramePayload::ReadResponse(r2) = f2.payload else {
                        panic!(
                            "expected ReadResponse for registry keys, got {:?}",
                            f2.payload
                        );
                    };
                    assert_eq!(f2.request_id, Some(req_r));
                    assert_eq!(r2.state_hash, expected_hash);

                    let f3 = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut ws))
                        .await
                        .expect("Pong must not hang");
                    assert_eq!(f3.frame_type, FrameType::Pong);
                    (ws, id)
                }));
            }
            let mut returned = Vec::new();
            for t in read_tasks {
                returned.push(
                    tokio::time::timeout(Duration::from_secs(5), t)
                        .await
                        .expect("concurrent read task timed out")
                        .unwrap(),
                );
            }

            // 3. Subsequent writer commits cleanly without starvation.
            let (mut writer_ws, writer_id) = returned.remove(0);
            write_frame(
                &mut writer_ws,
                &WireFrame::command_execute(
                    writer_id,
                    doc,
                    scp,
                    99,
                    host_step_bytes(&Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "hello".into(),
                    }),
                    true,
                    None,
                ),
            )
            .await;
            let write_resp =
                tokio::time::timeout(Duration::from_secs(5), read_frame(&mut writer_ws))
                    .await
                    .expect("post-read writer must not hang");
            assert_eq!(write_resp.frame_type, FrameType::CommandResponse);
            assert_eq!(write_resp.request_id, Some(99));

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn broadcast_commit_fanout_small_and_chunked_frames_with_lower_peer_max_frame_bytes()
        {
            let doc = document(214);
            let scp = scope(214);
            let relay = test_relay(doc, scp).await;
            let (server, handles, url) = serve_single_room(relay).await;

            // Sender negotiates full default max_frame_bytes; peer negotiates smaller 1024-byte cap.
            let mut sender_ws = connect_client(&url, actor(31), doc, scp).await;
            let mut small_peer_ws = {
                let (mut socket, _) = connect_async(&url).await.unwrap();
                let mut client_hello =
                    WireFrame::client_hello(actor(32), doc, scp, 1024, official_registry());
                client_hello.request_id = Some(1);
                write_frame(&mut socket, &client_hello).await;
                let hello = read_frame(&mut socket).await;
                assert_eq!(hello.frame_type, FrameType::ServerHello);
                hello.validate_server_hello(&client_hello).unwrap();
                socket
            };

            let mut author = DocumentRuntime::new(doc, scp, actor(31));
            let c1 = author.seed_root_text("hi").unwrap();
            let text_id = match c1.created.as_slice() {
                [CreatedIdentity::RootText(id)] => *id,
                other => panic!("expected RootText, got {other:?}"),
            };

            // 1. Small single-change batch fits within peer's 1024-byte cap -> delivered in 1 frame.
            write_frame(
                &mut sender_ws,
                &WireFrame::change_batch(actor(31), doc, scp, 1, vec![c1.outbound_change.clone()]),
            )
            .await;
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), read_frame(&mut sender_ws))
                    .await
                    .expect("small batch Ack timed out")
                    .frame_type,
                FrameType::Ack
            );
            let small_fanout =
                tokio::time::timeout(Duration::from_secs(5), read_frame(&mut small_peer_ws))
                    .await
                    .expect("small fanout ChangeBatch timed out");
            let FramePayload::ChangeBatch { changes } = small_fanout.payload else {
                panic!("expected ChangeBatch fan-out for small frame");
            };
            assert_eq!(changes, vec![c1.outbound_change]);

            // 2. Multi-change batch exceeds 1024 bytes total (each change < 1024 bytes) -> lazily
            //    chunked into >= 2 ChangeBatch frames delivering every change intact.
            let mut batch_changes = Vec::new();
            for i in 0..8 {
                let text = format!("chunk-{i:02}-{}", "x".repeat(120));
                let pos = author.visible_text(text_id).chars().count();
                let res = author
                    .transact(
                        collab_types::TransactionMetadata::default(),
                        &[Command::InsertText {
                            text_id,
                            scalar_index: pos,
                            text,
                        }],
                    )
                    .unwrap();
                batch_changes.push(res.outbound_change);
            }
            write_frame(
                &mut sender_ws,
                &WireFrame::change_batch(actor(31), doc, scp, 2, batch_changes.clone()),
            )
            .await;
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), read_frame(&mut sender_ws))
                    .await
                    .expect("multi-change Ack timed out")
                    .frame_type,
                FrameType::Ack
            );

            let mut received_chunks = 0usize;
            let mut received_changes = Vec::new();
            while received_changes.len() < batch_changes.len() {
                let frame =
                    tokio::time::timeout(Duration::from_secs(5), read_frame(&mut small_peer_ws))
                        .await
                        .expect("chunked ChangeBatch frame must arrive");
                let FramePayload::ChangeBatch { changes } = frame.payload else {
                    panic!("expected chunked ChangeBatch, got {:?}", frame.payload);
                };
                assert!(!changes.is_empty());
                received_chunks += 1;
                received_changes.extend(changes);
            }
            assert!(
                received_chunks >= 2,
                "expected multi-frame chunking for 1024-byte peer, got {received_chunks}"
            );
            assert_eq!(
                received_changes.iter().cloned().collect::<BTreeSet<_>>(),
                batch_changes.iter().cloned().collect::<BTreeSet<_>>(),
                "chunked fan-out must deliver every change intact"
            );

            // 3. Single oversized change (> 1024 bytes) -> LimitExceeded Nack + Close on small peer.
            let pos = author.visible_text(text_id).chars().count();
            let oversized = author
                .transact(
                    collab_types::TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: pos,
                        text: "z".repeat(1400),
                    }],
                )
                .unwrap();
            write_frame(
                &mut sender_ws,
                &WireFrame::change_batch(actor(31), doc, scp, 3, vec![oversized.outbound_change]),
            )
            .await;
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), read_frame(&mut sender_ws))
                    .await
                    .expect("oversized batch Ack timed out")
                    .frame_type,
                FrameType::Ack
            );
            let nack = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut small_peer_ws))
                .await
                .expect("LimitExceeded Nack timed out");
            let FramePayload::Nack(nack_payload) = nack.payload else {
                panic!("expected LimitExceeded Nack, got {:?}", nack.payload);
            };
            assert_eq!(nack_payload.code, "LimitExceeded");
            let close =
                tokio::time::timeout(Duration::from_secs(5), read_frame(&mut small_peer_ws))
                    .await
                    .expect("LimitExceeded Close timed out");
            assert_eq!(close.frame_type, FrameType::Close);

            server.abort();
            for handle in handles.lock().unwrap().drain(..) {
                handle.abort();
            }
        }

        #[test]
        fn blocking_permits_clamps_to_semaphore_max_without_panicking() {
            let room = RelayRoom::recover(
                MemoryProvider::default(),
                document(99),
                scope(99),
                actor(99),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let relay = WebSocketRelay::new(room).with_blocking_permits(usize::MAX);
            assert_eq!(
                relay.blocking_permits.available_permits(),
                Semaphore::MAX_PERMITS
            );

            let multi = MultiRoomWebSocketRelay::new(
                MemoryProvider::default(),
                MultiRoomRelayConfig {
                    blocking_permits: usize::MAX,
                    ..MultiRoomRelayConfig::default()
                },
            );
            assert_eq!(
                multi.blocking_permits.available_permits(),
                Semaphore::MAX_PERMITS
            );
        }
    }

    mod hardening_tests {
        use super::*;
        use collab_history::encode_host_step;
        use collab_provider::{
            AppendReceipt, ChangePage, DurableDocumentStore, ProviderHealth, ProviderResult,
            SnapshotRecord, StoredChange,
        };
        use collab_types::Command;
        use std::pin::Pin;
        use std::sync::atomic::AtomicBool;
        use std::task::{Context, Poll, Waker};
        use tokio::io::ReadBuf;

        struct PausableWriteStream {
            inner: TcpStream,
            paused: Arc<AtomicBool>,
            write_waker: Arc<SyncMutex<Option<Waker>>>,
        }

        impl AsyncRead for PausableWriteStream {
            fn poll_read(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &mut ReadBuf<'_>,
            ) -> Poll<std::io::Result<()>> {
                Pin::new(&mut self.inner).poll_read(cx, buf)
            }
        }

        impl AsyncWrite for PausableWriteStream {
            fn poll_write(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &[u8],
            ) -> Poll<std::io::Result<usize>> {
                if self.paused.load(Ordering::Acquire) {
                    *self.write_waker.lock().unwrap() = Some(cx.waker().clone());
                    return Poll::Pending;
                }
                Pin::new(&mut self.inner).poll_write(cx, buf)
            }

            fn poll_flush(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<std::io::Result<()>> {
                if self.paused.load(Ordering::Acquire) {
                    *self.write_waker.lock().unwrap() = Some(cx.waker().clone());
                    return Poll::Pending;
                }
                Pin::new(&mut self.inner).poll_flush(cx)
            }

            fn poll_shutdown(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<std::io::Result<()>> {
                Pin::new(&mut self.inner).poll_shutdown(cx)
            }
        }

        #[derive(Clone)]
        struct GatedAppendProvider {
            inner: MemoryProvider,
            armed: Arc<AtomicBool>,
            entered: Arc<Notify>,
            gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
        }

        impl GatedAppendProvider {
            fn maybe_block(&self) {
                if self
                    .armed
                    .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    self.entered.notify_waiters();
                    let (lock, cvar) = &*self.gate;
                    let mut open = lock.lock().unwrap();
                    while !*open {
                        open = cvar.wait(open).unwrap();
                    }
                }
            }
        }

        impl DurableDocumentStore for GatedAppendProvider {
            fn append_batch(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                changes: &[Vec<u8>],
            ) -> ProviderResult<AppendReceipt> {
                self.maybe_block();
                self.inner.append_batch(document_id, scope_id, changes)
            }

            fn append_validated_batch(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                changes: &[Arc<collab_history::ChangeRecord>],
            ) -> ProviderResult<AppendReceipt> {
                self.maybe_block();
                self.inner
                    .append_validated_batch(document_id, scope_id, changes)
            }

            fn load_actor_range(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                actor_id: ActorId,
                start_sequence: u64,
                end_sequence: u64,
            ) -> ProviderResult<ChangePage> {
                self.inner.load_actor_range(
                    document_id,
                    scope_id,
                    actor_id,
                    start_sequence,
                    end_sequence,
                )
            }

            fn load_by_ids(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                change_ids: &[ChangeId],
            ) -> ProviderResult<Vec<StoredChange>> {
                self.inner.load_by_ids(document_id, scope_id, change_ids)
            }

            fn load_after_cursor(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                cursor: Option<u64>,
                limit: usize,
            ) -> ProviderResult<ChangePage> {
                self.inner
                    .load_after_cursor(document_id, scope_id, cursor, limit)
            }

            fn read_latest_snapshot(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<Option<SnapshotRecord>> {
                self.inner.read_latest_snapshot(document_id, scope_id)
            }

            fn latest_snapshot_generation(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<Option<u64>> {
                self.inner.latest_snapshot_generation(document_id, scope_id)
            }

            fn compare_and_swap_snapshot(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                expected_generation: u64,
                snapshot: SnapshotRecord,
            ) -> ProviderResult<bool> {
                self.inner.compare_and_swap_snapshot(
                    document_id,
                    scope_id,
                    expected_generation,
                    snapshot,
                )
            }

            fn read_scope_lineage(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<collab_provider::ScopeLineage> {
                self.inner.read_scope_lineage(document_id, scope_id)
            }

            fn record_scope_predecessor(
                &self,
                record: collab_provider::ScopePredecessorRecord,
            ) -> ProviderResult<()> {
                self.inner.record_scope_predecessor(record)
            }

            fn seal_scope(&self, record: collab_provider::ScopeSealRecord) -> ProviderResult<()> {
                self.inner.seal_scope(record)
            }

            fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
                self.inner.list_scopes(document_id)
            }

            fn health_check(&self) -> ProviderResult<ProviderHealth> {
                self.inner.health_check()
            }
        }

        struct GateReleaseGuard {
            gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
        }

        impl GateReleaseGuard {
            fn release(&self) {
                let (lock, cvar) = &*self.gate;
                *lock.lock().unwrap() = true;
                cvar.notify_all();
            }
        }

        impl Drop for GateReleaseGuard {
            fn drop(&mut self) {
                self.release();
            }
        }

        #[derive(Clone)]
        struct PanickingAppendProvider {
            inner: MemoryProvider,
            panic_once: Arc<AtomicBool>,
        }

        impl DurableDocumentStore for PanickingAppendProvider {
            fn append_batch(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                changes: &[Vec<u8>],
            ) -> ProviderResult<AppendReceipt> {
                if self
                    .panic_once
                    .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    panic!("simulated provider append panic");
                }
                self.inner.append_batch(document_id, scope_id, changes)
            }

            fn append_validated_batch(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                changes: &[Arc<collab_history::ChangeRecord>],
            ) -> ProviderResult<AppendReceipt> {
                if self
                    .panic_once
                    .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    panic!("simulated provider append panic");
                }
                self.inner
                    .append_validated_batch(document_id, scope_id, changes)
            }

            fn load_actor_range(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                actor_id: ActorId,
                start_sequence: u64,
                end_sequence: u64,
            ) -> ProviderResult<ChangePage> {
                self.inner.load_actor_range(
                    document_id,
                    scope_id,
                    actor_id,
                    start_sequence,
                    end_sequence,
                )
            }

            fn load_by_ids(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                change_ids: &[ChangeId],
            ) -> ProviderResult<Vec<StoredChange>> {
                self.inner.load_by_ids(document_id, scope_id, change_ids)
            }

            fn load_after_cursor(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                cursor: Option<u64>,
                limit: usize,
            ) -> ProviderResult<ChangePage> {
                self.inner
                    .load_after_cursor(document_id, scope_id, cursor, limit)
            }

            fn read_latest_snapshot(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<Option<SnapshotRecord>> {
                self.inner.read_latest_snapshot(document_id, scope_id)
            }

            fn latest_snapshot_generation(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<Option<u64>> {
                self.inner.latest_snapshot_generation(document_id, scope_id)
            }

            fn compare_and_swap_snapshot(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
                expected_generation: u64,
                snapshot: SnapshotRecord,
            ) -> ProviderResult<bool> {
                self.inner.compare_and_swap_snapshot(
                    document_id,
                    scope_id,
                    expected_generation,
                    snapshot,
                )
            }

            fn read_scope_lineage(
                &self,
                document_id: DocumentId,
                scope_id: ScopeId,
            ) -> ProviderResult<collab_provider::ScopeLineage> {
                self.inner.read_scope_lineage(document_id, scope_id)
            }

            fn record_scope_predecessor(
                &self,
                record: collab_provider::ScopePredecessorRecord,
            ) -> ProviderResult<()> {
                self.inner.record_scope_predecessor(record)
            }

            fn seal_scope(&self, record: collab_provider::ScopeSealRecord) -> ProviderResult<()> {
                self.inner.seal_scope(record)
            }

            fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
                self.inner.list_scopes(document_id)
            }

            fn health_check(&self) -> ProviderResult<ProviderHealth> {
                self.inner.health_check()
            }
        }

        async fn open_thin_client(
            url: &str,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> (ClientSocket, ActorId) {
            let (mut socket, _) = connect_async(url).await.unwrap();
            let open = WireFrame::client_open(document_id, scope_id, 1, 1024 * 1024, true);
            write_frame(&mut socket, &open).await;
            let resp = read_frame(&mut socket).await;
            assert_eq!(resp.frame_type, FrameType::ServerOpen);
            (socket, resp.session_id)
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn evicted_slow_consumer_cannot_overwrite_reconnected_presence_and_reader_terminates()
        {
            let doc = document(230);
            let scp = scope(230);
            let relay = test_relay(doc, scp).await.with_outbound_queue_frames(1);

            let paused = Arc::new(AtomicBool::new(false));
            let write_waker: Arc<SyncMutex<Option<Waker>>> = Arc::new(SyncMutex::new(None));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());

            let (reg1_done_tx, reg1_done_rx) = oneshot::channel::<WsResult<()>>();
            let relay_server = relay.clone();
            let paused_server = Arc::clone(&paused);
            let waker_server = Arc::clone(&write_waker);
            let server = tokio::spawn(async move {
                // 1st connection: Peer B (unthrottled).
                let (peer_tcp, _) = listener.accept().await.unwrap();
                let r1 = relay_server.clone();
                let h_peer = tokio::spawn(async move {
                    let ws = accept_async(peer_tcp).await.unwrap();
                    let _ = r1.handle_socket(ws).await;
                });

                // 2nd connection: reg_1 (write-pausable slow consumer).
                let (reg1_tcp, _) = listener.accept().await.unwrap();
                let r2 = relay_server.clone();
                let h_reg1 = tokio::spawn(async move {
                    let slow_stream = PausableWriteStream {
                        inner: reg1_tcp,
                        paused: paused_server,
                        write_waker: waker_server,
                    };
                    let ws = accept_async(slow_stream).await.unwrap();
                    let res = r2.handle_socket(ws).await;
                    let _ = reg1_done_tx.send(res);
                });

                // 3rd connection: reg_2 (reconnected session with the same session_id).
                let (reg2_tcp, _) = listener.accept().await.unwrap();
                let r3 = relay_server.clone();
                let h_reg2 = tokio::spawn(async move {
                    let ws = accept_async(reg2_tcp).await.unwrap();
                    let _ = r3.handle_socket(ws).await;
                });

                let _ = (h_peer.await, h_reg1.await, h_reg2.await);
            });

            let mut peer_b = connect_client(&url, actor(2), doc, scp).await;
            let mut client_reg1 = connect_client(&url, actor(1), doc, scp).await;

            // Publish initial presence on reg_1.
            write_frame(
                &mut client_reg1,
                &WireFrame::presence_update(actor(1), doc, scp, 1, b"reg-1-initial".to_vec()),
            )
            .await;
            let initial_pres = read_frame(&mut peer_b).await;
            assert_eq!(initial_pres.frame_type, FrameType::PresenceUpdate);

            // Pause reg_1 writes and submit 3 durable changes from Peer B to evict reg_1.
            paused.store(true, Ordering::Release);
            let mut author_b = DocumentRuntime::new(doc, scp, actor(2));
            let c1 = author_b.seed_root_text("a").unwrap();
            let text_id = root_text_id(&c1);
            let mut changes = vec![c1.outbound_change];
            for idx in 1..=2 {
                let res = author_b
                    .transact(
                        collab_types::TransactionMetadata::default(),
                        &[Command::InsertText {
                            text_id,
                            scalar_index: idx,
                            text: "b".into(),
                        }],
                    )
                    .unwrap();
                changes.push(res.outbound_change);
            }
            for (req_id, change) in (1u64..).zip(changes) {
                write_frame(
                    &mut peer_b,
                    &WireFrame::change_batch(actor(2), doc, scp, req_id, vec![change]),
                )
                .await;
                assert_eq!(read_frame(&mut peer_b).await.frame_type, FrameType::Ack);
            }
            // Fence on Peer B so eviction completed.
            write_frame(&mut peer_b, &WireFrame::ping(actor(2), doc, scp)).await;
            assert_eq!(read_frame(&mut peer_b).await.frame_type, FrameType::Pong);
            assert_eq!(relay.active_session_count(), 1);
            assert!(relay.presence_for(actor(1)).await.is_none());

            // Reconnect the SAME session_id as reg_2 and publish fresh presence.
            let mut client_reg2 = connect_client(&url, actor(1), doc, scp).await;
            write_frame(
                &mut client_reg2,
                &WireFrame::presence_update(actor(1), doc, scp, 1, b"reg-2-fresh".to_vec()),
            )
            .await;
            let reg2_pres = tokio::time::timeout(Duration::from_secs(2), read_frame(&mut peer_b))
                .await
                .expect("Peer B must receive reg_2 presence");
            assert_eq!(reg2_pres.frame_type, FrameType::PresenceUpdate);
            assert_eq!(
                relay.presence_for(actor(1)).await.unwrap().body,
                b"reg-2-fresh"
            );

            // Late presence frame from evicted reg_1 (with higher sequence!) while socket is still open.
            let _ = client_reg1
                .send(Message::Binary(
                    WireFrame::presence_update(actor(1), doc, scp, 99, b"stale-reg-1".to_vec())
                        .encode()
                        .unwrap(),
                ))
                .await;

            // Unpause reg_1 write side so writer can flush SlowConsumer Nack + Close cleanly.
            paused.store(false, Ordering::Release);
            if let Some(waker) = write_waker.lock().unwrap().take() {
                waker.wake();
            }

            // reg_1's server reader task MUST terminate on its own without client_reg1 closing.
            tokio::time::timeout(Duration::from_secs(2), reg1_done_rx)
                .await
                .expect("evicted slow consumer reader loop must terminate cleanly")
                .expect("reg_1 completion channel should receive result")
                .expect("evicted slow consumer should exit without error");

            // Give any stray broadcast a brief window to surface if buggy.
            assert!(
                tokio::time::timeout(Duration::from_millis(120), peer_b.next())
                    .await
                    .is_err(),
                "evicted reg_1 presence must NOT be broadcast to Peer B"
            );

            // reg_2's presence MUST remain intact!
            let retained = relay
                .presence_for(actor(1))
                .await
                .expect("reg_2 presence must still exist");
            assert_eq!(retained.sequence, 1);
            assert_eq!(retained.body, b"reg-2-fresh");
            assert_eq!(relay.active_session_count(), 2);

            drop(client_reg1);
            drop(client_reg2);
            drop(peer_b);
            server.abort();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn dropped_handle_socket_future_cleans_up_session_presence_and_thin_session() {
            let doc = document(231);
            let scp = scope(231);
            let relay = test_relay(doc, scp).await;
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());

            // 1. Embedded session dropped mid-connection.
            let (emb_tx, emb_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let (thin_tx, thin_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let (reconn_tx, reconn_rx) =
                oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let relay_srv = relay.clone();
            let accept_task = tokio::spawn(async move {
                let (s1, _) = listener.accept().await.unwrap();
                let r1 = relay_srv.clone();
                let _ = emb_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s1).await?;
                    r1.handle_socket(ws).await
                }));

                let (s2, _) = listener.accept().await.unwrap();
                let r2 = relay_srv.clone();
                let _ = reconn_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s2).await?;
                    r2.handle_socket(ws).await
                }));

                let (s3, _) = listener.accept().await.unwrap();
                let r3 = relay_srv.clone();
                let _ = thin_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s3).await?;
                    r3.handle_socket(ws).await
                }));
            });

            let mut client_emb = connect_client(&url, actor(1), doc, scp).await;
            let emb_handle = emb_rx.await.unwrap();
            write_frame(
                &mut client_emb,
                &WireFrame::presence_update(actor(1), doc, scp, 1, b"ephemeral".to_vec()),
            )
            .await;
            write_frame(&mut client_emb, &WireFrame::ping(actor(1), doc, scp)).await;
            assert_eq!(
                read_frame(&mut client_emb).await.frame_type,
                FrameType::Pong
            );
            assert_eq!(relay.active_session_count(), 1);
            assert!(relay.presence_for(actor(1)).await.is_some());

            // Abort/drop the handle_socket future while client_emb stays open!
            emb_handle.abort();
            let _ = emb_handle.await;

            assert_eq!(
                relay.active_session_count(),
                0,
                "dropping handle_socket future must remove session registration"
            );
            assert!(
                relay.presence_for(actor(1)).await.is_none(),
                "dropping handle_socket future must remove session presence"
            );

            // Same session_id must immediately be able to reconnect.
            let client_reconn = connect_client(&url, actor(1), doc, scp).await;
            let reconn_handle = reconn_rx.await.unwrap();
            assert_eq!(relay.active_session_count(), 1);
            reconn_handle.abort();
            let _ = reconn_handle.await;
            assert_eq!(relay.active_session_count(), 0);
            drop(client_reconn);
            drop(client_emb);

            // 2. Thin session dropped mid-connection.
            let (client_thin, thin_id) = open_thin_client(&url, doc, scp).await;
            let thin_handle = thin_rx.await.unwrap();
            assert_eq!(relay.active_session_count(), 1);
            assert!(relay.room.read().await.has_thin_session(thin_id));

            thin_handle.abort();
            let _ = thin_handle.await;

            assert_eq!(
                relay.active_session_count(),
                0,
                "dropping thin handle_socket future must remove session registration"
            );
            // Allow spawned room cleanup if room lock was briefly contended.
            let mut thin_closed = false;
            for _ in 0..20 {
                if !relay.room.read().await.has_thin_session(thin_id) {
                    thin_closed = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(
                thin_closed,
                "dropping thin handle_socket future must close room thin session"
            );

            drop(client_thin);
            accept_task.abort();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn cancelled_change_batch_submitter_still_fans_out_persisted_batch_to_peers() {
            let doc = document(232);
            let scp = scope(232);
            let entered = Arc::new(Notify::new());
            let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let gate_guard = GateReleaseGuard {
                gate: Arc::clone(&gate),
            };
            let provider = GatedAppendProvider {
                inner: MemoryProvider::default(),
                armed: Arc::new(AtomicBool::new(true)),
                entered: Arc::clone(&entered),
                gate: Arc::clone(&gate),
            };
            let room = RelayRoom::recover(
                provider.clone(),
                doc,
                scp,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let relay = WebSocketRelay::new(room);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());

            let (sub_tx, sub_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let (peer_tx, peer_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let relay_srv = relay.clone();
            let accept_task = tokio::spawn(async move {
                let (s1, _) = listener.accept().await.unwrap();
                let r1 = relay_srv.clone();
                let _ = sub_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s1).await?;
                    r1.handle_socket(ws).await
                }));

                let (s2, _) = listener.accept().await.unwrap();
                let r2 = relay_srv.clone();
                let _ = peer_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s2).await?;
                    r2.handle_socket(ws).await
                }));
            });

            let mut submitter = connect_client(&url, actor(1), doc, scp).await;
            let submitter_handle = sub_rx.await.unwrap();
            let mut peer = connect_client(&url, actor(2), doc, scp).await;
            let peer_handle = peer_rx.await.unwrap();

            let mut author = DocumentRuntime::new(doc, scp, actor(1));
            let seed = author.seed_root_text("persisted-must-fanout").unwrap();
            let entered_fut = entered.notified();
            tokio::pin!(entered_fut);
            entered_fut.as_mut().enable();

            write_frame(
                &mut submitter,
                &WireFrame::change_batch(actor(1), doc, scp, 1, vec![seed.outbound_change.clone()]),
            )
            .await;
            tokio::time::timeout(Duration::from_secs(5), entered_fut)
                .await
                .expect("submitter must enter provider append_validated_batch");

            // Cancel/drop the submitter's handle_socket future mid-submit!
            submitter_handle.abort();
            let _ = submitter_handle.await;
            assert_eq!(relay.active_session_count(), 1);

            // Release the provider gate so the in-flight batch persists cleanly.
            gate_guard.release();

            // Peer MUST still receive the fan-out ChangeBatch for the persisted batch!
            let fanout = tokio::time::timeout(Duration::from_secs(3), read_frame(&mut peer))
                .await
                .expect("live peer must receive fan-out after submitter future is cancelled");
            assert_eq!(fanout.frame_type, FrameType::ChangeBatch);
            let FramePayload::ChangeBatch { changes } = fanout.payload else {
                panic!("expected ChangeBatch fan-out, got {:?}", fanout.payload);
            };
            assert_eq!(changes, vec![seed.outbound_change]);
            assert_eq!(
                relay.room.read().await.runtime().graph().accepted().len(),
                1
            );

            drop(submitter);
            drop(peer);
            peer_handle.abort();
            accept_task.abort();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn cancelled_thin_command_submitter_still_fans_out_persisted_change_to_peers() {
            let doc = document(233);
            let scp = scope(233);
            let entered = Arc::new(Notify::new());
            let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let gate_guard = GateReleaseGuard {
                gate: Arc::clone(&gate),
            };
            let provider = GatedAppendProvider {
                inner: MemoryProvider::default(),
                armed: Arc::new(AtomicBool::new(true)),
                entered: Arc::clone(&entered),
                gate: Arc::clone(&gate),
            };
            let room =
                RelayRoom::recover(provider, doc, scp, actor(250), RelayRoomConfig::default())
                    .unwrap();
            let relay = WebSocketRelay::new(room);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());

            let (sub_tx, sub_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let (emb_tx, emb_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let (thin_tx, thin_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let relay_srv = relay.clone();
            let accept_task = tokio::spawn(async move {
                let (s1, _) = listener.accept().await.unwrap();
                let r1 = relay_srv.clone();
                let _ = sub_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s1).await?;
                    r1.handle_socket(ws).await
                }));
                let (s2, _) = listener.accept().await.unwrap();
                let r2 = relay_srv.clone();
                let _ = emb_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s2).await?;
                    r2.handle_socket(ws).await
                }));
                let (s3, _) = listener.accept().await.unwrap();
                let r3 = relay_srv.clone();
                let _ = thin_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s3).await?;
                    r3.handle_socket(ws).await
                }));
            });

            let (mut thin_sub, thin_sub_id) = open_thin_client(&url, doc, scp).await;
            let sub_handle = sub_rx.await.unwrap();
            let mut emb_peer = connect_client(&url, actor(2), doc, scp).await;
            let emb_handle = emb_rx.await.unwrap();
            let (mut thin_peer, thin_peer_id) = open_thin_client(&url, doc, scp).await;
            let thin_handle = thin_rx.await.unwrap();

            let entered_fut = entered.notified();
            tokio::pin!(entered_fut);
            entered_fut.as_mut().enable();

            write_frame(
                &mut thin_sub,
                &WireFrame::command_execute(
                    thin_sub_id,
                    doc,
                    scp,
                    1,
                    encode_host_step(&Command::CreateRootText).unwrap(),
                    true,
                    None,
                ),
            )
            .await;
            tokio::time::timeout(Duration::from_secs(5), entered_fut)
                .await
                .expect("thin command must enter provider append_validated_batch");

            // Cancel thin submitter mid-command!
            sub_handle.abort();
            let _ = sub_handle.await;

            // Release provider gate so the thin command persists cleanly.
            gate_guard.release();

            let emb_fanout =
                tokio::time::timeout(Duration::from_secs(3), read_frame(&mut emb_peer))
                    .await
                    .expect(
                        "embedded peer must receive ChangeBatch fan-out after thin submitter drops",
                    );
            assert_eq!(emb_fanout.frame_type, FrameType::ChangeBatch);

            let thin_fanout =
                tokio::time::timeout(Duration::from_secs(3), read_frame(&mut thin_peer))
                    .await
                    .expect("thin peer must receive PatchPush fan-out after thin submitter drops");
            assert_eq!(thin_fanout.frame_type, FrameType::PatchPush);

            let mut sub_closed = false;
            for _ in 0..30 {
                if !relay.room.read().await.has_thin_session(thin_sub_id) {
                    sub_closed = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(
                sub_closed,
                "cancelled thin submitter session must be closed in room"
            );
            assert!(relay.room.read().await.has_thin_session(thin_peer_id));

            drop(thin_sub);
            drop(emb_peer);
            drop(thin_peer);
            emb_handle.abort();
            thin_handle.abort();
            accept_task.abort();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn blocking_task_panic_returns_transport_error_without_crashing_relay() {
            let doc = document(234);
            let scp = scope(234);
            let provider = PanickingAppendProvider {
                inner: MemoryProvider::default(),
                panic_once: Arc::new(AtomicBool::new(true)),
            };
            let room =
                RelayRoom::recover(provider, doc, scp, actor(250), RelayRoomConfig::default())
                    .unwrap();
            let relay = WebSocketRelay::new(room);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());

            let (h1_tx, h1_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let (h2_tx, h2_rx) = oneshot::channel::<tokio::task::JoinHandle<WsResult<()>>>();
            let relay_srv = relay.clone();
            let accept_task = tokio::spawn(async move {
                let (s1, _) = listener.accept().await.unwrap();
                let r1 = relay_srv.clone();
                let _ = h1_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s1).await?;
                    r1.handle_socket(ws).await
                }));
                let (s2, _) = listener.accept().await.unwrap();
                let r2 = relay_srv.clone();
                let _ = h2_tx.send(tokio::spawn(async move {
                    let ws = accept_async(s2).await?;
                    r2.handle_socket(ws).await
                }));
            });

            let mut client1 = connect_client(&url, actor(1), doc, scp).await;
            let h1 = h1_rx.await.unwrap();
            let mut author1 = DocumentRuntime::new(doc, scp, actor(1));
            let c1 = author1.seed_root_text("boom").unwrap();
            write_frame(
                &mut client1,
                &WireFrame::change_batch(actor(1), doc, scp, 1, vec![c1.outbound_change]),
            )
            .await;

            // Server task must NOT panic; it must return Err(WsRelayError::Transport(_)).
            let join_res = tokio::time::timeout(Duration::from_secs(3), h1)
                .await
                .expect("handler task must finish after blocking panic");
            let handler_res =
                join_res.expect("relay handler task must not panic on blocking panic");
            assert!(
                matches!(handler_res, Err(WsRelayError::Transport(_))),
                "expected WsRelayError::Transport on blocking task panic, got {handler_res:?}"
            );
            assert_eq!(relay.active_session_count(), 0);

            // Subsequent client must still connect and commit cleanly!
            let mut client2 = connect_client(&url, actor(2), doc, scp).await;
            let h2 = h2_rx.await.unwrap();
            let mut author2 = DocumentRuntime::new(doc, scp, actor(2));
            let c2 = author2.seed_root_text("after-panic").unwrap();
            write_frame(
                &mut client2,
                &WireFrame::change_batch(actor(2), doc, scp, 2, vec![c2.outbound_change]),
            )
            .await;
            let ack = tokio::time::timeout(Duration::from_secs(3), read_frame(&mut client2))
                .await
                .expect("subsequent client must receive Ack");
            assert_eq!(ack.frame_type, FrameType::Ack);

            drop(client1);
            drop(client2);
            h2.abort();
            accept_task.abort();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn poisoned_internal_mutex_returns_error_without_panicking() {
            let doc = document(235);
            let scp = scope(235);
            let relay = test_relay(doc, scp).await;

            // Poison relay.sessions on a background OS thread.
            let sessions_clone = Arc::clone(&relay.sessions);
            let _ = std::thread::spawn(move || {
                let _guard = sessions_clone.lock().unwrap();
                panic!("intentional poison for sessions lock");
            })
            .join();
            assert!(relay.sessions.is_poisoned());

            // Infallible getter must not panic.
            assert_eq!(relay.active_session_count(), 0);

            // Fallible operations must return Err(WsRelayError::Transport(_)) without panicking.
            let (tx, _rx) =
                SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
            let (term_tx, _term_rx) = oneshot::channel();
            let reg_res = relay.register_session(actor(1), tx, term_tx, true, false);
            assert!(
                matches!(reg_res, Err(WsRelayError::Transport(_))),
                "poisoned sessions lock must return Transport error, got {reg_res:?}"
            );

            let bcast_res = relay
                .broadcast_except(
                    actor(1),
                    WireFrame::presence_update(actor(1), doc, scp, 1, b"x".to_vec()),
                    false,
                )
                .await;
            assert!(
                matches!(bcast_res, Err(WsRelayError::Transport(_))),
                "poisoned sessions lock on broadcast must return Transport error, got {bcast_res:?}"
            );

            // Poison relay.presence and confirm presence_for does not panic.
            let presence_clone = Arc::clone(&relay.presence);
            let _ = std::thread::spawn(move || {
                let _guard = presence_clone.lock().unwrap();
                panic!("intentional poison for presence lock");
            })
            .join();
            assert!(relay.presence.is_poisoned());
            assert!(relay.presence_for(actor(1)).await.is_none());

            // Poison MultiRoomWebSocketRelay.rooms and confirm loaded_room_count & lookup do not panic.
            let multi = MultiRoomWebSocketRelay::new(
                MemoryProvider::default(),
                MultiRoomRelayConfig::default(),
            );
            let rooms_clone = Arc::clone(&multi.rooms);
            let _ = std::thread::spawn(move || {
                let _guard = rooms_clone.lock().unwrap();
                panic!("intentional poison for rooms lock");
            })
            .join();
            assert!(multi.rooms.is_poisoned());
            assert_eq!(multi.loaded_room_count().await, 0);
            let hello = WireFrame::client_hello(actor(1), doc, scp, 1024, official_registry());
            let acq_res = multi.acquire_or_recover_room(&hello, scp).await;
            assert!(
                matches!(acq_res, Err(WsRelayError::Transport(_))),
                "poisoned rooms lock must return Transport error"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn max_concurrent_sessions_rejects_excess_and_recovers_after_disconnect() {
            // 1. Single-room WebSocketRelay cap = 1.
            let doc = document(236);
            let scp = scope(236);
            let relay = test_relay(doc, scp).await.with_max_concurrent_sessions(1);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let relay_srv = relay.clone();
            let server = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let r = relay_srv.clone();
                    tokio::spawn(async move {
                        if let Ok(ws) = accept_async(stream).await {
                            let _ = r.handle_socket(ws).await;
                        }
                    });
                }
            });

            let client1 = connect_client(&url, actor(1), doc, scp).await;
            assert_eq!(relay.active_session_count(), 1);

            // Second embedded client must receive SessionCapacityExceeded Nack + Close.
            {
                let (mut client2, _) = connect_async(&url).await.unwrap();
                let mut hello =
                    WireFrame::client_hello(actor(2), doc, scp, 1024 * 1024, official_registry());
                hello.request_id = Some(42);
                write_frame(&mut client2, &hello).await;
                let nack_frame =
                    tokio::time::timeout(Duration::from_secs(2), read_frame(&mut client2))
                        .await
                        .expect("capacity rejection Nack must arrive");
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!(
                        "expected SessionCapacityExceeded Nack, got {:?}",
                        nack_frame.payload
                    );
                };
                assert_eq!(nack.code, "SessionCapacityExceeded");
                assert_eq!(nack_frame.request_id, Some(42));
                let close_frame =
                    tokio::time::timeout(Duration::from_secs(2), read_frame(&mut client2))
                        .await
                        .expect("capacity rejection Close must arrive");
                assert_eq!(close_frame.frame_type, FrameType::Close);
            }

            // Second thin client must also receive SessionCapacityExceeded Nack + Close without
            // leaking a room thin session.
            {
                let (mut thin2, _) = connect_async(&url).await.unwrap();
                let open = WireFrame::client_open(doc, scp, 43, 1024 * 1024, true);
                write_frame(&mut thin2, &open).await;
                let nack_frame =
                    tokio::time::timeout(Duration::from_secs(2), read_frame(&mut thin2))
                        .await
                        .expect("thin capacity rejection Nack must arrive");
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!(
                        "expected SessionCapacityExceeded Nack for thin client, got {:?}",
                        nack_frame.payload
                    );
                };
                assert_eq!(nack.code, "SessionCapacityExceeded");
                assert_eq!(nack_frame.request_id, Some(43));
                let close_frame =
                    tokio::time::timeout(Duration::from_secs(2), read_frame(&mut thin2))
                        .await
                        .expect("thin capacity rejection Close must arrive");
                assert_eq!(close_frame.frame_type, FrameType::Close);
                assert_eq!(relay.room.read().await.thin_session_count(), 0);
            }
            assert_eq!(relay.active_session_count(), 1);

            // Disconnect client 1 -> wait for slot release -> client 2 succeeds!
            drop(client1);
            for _ in 0..50 {
                if relay.active_session_count() == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(relay.active_session_count(), 0);

            let client2_ok = connect_client(&url, actor(2), doc, scp).await;
            assert_eq!(relay.active_session_count(), 1);
            drop(client2_ok);
            server.abort();

            // 2. MultiRoomWebSocketRelay global cap = 1 across distinct rooms.
            let doc_a = document(237);
            let scope_a = scope(237);
            let doc_b = document(238);
            let scope_b = scope(238);
            let multi = MultiRoomWebSocketRelay::new(
                MemoryProvider::default(),
                MultiRoomRelayConfig {
                    max_concurrent_sessions: 1,
                    ..MultiRoomRelayConfig::default()
                },
            );
            let m_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let m_url = format!("ws://{}", m_listener.local_addr().unwrap());
            let multi_srv = multi.clone();
            let m_server = tokio::spawn(async move {
                while let Ok((stream, _)) = m_listener.accept().await {
                    let m = multi_srv.clone();
                    tokio::spawn(async move {
                        if let Ok(ws) = accept_async(stream).await {
                            let _ = m.handle_socket(ws).await;
                        }
                    });
                }
            });

            let room_a_client = connect_client(&m_url, actor(1), doc_a, scope_a).await;
            assert_eq!(multi.loaded_room_count().await, 1);

            // Client on Room B must be rejected by the global cap without even loading Room B!
            {
                let (mut room_b_rejected, _) = connect_async(&m_url).await.unwrap();
                let mut hello = WireFrame::client_hello(
                    actor(2),
                    doc_b,
                    scope_b,
                    1024 * 1024,
                    official_registry(),
                );
                hello.request_id = Some(99);
                write_frame(&mut room_b_rejected, &hello).await;
                let nack_frame =
                    tokio::time::timeout(Duration::from_secs(2), read_frame(&mut room_b_rejected))
                        .await
                        .expect("multi-room capacity Nack must arrive");
                let FramePayload::Nack(nack) = nack_frame.payload else {
                    panic!(
                        "expected SessionCapacityExceeded Nack on multi-room, got {:?}",
                        nack_frame.payload
                    );
                };
                assert_eq!(nack.code, "SessionCapacityExceeded");
                assert_eq!(nack_frame.request_id, Some(99));
                let close_frame =
                    tokio::time::timeout(Duration::from_secs(2), read_frame(&mut room_b_rejected))
                        .await
                        .expect("multi-room capacity Close must arrive");
                assert_eq!(close_frame.frame_type, FrameType::Close);
            }
            assert_eq!(
                multi.loaded_room_count().await,
                1,
                "rejected session must not load an extra room"
            );

            // Disconnect Room A client -> Room B client now succeeds!
            drop(room_a_client);
            tokio::time::sleep(Duration::from_millis(50)).await;
            let room_b_ok = connect_client(&m_url, actor(2), doc_b, scope_b).await;
            assert_eq!(multi.loaded_room_count().await, 2);
            drop(room_b_ok);
            m_server.abort();
        }

        #[tokio::test]
        async fn stale_registration_record_presence_cannot_overwrite_replacement() {
            let doc = document(239);
            let scp = scope(239);
            let relay = test_relay(doc, scp).await;

            let (tx1, _rx1) =
                SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
            let (term1, _term_rx1) = oneshot::channel();
            let reg1 = relay
                .register_session(actor(1), tx1, term1, true, false)
                .unwrap();
            assert_eq!(
                relay
                    .record_presence_if_owner(actor(1), reg1, 1, b"reg1-live")
                    .unwrap(),
                Some(true)
            );

            // Evict reg1 and reconnect the same session_id as reg2.
            relay
                .terminate_session_with_signal(actor(1), reg1, Vec::new(), None)
                .await;
            assert!(relay.presence_for(actor(1)).await.is_none());

            let (tx2, _rx2) =
                SessionSender::channel(1, DEFAULT_OUTBOUND_QUEUE_BYTES, DEFAULT_MAX_FRAME_BYTES);
            let (term2, _term_rx2) = oneshot::channel();
            let reg2 = relay
                .register_session(actor(1), tx2, term2, true, false)
                .unwrap();
            assert_eq!(
                relay
                    .record_presence_if_owner(actor(1), reg2, 1, b"reg2-fresh")
                    .unwrap(),
                Some(true)
            );

            // Even if reg1 had already dequeued a frame with higher sequence=999 before reader
            // cancellation fired, record_presence_if_owner MUST reject it as non-owner (Ok(None))
            // and leave reg2's presence untouched!
            assert_eq!(
                relay
                    .record_presence_if_owner(actor(1), reg1, 999, b"reg1-stale")
                    .unwrap(),
                None
            );
            let retained = relay.presence_for(actor(1)).await.unwrap();
            assert_eq!(retained.sequence, 1);
            assert_eq!(retained.body, b"reg2-fresh");
        }
    }
}
