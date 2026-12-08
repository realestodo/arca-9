pub mod instrumentation;
pub mod kernel;

#[cfg(test)]
mod identifier_head_outcomes;

use collab_types::identifier_cbor::{self, CborId};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use collab_codec::{
    canonical_map, decode_canonical_with_limits, encode, expect_bytes, expect_text, expect_u64,
    CanonicalFragment, CborValue, DecodeLimits,
};
use collab_history::{ChangeGraph, Version};
use collab_text::ProductionTextState;
use collab_types::{
    ArtifactKind, AtomRef, CanonicalBytesCache, ChangeId, CollabError, CommentId, CommentMessage,
    CommentStatus, CommentThread, DocumentId, FrontierHash, KernelStateHash, LimitKind,
    MetadataValue, OperationId, Result, ScopeId, ScopePolicyState, SharedMap, SnapshotBlobHash,
    SnapshotInvariant, TextAnchor, TextId, TextRange, ViewHash, MAX_FRONTIER_HEADS_V1,
    MAX_OPERATIONS_PER_CHANGE_V1, MAX_SNAPSHOT_BYTES_V1,
};
use sha2::{Digest, Sha256};

/// A text of the materialized store. Entries are shared by `Arc`, so cloning a store, taking a
/// snapshot, and copying the outer map never deep-clone an entry, and a write clones only the entry
/// it touches (RM4.6 P3, BK5).
pub type TextEntry = Arc<ProductionTextState>;
/// A comment thread of the materialized store, shared like [`TextEntry`].
pub type CommentEntry = Arc<CommentThread>;

/// The single snapshot-blob format and canonical-state epoch (ADR-0021).
pub const SNAPSHOT_FORMAT_VERSION: u16 = 4;
pub const CANONICAL_STATE_EPOCH: u16 = 4;
const SUPPORTED_SNAPSHOT_FORMAT_VERSIONS: &[u64] = &[SNAPSHOT_FORMAT_VERSION as u64];
const KERNEL_STATE_DOMAIN: &[u8] = b"collab-runtime/state/v4";
const VIEW_DOMAIN: &[u8] = b"collab-runtime/view/v1";
const FRONTIER_DOMAIN: &[u8] = b"collab-runtime/frontier/v1";
const SNAPSHOT_BLOB_DOMAIN: &[u8] = b"collab-runtime/snapshot-blob/v4";

/// Derived `KernelStateHash` cache on [`Snapshot`].
///
/// Mirrors [`CanonicalBytesCache`]: excluded from `PartialEq`/`Eq` so a populated
/// cache and an empty cache over the same snapshot compare equal, carried across
/// `Clone` because a cloned snapshot has identical canonical state, and reset
/// whenever a constructor replaces snapshot state (such as
/// [`Snapshot::with_component_kernel`]).
#[derive(Debug, Default, Clone)]
struct StateHashCache {
    slot: OnceLock<KernelStateHash>,
}

impl StateHashCache {
    fn new() -> Self {
        Self {
            slot: OnceLock::new(),
        }
    }

    #[cfg(test)]
    fn get(&self) -> Option<&KernelStateHash> {
        self.slot.get()
    }

    fn get_or_try_init<F>(&self, init: F) -> Result<KernelStateHash>
    where
        F: FnOnce() -> Result<KernelStateHash>,
    {
        if let Some(hash) = self.slot.get() {
            return Ok(*hash);
        }
        let hash = init()?;
        Ok(*self.slot.get_or_init(|| hash))
    }
}

impl PartialEq for StateHashCache {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for StateHashCache {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    document_id: DocumentId,
    scope_id: ScopeId,
    version: Version,
    actor_clock: SharedMap<(collab_types::ActorId, u64), ChangeId>,
    actor_dependencies: SharedMap<ChangeId, BTreeSet<ChangeId>>,
    texts: SharedMap<TextId, TextEntry>,
    comments: SharedMap<CommentId, CommentEntry>,
    quarantined: Vec<ChangeId>,
    component_kernel: kernel::ComponentKernelMetadata,
    canonical_state_cache: CanonicalBytesCache,
    snapshot_blob_cache: CanonicalBytesCache,
    state_hash_cache: StateHashCache,
}

/// The exact measure of a snapshot against the byte and value budgets (`Snapshot::budget_measure`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetMeasure {
    pub bytes: usize,
    pub values: usize,
}

/// Bounded, canonical snapshot bytes for inspection. This is deliberately not
/// a ValidatedSnapshot and cannot be passed to runtime restoration.
#[derive(Debug, Clone)]
pub struct SnapshotInspection {
    bytes: Vec<u8>,
    format_version: u16,
    admission_error: Option<CollabError>,
}

impl SnapshotInspection {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        Self::decode_with_max_bytes(bytes, MAX_SNAPSHOT_BYTES_V1)
    }

    pub fn decode_with_max_bytes(bytes: &[u8], maximum: usize) -> Result<Self> {
        let maximum = maximum.min(MAX_SNAPSHOT_BYTES_V1);
        if bytes.len() > maximum {
            return Err(CollabError::limit_exceeded(
                LimitKind::SnapshotBytes,
                bytes.len(),
                maximum,
            ));
        }
        let wrapper = decode_canonical_with_limits(bytes, DecodeLimits::snapshot_wrapper(maximum))
            .map_err(codec_error)?;
        let mut fields = map_fields(wrapper, "snapshot-inspection")?;
        let version = expect_u64(
            take_field(&mut fields, "snapshot_format_version")?,
            "snapshot-format-version",
        )
        .map_err(codec_error)?;
        if version != u64::from(SNAPSHOT_FORMAT_VERSION) {
            return Err(CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::SnapshotBlob,
                requested: version,
                supported: SUPPORTED_SNAPSHOT_FORMAT_VERSIONS,
            });
        }
        let epoch = expect_u64(
            take_field(&mut fields, "canonical_state_epoch")?,
            "canonical-state-epoch",
        )
        .map_err(codec_error)?;
        let state = expect_bytes(
            take_field(&mut fields, "canonical_state")?,
            "canonical-state",
        )
        .map_err(codec_error)?;
        let mut state = map_fields(
            decode_canonical_with_limits(&state, DecodeLimits::snapshot(maximum))
                .map_err(codec_error)?,
            "state-inspection",
        )?;
        let nested = expect_u64(
            take_field(&mut state, "canonical_state_epoch")?,
            "canonical-state-epoch",
        )
        .map_err(codec_error)?;
        if epoch != version || nested != version {
            return Err(invalid_snapshot(SnapshotInvariant::CanonicalCache));
        }
        let format_version = SNAPSHOT_FORMAT_VERSION;
        let admission_error = Snapshot::decode_canonical_with_max_bytes(bytes, maximum).err();
        let mut owned = try_vec_with_capacity(bytes.len(), "snapshot_inspection_bytes")?;
        owned.extend_from_slice(bytes);
        Ok(Self {
            bytes: owned,
            format_version,
            admission_error,
        })
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn format_version(&self) -> u16 {
        self.format_version
    }
    pub fn admission_error(&self) -> Option<&CollabError> {
        self.admission_error.as_ref()
    }
    pub fn admit(&self) -> Result<ValidatedSnapshot> {
        if let Some(error) = &self.admission_error {
            return Err(error.clone());
        }
        Snapshot::decode_canonical(&self.bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedSnapshot(Snapshot);

pub struct ValidatedSnapshotParts {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub version: Version,
    pub actor_clock: BTreeMap<(collab_types::ActorId, u64), ChangeId>,
    pub actor_dependencies: BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    pub texts: BTreeMap<TextId, TextEntry>,
    pub comments: BTreeMap<CommentId, CommentEntry>,
    pub quarantined: Vec<ChangeId>,
    pub component_kernel: kernel::ComponentKernelMetadata,
}

impl std::ops::Deref for ValidatedSnapshot {
    type Target = Snapshot;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ValidatedSnapshot {
    pub fn into_parts(self) -> ValidatedSnapshotParts {
        let snapshot = self.0;
        ValidatedSnapshotParts {
            document_id: snapshot.document_id,
            scope_id: snapshot.scope_id,
            version: snapshot.version,
            actor_clock: snapshot.actor_clock.into_inner(),
            actor_dependencies: snapshot.actor_dependencies.into_inner(),
            texts: snapshot.texts.into_inner(),
            comments: snapshot.comments.into_inner(),
            quarantined: snapshot.quarantined,
            component_kernel: snapshot.component_kernel.for_runtime(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct SnapshotMaterializedRefs<'a> {
    pub texts: &'a BTreeMap<TextId, TextEntry>,
    pub comments: &'a BTreeMap<CommentId, CommentEntry>,
}

/// Shared handles to a document's materialized component maps, consumed by
/// [`Snapshot::from_shared_parts`]. Each handle is an `Arc` clone of the live
/// map; the runtime keeps mutating its own handles copy-on-write, so the
/// snapshot observes exactly the content captured here.
pub struct SnapshotSharedComponents {
    pub texts: SharedMap<TextId, TextEntry>,
    pub comments: SharedMap<CommentId, CommentEntry>,
}

/// Single source of truth for the canonical state CBOR. Both the owned
/// `Snapshot` and the borrow-based hot path feed their parts through here, so the
/// two encodings are byte-identical by construction.
/// The canonical-state fields shared by every document: identity, causal
/// coverage, texts, comments and quarantine. The Block Kernel adds the epoch,
/// the pinned registry, component envelopes and the placement log.
fn base_state_fields(
    document_id: DocumentId,
    scope_id: ScopeId,
    version: &Version,
    materialized: SnapshotMaterializedRefs<'_>,
    quarantined: &[ChangeId],
) -> Result<BTreeMap<String, CborValue>> {
    let actor_max = version
        .actor_max
        .iter()
        .map(|(actor_id, sequence)| {
            CborValue::Array(vec![actor_id.to_cbor(), CborValue::Int(*sequence as i128)])
        })
        .collect();
    let heads = version.heads.iter().map(|id| id.to_cbor()).collect();
    let texts = materialized
        .texts
        .values()
        .map(|text| Ok(CborValue::Preencoded(text.canonical_fragment_cached()?)))
        .collect::<Result<Vec<_>>>()?;
    let comments = materialized
        .comments
        .values()
        .map(|value| Ok(CborValue::Preencoded(value.canonical_fragment()?)))
        .collect::<Result<Vec<_>>>()?;
    let quarantined = quarantined.iter().map(|id| id.to_cbor()).collect();
    Ok(BTreeMap::from([
        ("document_id".into(), document_id.to_cbor()),
        ("scope_id".into(), scope_id.to_cbor()),
        ("actor_max".into(), CborValue::Array(actor_max)),
        ("heads".into(), CborValue::Array(heads)),
        ("texts".into(), CborValue::Array(texts)),
        ("comments".into(), CborValue::Array(comments)),
        ("quarantined".into(), CborValue::Array(quarantined)),
    ]))
}

impl Snapshot {
    fn materialized_refs(&self) -> SnapshotMaterializedRefs<'_> {
        SnapshotMaterializedRefs {
            texts: &self.texts,
            comments: &self.comments,
        }
    }

    pub fn component_kernel(&self) -> &kernel::ComponentKernelMetadata {
        &self.component_kernel
    }

    pub fn component_state(&self) -> Result<kernel::ComponentState> {
        self.component_kernel.state_with_causal(
            self.scope_id,
            self.materialized_refs(),
            Some(&self.actor_clock),
            Some(&self.actor_dependencies),
        )
    }

    /// Materialization constructor. Admission remains `validate`/`decode_canonical`.
    pub fn with_component_kernel(mut self, metadata: kernel::ComponentKernelMetadata) -> Self {
        self.component_kernel = metadata;
        self.canonical_state_cache = CanonicalBytesCache::new();
        self.snapshot_blob_cache = CanonicalBytesCache::new();
        self.state_hash_cache = StateHashCache::new();
        self
    }

    pub fn from_parts(
        document_id: DocumentId,
        scope_id: ScopeId,
        graph: &ChangeGraph,
        materialized: SnapshotMaterializedRefs<'_>,
        component_kernel: kernel::ComponentKernelMetadata,
    ) -> Self {
        instrumentation::count(instrumentation::Counter::CausalStructureBuilds);
        Self {
            document_id,
            scope_id,
            version: graph.version(),
            actor_clock: graph.actor_clock_index().into(),
            actor_dependencies: graph
                .actor_clock_entries()
                .map(|(_, change_id)| {
                    (
                        change_id,
                        graph.direct_dependencies(change_id).copied().collect(),
                    )
                })
                .collect::<BTreeMap<_, _>>()
                .into(),
            texts: materialized.texts.clone().into(),
            comments: materialized.comments.clone().into(),
            quarantined: graph.canonical_quarantined().collect(),
            component_kernel,
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        }
    }

    pub fn canonical_state_bytes(&self) -> Result<Vec<u8>> {
        self.canonical_state_fragment()
            .map(|fragment| fragment.as_bytes().to_vec())
    }

    /// The cached canonical-state fragment as a shared handle. The wrapper
    /// encode splices it as the `canonical_state` byte-string payload without
    /// copying it into the tree; the public byte accessor copies once at the
    /// API boundary.
    fn canonical_state_fragment(&self) -> Result<Arc<CanonicalFragment>> {
        self.canonical_state_cache.get_or_try_init(|| {
            let cbor = self.component_kernel.encode_state_with_causal(
                base_state_fields(
                    self.document_id,
                    self.scope_id,
                    &self.version,
                    self.materialized_refs(),
                    &self.quarantined,
                )?,
                self.scope_id,
                self.materialized_refs(),
                Some(&self.actor_clock),
                Some(&self.actor_dependencies),
                false,
            )?;
            CanonicalFragment::encode_exact(&cbor)
                .map_err(|error| CollabError::Codec(error.to_string()))
        })
    }

    pub fn snapshot_blob_bytes(&self) -> Result<Vec<u8>> {
        self.snapshot_blob_fragment()
            .map(|fragment| fragment.as_bytes().to_vec())
    }

    /// The exact measure of this snapshot that the budgets of ADR-0022 decision 8.5 count: the
    /// bytes of the encoded blob, and the values that admission counts against the total-values
    /// limit of the decode profile (SPEC-002, ADR-0025). Admission decodes both the outer wrapper
    /// and the nested canonical state under that limit, so the measure is the larger of their
    /// exact `cbor_value_count` tallies.
    pub fn budget_measure(&self) -> Result<BudgetMeasure> {
        let blob = self.snapshot_blob_fragment()?;
        let bytes = blob.as_bytes().len();
        let state = self.canonical_state_fragment()?;
        let state_values = collab_codec::cbor_value_count(state.as_bytes()).map_err(codec_error)?;
        let wrapper_values =
            collab_codec::cbor_value_count(blob.as_bytes()).map_err(codec_error)?;
        Ok(BudgetMeasure {
            bytes,
            values: state_values.max(wrapper_values),
        })
    }

    /// The cached restorable snapshot blob as a shared handle: computing it
    /// on the snapshot held inside a revision cache primes every later clone
    /// without copying bytes; the public byte accessor copies once at the
    /// API boundary.
    pub fn snapshot_blob_fragment(&self) -> Result<Arc<CanonicalFragment>> {
        self.snapshot_blob_cache
            .get_or_try_init(|| self.assemble_snapshot_blob())
    }

    pub fn decode_canonical(bytes: &[u8]) -> Result<ValidatedSnapshot> {
        Self::decode_canonical_with_max_bytes(bytes, MAX_SNAPSHOT_BYTES_V1)
    }

    pub fn decode_canonical_with_max_bytes(
        bytes: &[u8],
        max_snapshot_bytes: usize,
    ) -> Result<ValidatedSnapshot> {
        let max_snapshot_bytes = max_snapshot_bytes.min(MAX_SNAPSHOT_BYTES_V1);
        if bytes.len() > max_snapshot_bytes {
            return Err(CollabError::limit_exceeded(
                LimitKind::SnapshotBytes,
                bytes.len(),
                max_snapshot_bytes,
            ));
        }
        let value = decode_canonical_with_limits(bytes, DecodeLimits::snapshot(max_snapshot_bytes))
            .map_err(codec_error)?;
        if let CborValue::Map(fields) = &value {
            let version = fields
                .iter()
                .find(|(key, _)| key == &CborValue::Text("snapshot_format_version".into()));
            if let Some((_, CborValue::Int(version))) = version {
                if let Ok(requested) = u64::try_from(*version) {
                    if !SUPPORTED_SNAPSHOT_FORMAT_VERSIONS.contains(&requested) {
                        return Err(CollabError::UnsupportedArtifactVersion {
                            artifact: ArtifactKind::SnapshotBlob,
                            requested,
                            supported: SUPPORTED_SNAPSHOT_FORMAT_VERSIONS,
                        });
                    }
                }
            }
        }
        let snapshot = Self::from_canonical_cbor(value)?;
        {
            // `from_snapshot_fields` proved the wrapper is exactly the
            // canonical encoding (codec-level canonical decode, ascending
            // actor-clock entries and dependency lists, fixed field set) and
            // that the nested state re-encodes byte-identically, so the input
            // bytes are the canonical blob bytes and prime the cache without
            // a second wrapper encode.
            let input = bytes.to_vec();
            snapshot
                .snapshot_blob_cache
                .get_or_try_init(|| Ok(CanonicalFragment::from_trusted_canonical_bytes(input)))?;
        }
        validate_snapshot(&snapshot, DependencyTopologyProof::EstablishedDuringDecode)?;
        Ok(ValidatedSnapshot(snapshot))
    }

    pub fn verify_canonical_bytes(
        bytes: &[u8],
        expected_hash: SnapshotBlobHash,
    ) -> Result<ValidatedSnapshot> {
        Self::verify_canonical_bytes_with_max_bytes(bytes, expected_hash, MAX_SNAPSHOT_BYTES_V1)
    }

    pub fn verify_canonical_bytes_with_max_bytes(
        bytes: &[u8],
        expected_hash: SnapshotBlobHash,
        max_snapshot_bytes: usize,
    ) -> Result<ValidatedSnapshot> {
        let max_snapshot_bytes = max_snapshot_bytes.min(MAX_SNAPSHOT_BYTES_V1);
        if bytes.len() > max_snapshot_bytes {
            return Err(CollabError::limit_exceeded(
                LimitKind::SnapshotBytes,
                bytes.len(),
                max_snapshot_bytes,
            ));
        }
        let decoded = Self::decode_canonical_with_max_bytes(bytes, max_snapshot_bytes)?;
        let actual_hash = snapshot_blob_hash_for_bytes(bytes)?;
        if actual_hash != expected_hash {
            return Err(CollabError::Structural(
                "snapshot blob hash does not match expected hash".into(),
            ));
        }
        Ok(decoded)
    }

    pub fn state_hash(&self) -> Result<KernelStateHash> {
        // Memoize the domain-separated SHA-256 over the cached canonical-state
        // fragment so repeated reads (`DocumentRuntime::state_hash`,
        // `RelayRoom::state_hash`, thin reads, and FFI reads) do not re-hash
        // the full canonical state.
        self.state_hash_cache
            .get_or_try_init(|| state_hash_for_bytes(self.canonical_state_fragment()?.as_bytes()))
    }

    pub fn view_hash(&self) -> Result<ViewHash> {
        view_hash_for_texts(&self.texts)
    }

    pub fn frontier_hash(&self) -> Result<FrontierHash> {
        frontier_hash_for_heads(self.version.heads.iter().copied())
    }

    pub fn snapshot_blob_hash(&self) -> Result<SnapshotBlobHash> {
        // Same full-buffer-copy elimination as `state_hash`, on the blob side.
        snapshot_blob_hash_for_bytes(self.snapshot_blob_fragment()?.as_bytes())
    }

    pub fn canonical_cbor(&self) -> Result<CborValue> {
        self.wrapper_cbor()
    }

    fn build_actor_clock_streams(&self) -> Vec<EncodedClockStream> {
        let empty: BTreeSet<ChangeId> = BTreeSet::new();
        let mut streams: Vec<EncodedClockStream> = Vec::new();
        let mut iter = self.actor_clock.iter().peekable();
        while let Some(&(&(actor_id, _), _)) = iter.peek() {
            let mut actor_entries: Vec<(u64, ChangeId)> = Vec::new();
            while let Some(&(&(next_actor, seq), &change_id)) = iter.peek() {
                if next_actor != actor_id {
                    break;
                }
                actor_entries.push((seq, change_id));
                iter.next();
            }

            let mut spans: Vec<(u64, Vec<u8>)> = Vec::new();
            let mut dep_overrides: Vec<EncodedClockOverride> = Vec::new();
            let mut cursor = 0usize;
            while cursor < actor_entries.len() {
                let start_seq = actor_entries[cursor].0;
                let mut end = cursor + 1;
                while end < actor_entries.len()
                    && actor_entries[end - 1].0.checked_add(1) == Some(actor_entries[end].0)
                {
                    end += 1;
                }
                let span_slice = &actor_entries[cursor..end];
                let mut change_ids = Vec::with_capacity(span_slice.len() * 32);
                for (idx, &(seq, change_id)) in span_slice.iter().enumerate() {
                    change_ids.extend_from_slice(change_id.as_bytes());
                    let prev_in_span = if idx == 0 {
                        None
                    } else {
                        Some(span_slice[idx - 1].1)
                    };
                    let deps = self.actor_dependencies.get(&change_id).unwrap_or(&empty);
                    match prev_in_span {
                        None => {
                            if !deps.is_empty() {
                                dep_overrides.push(EncodedClockOverride {
                                    seq,
                                    include_prev: false,
                                    extra_deps: deps.iter().copied().collect(),
                                });
                            }
                        }
                        Some(prev_id) => {
                            if deps.len() == 1 && deps.first() == Some(&prev_id) {
                                // Default single-predecessor dependency; omitted.
                            } else if deps.contains(&prev_id) {
                                let extra_deps =
                                    deps.iter().copied().filter(|&d| d != prev_id).collect();
                                dep_overrides.push(EncodedClockOverride {
                                    seq,
                                    include_prev: true,
                                    extra_deps,
                                });
                            } else {
                                dep_overrides.push(EncodedClockOverride {
                                    seq,
                                    include_prev: false,
                                    extra_deps: deps.iter().copied().collect(),
                                });
                            }
                        }
                    }
                }
                spans.push((start_seq, change_ids));
                cursor = end;
            }
            streams.push(EncodedClockStream {
                actor_id,
                spans,
                dep_overrides,
            });
        }
        streams
    }

    /// Builds the snapshot wrapper map using the same actor-grouped clock streams
    /// emitted by [`Self::assemble_snapshot_blob`].
    fn wrapper_cbor(&self) -> Result<CborValue> {
        let streams = self
            .build_actor_clock_streams()
            .into_iter()
            .map(|stream| {
                let spans = stream
                    .spans
                    .into_iter()
                    .map(|(start_seq, change_ids)| {
                        CborValue::Array(vec![
                            CborValue::Int(i128::from(start_seq)),
                            CborValue::Bytes(change_ids),
                        ])
                    })
                    .collect();
                let overrides = stream
                    .dep_overrides
                    .into_iter()
                    .map(|ov| {
                        CborValue::Array(vec![
                            CborValue::Int(i128::from(ov.seq)),
                            CborValue::Bool(ov.include_prev),
                            CborValue::Array(
                                ov.extra_deps.into_iter().map(|d| d.to_cbor()).collect(),
                            ),
                        ])
                    })
                    .collect();
                CborValue::Array(vec![
                    stream.actor_id.to_cbor(),
                    CborValue::Array(spans),
                    CborValue::Array(overrides),
                ])
            })
            .collect();
        canonical_map(vec![
            (
                CborValue::Text("snapshot_format_version".into()),
                CborValue::Int(SNAPSHOT_FORMAT_VERSION.into()),
            ),
            (
                CborValue::Text("canonical_state_epoch".into()),
                CborValue::Int(CANONICAL_STATE_EPOCH.into()),
            ),
            (
                CborValue::Text("canonical_state".into()),
                // `BytesShared` encodes byte-identically to
                // `Bytes(state_bytes)` while splicing the cached state
                // fragment, so the nested state is written exactly once, in
                // the final encode pass.
                CborValue::BytesShared(self.canonical_state_fragment()?),
            ),
            (
                CborValue::Text("actor_clock".into()),
                CborValue::Array(streams),
            ),
        ])
        .map_err(|error| CollabError::Codec(error.to_string()))
    }

    /// Directly assembles the canonical snapshot blob bytes from the
    /// cached canonical-state fragment and the actor-grouped clock streams
    /// (ADR-0025), without building a `CborValue` tree. Byte-identical to
    /// encoding [`Self::canonical_cbor`]: the wrapper map keys are written in
    /// canonical encoded-key order (ascending length for these four text keys)
    /// and every header uses the codec's shortest form.
    fn assemble_snapshot_blob(&self) -> Result<CanonicalFragment> {
        use collab_codec::{canonical_header_size, encode_canonical_header};
        let state = self.canonical_state_fragment()?;
        let state_bytes = state.as_bytes();
        let streams = self.build_actor_clock_streams();

        let mut stream_bytes = 0usize;
        for stream in &streams {
            stream_bytes += 1 // array(3) [actor_id, spans, dep_overrides]
                + 1 + 16 // actor_id bstr(16)
                + canonical_header_size(stream.spans.len() as u64);
            for (start_seq, change_ids) in &stream.spans {
                stream_bytes += 1 // array(2) [start_seq, change_ids]
                    + canonical_header_size(*start_seq)
                    + canonical_header_size(change_ids.len() as u64)
                    + change_ids.len();
            }
            stream_bytes += canonical_header_size(stream.dep_overrides.len() as u64);
            for ov in &stream.dep_overrides {
                stream_bytes += 1 // array(3) [seq, include_prev, extra_deps]
                    + canonical_header_size(ov.seq)
                    + 1 // bool
                    + canonical_header_size(ov.extra_deps.len() as u64)
                    + ov.extra_deps.len() * (2 + 32);
            }
        }
        let total = 1 // map(4) header
            + 1 + 11 // "actor_clock"
            + canonical_header_size(streams.len() as u64)
            + stream_bytes
            + 1 + 15 // "canonical_state"
            + canonical_header_size(state_bytes.len() as u64)
            + state_bytes.len()
            + 1 + 21 + 1 // "canonical_state_epoch": 4
            + 1 + 23 + 1; // "snapshot_format_version": 4

        let mut out = Vec::with_capacity(total);
        encode_canonical_header(5, 4, &mut out);
        encode_canonical_header(3, 11, &mut out);
        out.extend_from_slice(b"actor_clock");
        encode_canonical_header(4, streams.len() as u64, &mut out);
        for stream in &streams {
            encode_canonical_header(4, 3, &mut out);
            encode_canonical_header(2, 16, &mut out);
            out.extend_from_slice(stream.actor_id.as_bytes());
            encode_canonical_header(4, stream.spans.len() as u64, &mut out);
            for (start_seq, change_ids) in &stream.spans {
                encode_canonical_header(4, 2, &mut out);
                encode_canonical_header(0, *start_seq, &mut out);
                encode_canonical_header(2, change_ids.len() as u64, &mut out);
                out.extend_from_slice(change_ids);
            }
            encode_canonical_header(4, stream.dep_overrides.len() as u64, &mut out);
            for ov in &stream.dep_overrides {
                encode_canonical_header(4, 3, &mut out);
                encode_canonical_header(0, ov.seq, &mut out);
                out.push(if ov.include_prev { 0xf5 } else { 0xf4 });
                encode_canonical_header(4, ov.extra_deps.len() as u64, &mut out);
                for dep in &ov.extra_deps {
                    encode_canonical_header(2, 32, &mut out);
                    out.extend_from_slice(dep.as_bytes());
                }
            }
        }
        encode_canonical_header(3, 15, &mut out);
        out.extend_from_slice(b"canonical_state");
        encode_canonical_header(2, state_bytes.len() as u64, &mut out);
        out.extend_from_slice(state_bytes);
        encode_canonical_header(3, 21, &mut out);
        out.extend_from_slice(b"canonical_state_epoch");
        encode_canonical_header(0, u64::from(CANONICAL_STATE_EPOCH), &mut out);
        encode_canonical_header(3, 23, &mut out);
        out.extend_from_slice(b"snapshot_format_version");
        encode_canonical_header(0, u64::from(SNAPSHOT_FORMAT_VERSION), &mut out);
        debug_assert_eq!(out.len(), total);
        Ok(CanonicalFragment::from_trusted_canonical_bytes(out))
    }

    /// `from_parts` sharing the caller's component maps, actor-clock index,
    /// and dependency-edge map instead of deep-cloning borrowed state, so a
    /// cold snapshot construction is a handle exchange rather than an
    /// O(document) copy. The caller must guarantee the shared actor clock and
    /// dependency map equal what `from_parts` would rebuild from `graph`;
    /// `DocumentRuntime` proves this with exact coverage-length checks and
    /// falls back to the rebuilding constructor on any mismatch. Output bytes
    /// and hashes are identical to `from_parts` for equal content.
    pub fn from_shared_parts(
        document_id: DocumentId,
        scope_id: ScopeId,
        graph: &ChangeGraph,
        components: SnapshotSharedComponents,
        actor_clock: Arc<BTreeMap<(collab_types::ActorId, u64), ChangeId>>,
        actor_dependencies: Arc<BTreeMap<ChangeId, BTreeSet<ChangeId>>>,
        component_kernel: kernel::ComponentKernelMetadata,
    ) -> Self {
        instrumentation::count(instrumentation::Counter::CausalStructureBuilds);
        Self {
            document_id,
            scope_id,
            version: graph.version(),
            actor_clock: actor_clock.into(),
            actor_dependencies: actor_dependencies.into(),
            texts: components.texts,
            comments: components.comments,
            quarantined: graph.canonical_quarantined().collect(),
            component_kernel,
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        }
    }

    pub fn format_version(&self) -> u16 {
        SNAPSHOT_FORMAT_VERSION
    }

    pub fn canonical_state_epoch(&self) -> u16 {
        CANONICAL_STATE_EPOCH
    }

    pub fn document_id(&self) -> DocumentId {
        self.document_id
    }

    pub fn scope_id(&self) -> ScopeId {
        self.scope_id
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn actor_clock(&self) -> &BTreeMap<(collab_types::ActorId, u64), ChangeId> {
        &self.actor_clock
    }

    pub fn texts(&self) -> &BTreeMap<TextId, TextEntry> {
        &self.texts
    }

    pub fn comments(&self) -> &BTreeMap<CommentId, CommentEntry> {
        &self.comments
    }

    pub fn quarantined(&self) -> &[ChangeId] {
        &self.quarantined
    }

    /// The canonical document scope-policy state (ADR-0027).
    pub fn scope_policy(&self) -> &ScopePolicyState {
        self.component_kernel.scope_policy()
    }

    pub fn validate(mut self) -> Result<ValidatedSnapshot> {
        instrumentation::count(instrumentation::Counter::FullSnapshotValidations);
        validate_snapshot(&self, DependencyTopologyProof::RequiresValidation)?;
        // A kernel assembled from raw records holds no reduction yet: the validated snapshot does.
        self.component_kernel
            .install_placement(&self.actor_clock, &self.actor_dependencies)?;
        Ok(ValidatedSnapshot(self))
    }

    fn from_canonical_cbor(value: CborValue) -> Result<Self> {
        Self::from_snapshot_fields(map_fields(value, "snapshot")?)
    }

    fn from_snapshot_fields(mut fields: BTreeMap<String, CborValue>) -> Result<Self> {
        let format_version = expect_u64(
            take_field(&mut fields, "snapshot_format_version")?,
            "snapshot-format-version",
        )
        .map_err(codec_error)?;
        if format_version != u64::from(SNAPSHOT_FORMAT_VERSION) {
            return Err(CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::SnapshotBlob,
                requested: format_version,
                supported: SUPPORTED_SNAPSHOT_FORMAT_VERSIONS,
            });
        }
        let wrapper_epoch = expect_u64(
            take_field(&mut fields, "canonical_state_epoch")?,
            "canonical-state-epoch",
        )
        .map_err(codec_error)?;
        if wrapper_epoch != format_version {
            return Err(invalid_snapshot(SnapshotInvariant::CanonicalCache));
        }
        let state_bytes = expect_bytes(
            take_field(&mut fields, "canonical_state")?,
            "canonical-state",
        )
        .map_err(codec_error)?;
        let raw_actor_clock =
            expect_array_field(take_field(&mut fields, "actor_clock")?, "actor-clock")?;
        let (actor_clock_entries, actor_dependencies, decoded_dependency_topology) =
            decode_actor_clock_streams(raw_actor_clock)?;
        if !fields.is_empty() {
            return Err(CollabError::Structural(
                "snapshot contains unknown fields".into(),
            ));
        }
        let state_value = decode_canonical_with_limits(
            state_bytes.as_slice(),
            DecodeLimits::snapshot(MAX_SNAPSHOT_BYTES_V1),
        )
        .map_err(codec_error)?;
        let mut state = map_fields(state_value, "canonical-state")?;
        let nested_epoch = expect_u64(
            take_field(&mut state, "canonical_state_epoch")?,
            "canonical-state-epoch",
        )
        .map_err(codec_error)?;
        if nested_epoch != wrapper_epoch {
            return Err(CollabError::Structural(
                "snapshot wrapper and nested canonical-state epochs differ".into(),
            ));
        }
        let mut component_kernel = kernel::ComponentKernelMetadata::decode_state(&mut state)?;
        let document_id =
            DocumentId::from_cbor_as(take_field(&mut state, "document_id")?, "document-id")?;
        let scope_id = ScopeId::from_cbor_as(take_field(&mut state, "scope_id")?, "scope-id")?;
        let mut actor_max = BTreeMap::new();
        for entry in expect_array_field(take_field(&mut state, "actor_max")?, "actor-max")? {
            let (actor_id, sequence) = actor_max_entry_from_cbor(entry)?;
            if actor_max.insert(actor_id, sequence).is_some() {
                return Err(CollabError::Structural(
                    "snapshot contains duplicate actor maxima".into(),
                ));
            }
        }
        let mut heads = BTreeSet::new();
        for item in expect_array_field(take_field(&mut state, "heads")?, "heads")? {
            if !heads.insert(ChangeId::from_cbor(item)?) {
                return Err(CollabError::Structural(
                    "snapshot contains duplicate heads".into(),
                ));
            }
        }
        let mut texts = BTreeMap::new();
        for item in expect_array_field(take_field(&mut state, "texts")?, "texts")? {
            let text = ProductionTextState::from_canonical_cbor(item)?;
            if texts.insert(text.text_id(), Arc::new(text)).is_some() {
                return Err(CollabError::Structural(
                    "snapshot contains duplicate text ids".into(),
                ));
            }
        }
        let mut comments = BTreeMap::new();
        for item in expect_array_field(take_field(&mut state, "comments")?, "comments")? {
            let thread = comment_thread_from_cbor(item)?;
            if comments
                .insert(thread.comment_id(), Arc::new(thread))
                .is_some()
            {
                return Err(CollabError::Structural(
                    "snapshot contains duplicate comment ids".into(),
                ));
            }
        }
        let quarantined =
            expect_array_field(take_field(&mut state, "quarantined")?, "quarantined")?
                .into_iter()
                .map(ChangeId::from_cbor)
                .collect::<Result<Vec<_>>>()?;
        let mut quarantined_seen = BTreeSet::new();
        for id in &quarantined {
            if !quarantined_seen.insert(*id) {
                return Err(CollabError::Structural(
                    "snapshot contains duplicate quarantined changes".into(),
                ));
            }
        }
        if !state.is_empty() {
            return Err(CollabError::Structural(
                "snapshot contains unknown fields".into(),
            ));
        }
        let version = Version { actor_max, heads };
        // Exact canonical-byte gate: the nested canonical-state byte string
        // must re-encode byte-identically from the decoded semantic state.
        // Every ordering freedom inside the nested state (texts, components,
        // heads, actor maxima, register rows and candidates, quarantined
        // identities) is proven by this comparison; the verified fragment
        // then primes the canonical-state cache so later state hashing never
        // re-encodes what was just proven.
        let materialized = SnapshotMaterializedRefs {
            texts: &texts,
            comments: &comments,
        };
        let base_state =
            base_state_fields(document_id, scope_id, &version, materialized, &quarantined)?;
        // Strictly ascending unique keys: `from_iter` bulk-builds from the
        // pre-sorted vector instead of one tree insert per entry. Dataset
        // candidates resolve against the contiguous vector first so the
        // common canonical actor-stream order does not pay one tree traversal
        // per candidate.
        let actor_clock = BTreeMap::from_iter(actor_clock_entries.iter().copied());
        // The register checks of the component kernel read the actor clock and the dependency
        // sets, so they run after the wrapper has validated them (below), and a malformed clock
        // reports the wrapper class instead of a register class.
        // A dependency cycle is the wrapper's ActorClock whether or not the placement log is
        // empty (planner ruling 6, RM4.6 P2). It is raised before the placement reduction, which
        // reads the causal relation; an empty log reduces nothing, and the topology validation
        // below reports the same class for it.
        if !component_kernel.explicit_placement_log().is_empty()
            && kernel::dependency_cycle_exists(&actor_dependencies)
        {
            return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
        }
        let (canonical, reduction) = component_kernel.encode_state_admitting(
            base_state,
            scope_id,
            materialized,
            Some(&actor_clock),
            Some(&actor_dependencies),
            true,
            true,
        )?;
        // Actor sequences start at 1. This clock rule follows the nested-state encoding, which keeps
        // the placement class of a zero-sequence placed snapshot, and precedes the provenance check
        // (RM4.4 run 8, R5c). HEAD a5718f6 measured these classes without provenance.
        if actor_clock_entries
            .iter()
            .any(|((_, sequence), _)| *sequence == 0)
        {
            return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
        }
        // Rule R-i: every introduced-by member is covered by the accepted actor clock.
        let uncovered_provenance = component_kernel.registry().entries().any(|entry| {
            entry
                .introduced_by()
                .iter()
                .any(|member| !actor_clock.contains_key(&(member.actor_id, member.actor_sequence)))
        });
        // The same coverage for the creator of every root text (ADR-0022 decision 2.3, RT1): the
        // operation 36 is part of the accepted history that the clock records.
        let uncovered_root_creator = component_kernel.root_texts().any(|(_, created_by)| {
            !actor_clock.contains_key(&(created_by.actor_id, created_by.actor_sequence))
        });
        // ADR-0027 SP4: every scope-policy operation 132 entry must be covered by the actor clock.
        let uncovered_scope_policy = component_kernel.scope_policy().entries.iter().any(|entry| {
            !actor_clock.contains_key(&(
                entry.operation_id.actor_id,
                entry.operation_id.actor_sequence,
            ))
        });
        if uncovered_provenance || uncovered_root_creator || uncovered_scope_policy {
            return Err(invalid_snapshot(SnapshotInvariant::OperationIdentity));
        }
        let reencoded_state = CanonicalFragment::encode(&canonical).map_err(codec_error)?;
        if reencoded_state.as_bytes() != state_bytes.as_slice() {
            return Err(invalid_snapshot(SnapshotInvariant::CanonicalCache));
        }
        let canonical_state_cache = CanonicalBytesCache::new();
        canonical_state_cache.get_or_try_init(|| Ok(reencoded_state))?;
        // Candidate-source coverage and nested canonical bytes have already
        // been admitted at this point. Preserve the public validation order
        // for the remaining v2 prefix while resolving the flat dependency
        // topology directly from the decoded actor stream.
        validate_decoded_dependency_topology(
            &actor_clock_entries,
            &decoded_dependency_topology,
            &version,
            &quarantined,
        )?;
        // The wrapper actor clock is valid now: every candidate of every register is covered by
        // it, and the candidates of one register are pairwise concurrent (ADR-0022 rule R1).
        component_kernel.check_registers_against_clock(
            &actor_clock,
            &actor_dependencies,
            &texts,
            &comments,
        )?;
        // The admission built the placement reduction from the log (a linear extension of the
        // snapshot's causality), so the validated snapshot holds it without a second build.
        if let Some(reduction) = reduction {
            component_kernel.install_reduction(reduction);
        }
        Ok(Self {
            document_id,
            scope_id,
            version,
            actor_clock: actor_clock.into(),
            actor_dependencies: actor_dependencies.into(),
            texts: texts.into(),
            comments: comments.into(),
            quarantined,
            component_kernel,
            canonical_state_cache,
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        })
    }
}

struct EncodedClockOverride {
    seq: u64,
    include_prev: bool,
    extra_deps: Vec<ChangeId>,
}

struct EncodedClockStream {
    actor_id: collab_types::ActorId,
    spans: Vec<(u64, Vec<u8>)>,
    dep_overrides: Vec<EncodedClockOverride>,
}

type DecodedActorClock = (
    Vec<((collab_types::ActorId, u64), ChangeId)>,
    BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    DecodedDependencyTopology,
);

fn decode_actor_clock_streams(raw_streams: Vec<CborValue>) -> Result<DecodedActorClock> {
    let mut actor_clock_entries: Vec<((collab_types::ActorId, u64), ChangeId)> = Vec::new();
    let mut actor_dependencies: BTreeMap<ChangeId, BTreeSet<ChangeId>> = BTreeMap::new();
    let mut decoded_remaining: Vec<u32> = Vec::new();
    let mut decoded_dependencies: Vec<ChangeId> = Vec::new();
    let mut seen_clock_keys: BTreeSet<(collab_types::ActorId, u64)> = BTreeSet::new();

    let mut canonical_order = true;
    let mut prev_stream_actor: Option<collab_types::ActorId> = None;

    for raw_stream in raw_streams {
        let [raw_actor, raw_spans, raw_overrides] =
            expect_fixed_array(raw_stream, "actor-clock-stream")?;
        let actor_id = collab_types::ActorId::from_cbor_as(raw_actor, "actor-id")?;
        if prev_stream_actor.is_some_and(|prev| prev >= actor_id) {
            canonical_order = false;
        }
        prev_stream_actor = Some(actor_id);

        let span_items = expect_array_field(raw_spans, "actor-clock-spans")?;
        if span_items.is_empty() {
            return Err(CollabError::Structural(
                "actor-clock stream spans must not be empty".into(),
            ));
        }

        let mut stream_ordered: Vec<(u64, ChangeId, Option<ChangeId>)> = Vec::new();
        let mut stream_lookup: BTreeMap<u64, Option<ChangeId>> = BTreeMap::new();
        let mut prev_span_bounds: Option<(u64, u64)> = None;

        for raw_span in span_items {
            let [raw_start_seq, raw_change_ids] = expect_fixed_array(raw_span, "actor-clock-span")?;
            let start_seq = expect_u64(raw_start_seq, "actor-sequence").map_err(codec_error)?;
            let bytes =
                expect_bytes(raw_change_ids, "actor-clock-change-ids").map_err(codec_error)?;
            if bytes.is_empty() || bytes.len() % 32 != 0 {
                return Err(CollabError::Structural(
                    "actor-clock span change_ids must be a non-empty multiple of 32 bytes".into(),
                ));
            }
            let span_len = bytes.len() / 32;
            let count_u64 = span_len as u64;
            let end_seq = start_seq.checked_add(count_u64 - 1).ok_or_else(|| {
                CollabError::Structural("actor-clock span sequence overflow".into())
            })?;
            if let Some((prev_start, prev_end)) = prev_span_bounds {
                if start_seq < prev_start || prev_end.checked_add(1) == Some(start_seq) {
                    canonical_order = false;
                }
            }
            prev_span_bounds = Some((start_seq, end_seq));

            stream_ordered.try_reserve(span_len).map_err(|_| {
                allocation_failed(
                    "snapshot_actor_clock_stream",
                    stream_ordered.len().saturating_add(span_len),
                )
            })?;
            let mut prev_in_span: Option<ChangeId> = None;
            for idx in 0..span_len {
                let seq = start_seq + idx as u64;
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes[idx * 32..(idx + 1) * 32]);
                let change_id = ChangeId::from_bytes(arr);
                if !seen_clock_keys.insert((actor_id, seq))
                    || actor_dependencies.contains_key(&change_id)
                {
                    return Err(CollabError::Structural(
                        "snapshot contains duplicate actor-clock identities".into(),
                    ));
                }
                actor_dependencies.insert(change_id, BTreeSet::new());
                stream_lookup.insert(seq, prev_in_span);
                stream_ordered.push((seq, change_id, prev_in_span));
                prev_in_span = Some(change_id);
            }
        }

        let override_items = expect_array_field(raw_overrides, "actor-clock-dep-overrides")?;
        let mut overrides_by_seq: BTreeMap<u64, (bool, BTreeSet<ChangeId>)> = BTreeMap::new();
        let mut prev_override_seq: Option<u64> = None;
        for raw_ov in override_items {
            let [raw_seq, raw_include_prev, raw_extra_deps] =
                expect_fixed_array(raw_ov, "actor-clock-dep-override")?;
            let seq = expect_u64(raw_seq, "actor-sequence").map_err(codec_error)?;
            let include_prev = match raw_include_prev {
                CborValue::Bool(flag) => flag,
                _ => {
                    return Err(CollabError::Codec(
                        "invalid CBOR shape: include-prev".into(),
                    ))
                }
            };
            let raw_extras = expect_array_field(raw_extra_deps, "dependencies")?;
            let total_deps = raw_extras.len().saturating_add(usize::from(include_prev));
            if total_deps > collab_types::MAX_DIRECT_DEPENDENCIES_V1 {
                return Err(CollabError::limit_exceeded(
                    LimitKind::DirectDependencies,
                    total_deps,
                    collab_types::MAX_DIRECT_DEPENDENCIES_V1,
                ));
            }
            if prev_override_seq == Some(seq) || overrides_by_seq.contains_key(&seq) {
                return Err(CollabError::Structural(
                    "duplicate actor-clock dependency override sequence".into(),
                ));
            }
            if prev_override_seq.is_some_and(|prev| prev > seq) {
                canonical_order = false;
            }
            prev_override_seq = Some(seq);

            let mut extra_set = BTreeSet::new();
            let mut prev_dep: Option<ChangeId> = None;
            for item in raw_extras {
                let dep = ChangeId::from_cbor(item)?;
                if !extra_set.insert(dep) {
                    return Err(CollabError::Structural(
                        "snapshot contains duplicate direct dependencies".into(),
                    ));
                }
                if prev_dep.is_some_and(|prev| prev > dep) {
                    canonical_order = false;
                }
                prev_dep = Some(dep);
            }

            let prev_in_span = *stream_lookup.get(&seq).ok_or_else(|| {
                CollabError::Structural(
                    "actor-clock dependency override sequence outside stream spans".into(),
                )
            })?;
            match prev_in_span {
                None => {
                    if include_prev || extra_set.is_empty() {
                        canonical_order = false;
                    }
                }
                Some(prev_id) => {
                    if extra_set.contains(&prev_id) {
                        if include_prev {
                            return Err(CollabError::Structural(
                                "snapshot contains duplicate direct dependencies".into(),
                            ));
                        }
                        canonical_order = false;
                    } else if include_prev && extra_set.is_empty() {
                        canonical_order = false;
                    }
                }
            }
            overrides_by_seq.insert(seq, (include_prev, extra_set));
        }

        actor_clock_entries
            .try_reserve(stream_ordered.len())
            .map_err(|_| {
                allocation_failed(
                    "snapshot_actor_clock_entries",
                    actor_clock_entries
                        .len()
                        .saturating_add(stream_ordered.len()),
                )
            })?;
        decoded_remaining
            .try_reserve(stream_ordered.len())
            .map_err(|_| {
                allocation_failed(
                    "snapshot_dependency_counts",
                    decoded_remaining.len().saturating_add(stream_ordered.len()),
                )
            })?;
        for (seq, change_id, prev_in_span) in stream_ordered {
            let dependencies = match overrides_by_seq.remove(&seq) {
                Some((include_prev, mut extras)) => {
                    if include_prev {
                        if let Some(prev_id) = prev_in_span {
                            extras.insert(prev_id);
                        }
                    }
                    extras
                }
                None => prev_in_span.into_iter().collect(),
            };
            decoded_remaining.push(
                u32::try_from(dependencies.len())
                    .map_err(|_| invalid_snapshot(SnapshotInvariant::ActorClock))?,
            );
            decoded_dependencies
                .try_reserve(dependencies.len())
                .map_err(|_| {
                    allocation_failed(
                        "snapshot_dependency_edges",
                        decoded_dependencies
                            .len()
                            .saturating_add(dependencies.len()),
                    )
                })?;
            decoded_dependencies.extend(dependencies.iter().copied());
            actor_dependencies.insert(change_id, dependencies);
            actor_clock_entries.push(((actor_id, seq), change_id));
        }
    }

    if actor_dependencies.len() != actor_clock_entries.len() {
        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
    }
    if !canonical_order {
        return Err(invalid_snapshot(SnapshotInvariant::CanonicalCache));
    }
    Ok((
        actor_clock_entries,
        actor_dependencies,
        DecodedDependencyTopology {
            remaining: decoded_remaining,
            dependencies: decoded_dependencies,
        },
    ))
}

pub fn state_hash_for_bytes(bytes: &[u8]) -> Result<KernelStateHash> {
    Ok(KernelStateHash::from_bytes(hash_domain(
        KERNEL_STATE_DOMAIN,
        bytes,
    )))
}

pub fn snapshot_blob_hash_for_bytes(bytes: &[u8]) -> Result<SnapshotBlobHash> {
    Ok(SnapshotBlobHash::from_bytes(hash_domain(
        SNAPSHOT_BLOB_DOMAIN,
        bytes,
    )))
}

pub fn view_hash_for_texts(texts: &BTreeMap<TextId, TextEntry>) -> Result<ViewHash> {
    let view = texts
        .iter()
        .map(|(text_id, text)| {
            CborValue::Array(vec![
                text_id.to_cbor(),
                CborValue::Text(text.visible_text()),
            ])
        })
        .collect();
    let bytes =
        encode(&CborValue::Array(view)).map_err(|error| CollabError::Codec(error.to_string()))?;
    Ok(ViewHash::from_bytes(hash_domain(VIEW_DOMAIN, &bytes)))
}

pub fn frontier_hash_for_heads(heads: impl IntoIterator<Item = ChangeId>) -> Result<FrontierHash> {
    let mut heads: Vec<ChangeId> = heads.into_iter().collect();
    heads.sort();
    heads.dedup();
    let bytes = encode(&CborValue::Array(
        heads.iter().map(|id| id.to_cbor()).collect(),
    ))
    .map_err(|error| CollabError::Codec(error.to_string()))?;
    Ok(FrontierHash::from_bytes(hash_domain(
        FRONTIER_DOMAIN,
        &bytes,
    )))
}

fn hash_domain(domain: &[u8], bytes: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(domain);
    hash.update([0]);
    hash.update(bytes);
    let digest = hash.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn actor_max_entry_from_cbor(value: CborValue) -> Result<(collab_types::ActorId, u64)> {
    let [actor, sequence] = expect_fixed_array(value, "actor-max-entry")?;
    let actor_id = collab_types::ActorId::from_cbor(actor)?;
    let sequence = expect_u64(sequence, "actor-sequence").map_err(codec_error)?;
    Ok((actor_id, sequence))
}
fn comment_thread_from_cbor(value: CborValue) -> Result<CommentThread> {
    let [comment, range, raw_status, raw_messages, quoted, metadata] =
        expect_fixed_array(value, "comment-thread")?;
    let status = match raw_status {
        CborValue::Array(items) if !items.is_empty() => items
            .into_iter()
            .map(|item| {
                let [operation_id, status] = expect_fixed_array(item, "comment-status-candidate")?;
                Ok((
                    collab_types::identifier_cbor::operation_id_from_cbor(operation_id)?,
                    comment_status_from_u64(
                        expect_u64(status, "comment-status").map_err(codec_error)?,
                    )?,
                ))
            })
            .collect::<Result<Vec<_>>>()?,
        _ => {
            return Err(CollabError::Structural(
                "comment thread status must hold at least one candidate".into(),
            ));
        }
    };
    let messages = match raw_messages {
        CborValue::Array(items) if !items.is_empty() => items
            .into_iter()
            .map(|item| {
                let [operation_id, message] = expect_fixed_array(item, "comment-thread-message")?;
                Ok((
                    collab_types::identifier_cbor::operation_id_from_cbor(operation_id)?,
                    comment_message_from_cbor(message)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?,
        _ => {
            return Err(CollabError::Structural(
                "comment thread messages must be non-empty".into(),
            ));
        }
    };
    let comment_id = CommentId::from_cbor_as(comment, "comment-id")?;
    // ADR-0024 rule K7: the comment identity is derived from the operation 80 that wrote one of
    // the thread's messages (ADR-0022 decision 2.1). That operation is the creating operation.
    let mut creating = None;
    for (operation_id, _) in &messages {
        if collab_history::comment_id_for_create(*operation_id)? == comment_id {
            creating = Some(*operation_id);
            break;
        }
    }
    let creating = creating.ok_or_else(|| invalid_snapshot(SnapshotInvariant::ComponentKey))?;
    CommentThread::new(
        comment_id,
        creating,
        text_range_from_cbor(range)?,
        status,
        messages,
        match quoted {
            CborValue::Null => None,
            value => Some(expect_text(value, "quoted-context").map_err(codec_error)?),
        },
        metadata_value_from_cbor(metadata)?,
    )
}

fn comment_message_from_cbor(value: CborValue) -> Result<CommentMessage> {
    let [author, raw_body] = expect_fixed_array(value, "comment-message")?;
    let body = expect_text(raw_body, "comment-body").map_err(codec_error)?;
    if body.is_empty() {
        return Err(CollabError::InvalidRange);
    }
    Ok(CommentMessage {
        author: metadata_value_from_cbor(author)?,
        body,
    })
}

fn text_range_from_cbor(value: CborValue) -> Result<TextRange> {
    let [start, end] = expect_fixed_array(value, "text-range")?;
    Ok(TextRange {
        start: text_anchor_from_cbor(start)?,
        end: text_anchor_from_cbor(end)?,
    })
}

fn metadata_value_from_cbor(value: CborValue) -> Result<MetadataValue> {
    match value {
        CborValue::Bytes(bytes) => Ok(MetadataValue::Bytes(bytes)),
        CborValue::Text(text) => Ok(MetadataValue::Text(text)),
        _ => Err(CollabError::Structural(
            "metadata value must be text or bytes".into(),
        )),
    }
}

fn comment_status_from_u64(value: u64) -> Result<CommentStatus> {
    match value {
        0 => Ok(CommentStatus::Open),
        1 => Ok(CommentStatus::Resolved),
        _ => Err(CollabError::Structural("invalid comment status".into())),
    }
}

fn map_fields(value: CborValue, shape: &'static str) -> Result<BTreeMap<String, CborValue>> {
    let CborValue::Map(items) = value else {
        return Err(CollabError::Codec(format!("invalid CBOR shape: {shape}")));
    };
    let mut out = BTreeMap::new();
    for (key, value) in items {
        let key = expect_text(key, shape).map_err(codec_error)?;
        if out.insert(key, value).is_some() {
            return Err(CollabError::Codec("duplicate map field".into()));
        }
    }
    Ok(out)
}

fn take_field(fields: &mut BTreeMap<String, CborValue>, key: &str) -> Result<CborValue> {
    fields
        .remove(key)
        .ok_or_else(|| CollabError::Structural(format!("missing field {key}")))
}

fn expect_array_field(value: CborValue, shape: &'static str) -> Result<Vec<CborValue>> {
    match value {
        CborValue::Array(items) => Ok(items),
        _ => Err(CollabError::Codec(format!("invalid CBOR shape: {shape}"))),
    }
}

fn expect_fixed_array<const N: usize>(
    value: CborValue,
    shape: &'static str,
) -> Result<[CborValue; N]> {
    match value {
        CborValue::Array(items) if items.len() == N => match items.try_into() {
            Ok(items) => Ok(items),
            Err(_) => unreachable!("array length was checked above"),
        },
        _ => Err(CollabError::Codec(format!("invalid CBOR shape: {shape}"))),
    }
}

fn codec_error(error: collab_codec::CodecError) -> CollabError {
    error.into()
}

/// Decodes a block reference at the SL site. HEAD SL reports an empty array as
/// `Structural`, where the shared codec reports a shape error; every other input
/// takes the shared rules. Test builds only: the identifier outcome table uses it.
#[cfg(test)]
fn block_ref_from_cbor(value: CborValue) -> Result<collab_types::BlockRef> {
    if matches!(&value, CborValue::Array(items) if items.is_empty()) {
        return Err(CollabError::Structural("invalid block ref".into()));
    }
    identifier_cbor::block_ref_from_cbor(value)
}

/// Decodes an atom reference at the SL site. The empty-array class is the HEAD
/// SL class (`Structural`), and every other input takes the shared rules.
fn atom_ref_from_cbor(value: CborValue) -> Result<AtomRef> {
    if matches!(&value, CborValue::Array(items) if items.is_empty()) {
        return Err(CollabError::Structural("invalid atom-ref".into()));
    }
    identifier_cbor::atom_ref_from_cbor(value)
}

/// Decodes a text anchor at the SL site in HEAD order: text identity, left and
/// right references through the SL atom-ref rule above, then the association.
fn text_anchor_from_cbor(value: CborValue) -> Result<TextAnchor> {
    let [text, left, right, association] = expect_fixed_array(value, "text-anchor")?;
    Ok(TextAnchor {
        text_id: TextId::from_cbor(text)?,
        left: atom_ref_from_cbor(left)?,
        right: atom_ref_from_cbor(right)?,
        association: identifier_cbor::anchor_association_from_u64(
            expect_u64(association, "anchor-association").map_err(codec_error)?,
        )?,
    })
}

fn allocation_failed(resource: &'static str, requested: usize) -> CollabError {
    CollabError::AllocationFailed {
        resource,
        requested: u64::try_from(requested).unwrap_or(u64::MAX),
    }
}

fn try_vec_with_capacity<T>(capacity: usize, resource: &'static str) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|_| allocation_failed(resource, capacity))?;
    Ok(values)
}

fn invalid_snapshot(invariant: SnapshotInvariant) -> CollabError {
    CollabError::InvalidSnapshot { invariant }
}

#[derive(Clone, Copy)]
enum DependencyTopologyProof {
    RequiresValidation,
    EstablishedDuringDecode,
}

fn validate_snapshot(
    snapshot: &Snapshot,
    dependency_topology_proof: DependencyTopologyProof,
) -> Result<()> {
    // ADR-0024 rule K7: the comment identity is derived from the operation 80 that created the
    // thread, which is one of its messages (ADR-0022 decision 2.1). It is checked first, as the
    // decoder checks it while it decodes the thread, so both admission paths report the same class
    // when a snapshot has several faults.
    for comment in snapshot.comments.values() {
        if collab_history::comment_id_for_create(comment.creating_operation())?
            != comment.comment_id()
        {
            return Err(invalid_snapshot(SnapshotInvariant::ComponentKey));
        }
    }
    match dependency_topology_proof {
        DependencyTopologyProof::RequiresValidation => {
            // A dependency cycle is the wrapper's ActorClock before any kernel reduction (planner
            // ruling 6, RM4.6 P2), whether or not the placement log is empty.
            if kernel::dependency_cycle_exists(&snapshot.actor_dependencies) {
                return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
            }
            // The placement reduction is built again from the log, and a maintained one must
            // equal it.
            snapshot.component_kernel.validated_state_with_causal(
                snapshot.scope_id,
                snapshot.materialized_refs(),
                Some(&snapshot.actor_clock),
                Some(&snapshot.actor_dependencies),
            )?;
        }
        // The decode built the reduction and admitted the placement states already.
        DependencyTopologyProof::EstablishedDuringDecode => {
            snapshot.component_kernel.state_with_causal(
                snapshot.scope_id,
                snapshot.materialized_refs(),
                Some(&snapshot.actor_clock),
                Some(&snapshot.actor_dependencies),
            )?;
        }
    }

    match dependency_topology_proof {
        DependencyTopologyProof::RequiresValidation => {
            // The frontier budget is enforced before ANY head resolution.
            // `validate_actor_clock_matches_version` ends with its own
            // head-membership scan, which is O(heads x entries), so the
            // previous order - that call first, budget second - let an
            // attacker-chosen head count drive that scan against the whole
            // decode budget. The decoded-topology path enforces the budget in
            // the same leading position, so both validators answer
            // LimitExceeded for an over-budget frontier regardless of whatever
            // else is wrong with the snapshot.
            if snapshot.version.heads.len() > MAX_FRONTIER_HEADS_V1 {
                return Err(CollabError::limit_exceeded(
                    LimitKind::FrontierHeads,
                    snapshot.version.heads.len(),
                    MAX_FRONTIER_HEADS_V1,
                ));
            }
            validate_actor_clock_matches_version(&snapshot.version, &snapshot.actor_clock)?;
            if !snapshot.actor_clock.is_empty() && snapshot.version.heads.is_empty() {
                return Err(invalid_snapshot(SnapshotInvariant::Frontier));
            }
            // Sized by attacker-controlled input and the root that sizes every
            // workspace in `validate_dependency_graph`, so it reserves
            // fallibly per SPEC-002's recoverable-allocation rule.
            let mut ids: Vec<ChangeId> =
                try_vec_with_capacity(snapshot.actor_clock.len(), "snapshot_accepted_ids")?;
            ids.extend(snapshot.actor_clock.values().copied());
            ids.sort_unstable();
            if ids.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(invalid_snapshot(SnapshotInvariant::ChangeIdentityReuse));
            }
            for head in &snapshot.version.heads {
                let Some(((actor_id, sequence), _)) = snapshot
                    .actor_clock
                    .iter()
                    .find(|(_, change_id)| *change_id == head)
                else {
                    return Err(invalid_snapshot(SnapshotInvariant::Frontier));
                };
                if snapshot.version.actor_max.get(actor_id) != Some(sequence) {
                    return Err(invalid_snapshot(SnapshotInvariant::Frontier));
                }
            }
            if snapshot
                .quarantined
                .iter()
                .any(|change_id| ids.binary_search(change_id).is_ok())
            {
                return Err(invalid_snapshot(SnapshotInvariant::QuarantineOverlap));
            }
            validate_dependency_graph(snapshot, &ids)?;
            // Rules O1 and O1a and the register checks against the validated actor clock, as the
            // decode path runs them after the wrapper validation.
            snapshot.component_kernel.check_registers_against_clock(
                &snapshot.actor_clock,
                &snapshot.actor_dependencies,
                &snapshot.texts,
                &snapshot.comments,
            )?;
        }
        // The antichain and actor-clock coverage of every generic register were proven by the
        // state builder above (ADR-0022 rule R1).
        DependencyTopologyProof::EstablishedDuringDecode => {}
    }
    if snapshot
        .texts
        .iter()
        .any(|(text_id, text)| *text_id != text.text_id())
        || snapshot
            .comments
            .iter()
            .any(|(id, comment)| *id != comment.comment_id())
    {
        return Err(invalid_snapshot(SnapshotInvariant::ComponentKey));
    }

    // Dataset and view projections are derived from the generic registers and references, so
    // their invariants (ADR-0023 rules D1 to D4 and V1) are proven by the state builder above.

    for comment in snapshot.comments.values() {
        if comment.anchor().start.text_id != comment.anchor().end.text_id {
            return Err(invalid_snapshot(SnapshotInvariant::Anchor));
        }
        let text = snapshot
            .texts
            .get(&comment.anchor().start.text_id)
            .ok_or_else(|| invalid_snapshot(SnapshotInvariant::Anchor))?;
        text.validate_anchor(&comment.anchor().start)
            .map_err(|_| invalid_snapshot(SnapshotInvariant::Anchor))?;
        text.validate_anchor(&comment.anchor().end)
            .map_err(|_| invalid_snapshot(SnapshotInvariant::Anchor))?;
        text.resolve_range_scalars(&comment.anchor().start, &comment.anchor().end)
            .map_err(|_| invalid_snapshot(SnapshotInvariant::Anchor))?;
    }
    for text in snapshot.texts.values() {
        for mark in text.marks() {
            text.validate_anchor(&mark.span.start)
                .map_err(|_| invalid_snapshot(SnapshotInvariant::Anchor))?;
            text.validate_anchor(&mark.span.end)
                .map_err(|_| invalid_snapshot(SnapshotInvariant::Anchor))?;
            text.resolve_range_scalars(&mark.span.start, &mark.span.end)
                .map_err(|_| invalid_snapshot(SnapshotInvariant::Anchor))?;
        }
    }
    validate_operation_identities(snapshot)?;
    let encoded_len = snapshot.snapshot_blob_fragment()?.as_bytes().len();
    if encoded_len > MAX_SNAPSHOT_BYTES_V1 {
        return Err(CollabError::limit_exceeded(
            LimitKind::SnapshotBytes,
            encoded_len,
            MAX_SNAPSHOT_BYTES_V1,
        ));
    }
    Ok(())
}

struct DecodedDependencyTopology {
    remaining: Vec<u32>,
    dependencies: Vec<ChangeId>,
}

fn resolve_decoded_dependency_index(
    actor_clock_entries: &[((collab_types::ActorId, u64), ChangeId)],
    predecessor: Option<usize>,
    dependency: &ChangeId,
    fallback_indices: &mut Option<Vec<usize>>,
) -> Result<Option<usize>> {
    if let Some(predecessor) = predecessor {
        if actor_clock_entries[predecessor].1 == *dependency {
            return Ok(Some(predecessor));
        }
    }
    if fallback_indices.is_none() {
        let mut indices: Vec<usize> = try_vec_with_capacity(
            actor_clock_entries.len(),
            "snapshot_dependency_fallback_index",
        )?;
        indices.extend(0..actor_clock_entries.len());
        indices.sort_unstable_by(|left, right| {
            actor_clock_entries[*left]
                .1
                .cmp(&actor_clock_entries[*right].1)
        });
        *fallback_indices = Some(indices);
    }
    let Some(indices) = fallback_indices.as_ref() else {
        return Ok(None);
    };
    Ok(indices
        .binary_search_by(|index| actor_clock_entries[*index].1.cmp(dependency))
        .ok()
        .map(|position| indices[position]))
}

fn validate_decoded_dependency_topology(
    actor_clock_entries: &[((collab_types::ActorId, u64), ChangeId)],
    topology: &DecodedDependencyTopology,
    version: &Version,
    quarantined: &[ChangeId],
) -> Result<()> {
    // The frontier budget is the FIRST check, ahead of every structural check
    // below, for two reasons. It bounds the head-resolution scan further down
    // to 256 x entries instead of letting an attacker-chosen head count drive
    // it against the whole 64 MiB codec budget. And it puts the budget in the
    // same position the general validator uses, so both paths answer
    // LimitExceeded for an over-budget frontier no matter what else is wrong
    // with the snapshot; checking it later would make the two disagree for any
    // input that is both over budget and structurally invalid.
    if version.heads.len() > MAX_FRONTIER_HEADS_V1 {
        return Err(CollabError::limit_exceeded(
            LimitKind::FrontierHeads,
            version.heads.len(),
            MAX_FRONTIER_HEADS_V1,
        ));
    }
    if topology.remaining.len() != actor_clock_entries.len() {
        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
    }
    let edge_count = topology
        .remaining
        .iter()
        .try_fold(0usize, |total, count| total.checked_add(*count as usize))
        .ok_or_else(|| invalid_snapshot(SnapshotInvariant::ActorClock))?;
    if edge_count != topology.dependencies.len() {
        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
    }

    // This is the vector equivalent of `validate_actor_clock_matches_version`.
    // Canonical wrapper order already proved that entries ascend by
    // (actor, sequence), so groups can be checked in one lockstep walk.
    let mut expected = version.actor_max.iter();
    let mut open_group: Option<(collab_types::ActorId, u64)> = None;
    for ((actor_id, sequence), _) in actor_clock_entries {
        match open_group {
            Some((group_actor, last_sequence)) if group_actor == *actor_id => {
                if *sequence != last_sequence + 1 {
                    return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
                }
                open_group = Some((group_actor, *sequence));
            }
            closed => {
                if let Some((group_actor, last_sequence)) = closed {
                    if expected.next() != Some((&group_actor, &last_sequence)) {
                        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
                    }
                }
                if *sequence != 1 {
                    return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
                }
                open_group = Some((*actor_id, 1));
            }
        }
    }
    if let Some((group_actor, last_sequence)) = open_group {
        if expected.next() != Some((&group_actor, &last_sequence)) {
            return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
        }
    }
    if expected.next().is_some() {
        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
    }
    // The budget was already enforced at the top of this function, so this
    // resolution scan is bounded by MAX_FRONTIER_HEADS_V1 x entries.
    let mut resolved_head_clocks: Vec<(collab_types::ActorId, u64)> =
        try_vec_with_capacity(version.heads.len(), "snapshot_resolved_head_clocks")?;
    for head in &version.heads {
        let Some((clock, _)) = actor_clock_entries
            .iter()
            .find(|(_, change_id)| change_id == head)
        else {
            return Err(invalid_snapshot(SnapshotInvariant::Frontier));
        };
        resolved_head_clocks.push(*clock);
    }
    if !actor_clock_entries.is_empty() && version.heads.is_empty() {
        return Err(invalid_snapshot(SnapshotInvariant::Frontier));
    }
    for (actor_id, sequence) in &resolved_head_clocks {
        if version.actor_max.get(actor_id) != Some(sequence) {
            return Err(invalid_snapshot(SnapshotInvariant::Frontier));
        }
    }
    if !quarantined.is_empty() {
        validate_decoded_quarantine_overlap(actor_clock_entries, quarantined)?;
    }

    let entry_count = actor_clock_entries.len();
    let mut remaining: Vec<u32> =
        try_vec_with_capacity(entry_count, "snapshot_topology_remaining")?;
    remaining.extend_from_slice(&topology.remaining);
    let mut dependent_counts: Vec<u32> =
        try_vec_with_capacity(entry_count, "snapshot_topology_dependent_counts")?;
    dependent_counts.resize(entry_count, 0);
    let mut dependency_indices: Vec<u32> =
        try_vec_with_capacity(edge_count, "snapshot_topology_dependency_indices")?;
    let mut fallback_indices = None;
    let mut dependency_offset = 0usize;
    for (index, (((actor_id, sequence), change_id), count)) in actor_clock_entries
        .iter()
        .zip(topology.remaining.iter().copied())
        .enumerate()
    {
        let end = dependency_offset + count as usize;
        let dependencies = &topology.dependencies[dependency_offset..end];
        if dependencies
            .iter()
            .any(|dependency| dependency == change_id)
        {
            return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
        }
        let predecessor = if *sequence > 1 {
            match index
                .checked_sub(1)
                .map(|previous| &actor_clock_entries[previous])
            {
                Some(((previous_actor, previous_sequence), previous_change))
                    if *previous_actor == *actor_id && *previous_sequence == sequence - 1 =>
                {
                    if !dependencies.contains(previous_change) {
                        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
                    }
                    Some(index - 1)
                }
                _ => return Err(invalid_snapshot(SnapshotInvariant::ActorClock)),
            }
        } else {
            None
        };
        for dependency in dependencies {
            let target = resolve_decoded_dependency_index(
                actor_clock_entries,
                predecessor,
                dependency,
                &mut fallback_indices,
            )?
            .ok_or_else(|| invalid_snapshot(SnapshotInvariant::ActorClock))?;
            dependent_counts[target] += 1;
            dependency_indices.push(target as u32);
        }
        dependency_offset = end;
    }

    // CSR arithmetic is u32 throughout. The edge total was `checked_add`-folded
    // upstream and each node's dependency count was u32-checked at decode, so
    // the prefix sum cannot overflow; node indices are bounded by the same
    // edge/entry checks. The asserts pin those invariants for debug builds.
    let edge_total = u32::try_from(dependency_indices.len())
        .map_err(|_| invalid_snapshot(SnapshotInvariant::ActorClock))?;
    u32::try_from(entry_count).map_err(|_| invalid_snapshot(SnapshotInvariant::ActorClock))?;
    let mut offsets: Vec<u32> =
        try_vec_with_capacity(entry_count + 1, "snapshot_topology_offsets")?;
    offsets.resize(entry_count + 1, 0);
    for index in 0..entry_count {
        offsets[index + 1] = offsets[index] + dependent_counts[index];
    }
    debug_assert_eq!(offsets[entry_count], edge_total);
    let mut cursors: Vec<u32> =
        try_vec_with_capacity(entry_count + 1, "snapshot_topology_cursors")?;
    cursors.extend_from_slice(&offsets);
    let mut adjacency: Vec<u32> =
        try_vec_with_capacity(dependency_indices.len(), "snapshot_topology_adjacency")?;
    adjacency.resize(dependency_indices.len(), 0);
    let mut dependency_index = 0usize;
    for (index, count) in remaining.iter().copied().enumerate() {
        for target in &dependency_indices[dependency_index..dependency_index + count as usize] {
            let target = *target as usize;
            debug_assert!(cursors[target] < offsets[target + 1]);
            adjacency[cursors[target] as usize] = index as u32;
            cursors[target] += 1;
        }
        dependency_index += count as usize;
    }
    let mut ready: Vec<u32> = try_vec_with_capacity(entry_count, "snapshot_topology_ready")?;
    ready.extend((0..entry_count as u32).filter(|index| remaining[*index as usize] == 0));
    let mut visited = 0usize;
    while let Some(index) = ready.pop() {
        visited += 1;
        let start = offsets[index as usize] as usize;
        let end = offsets[index as usize + 1] as usize;
        for dependent in &adjacency[start..end] {
            let entry = &mut remaining[*dependent as usize];
            debug_assert!(*entry > 0);
            *entry -= 1;
            if *entry == 0 {
                ready.push(*dependent);
            }
        }
    }
    if visited != actor_clock_entries.len() {
        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
    }
    let mut heads: Vec<ChangeId> = try_vec_with_capacity(entry_count, "snapshot_topology_heads")?;
    heads.extend(
        actor_clock_entries
            .iter()
            .zip(dependent_counts.iter())
            .filter_map(|((_, change_id), count)| (*count == 0).then_some(*change_id)),
    );
    heads.sort_unstable();
    if !heads.iter().eq(version.heads.iter()) {
        return Err(invalid_snapshot(SnapshotInvariant::Frontier));
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn validate_decoded_quarantine_overlap(
    actor_clock_entries: &[((collab_types::ActorId, u64), ChangeId)],
    quarantined: &[ChangeId],
) -> Result<()> {
    let mut accepted: Vec<ChangeId> = try_vec_with_capacity(
        actor_clock_entries.len(),
        "snapshot_quarantine_overlap_index",
    )?;
    accepted.extend(actor_clock_entries.iter().map(|(_, change_id)| *change_id));
    accepted.sort_unstable();
    if quarantined
        .iter()
        .any(|change_id| accepted.binary_search(change_id).is_ok())
    {
        return Err(invalid_snapshot(SnapshotInvariant::QuarantineOverlap));
    }
    Ok(())
}

fn validate_dependency_graph(snapshot: &Snapshot, ids: &[ChangeId]) -> Result<()> {
    // Dense index over the accepted change identities. `ids` (sorted, unique)
    // and the `actor_dependencies` keys are both ascending, so equality of
    // the two key sets reduces to one lockstep walk and each dependency
    // resolves to its index with a binary search instead of per-node map
    // allocations.
    if snapshot.actor_dependencies.len() != ids.len() {
        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
    }
    // Every workspace below is sized by attacker-controlled input, so each one
    // reserves fallibly and surfaces a typed AllocationFailed per SPEC-002's
    // recoverable-allocation rule, exactly like the decoded-topology sibling.
    let mut remaining: Vec<u32> = try_vec_with_capacity(ids.len(), "snapshot_graph_remaining")?;
    remaining.resize(ids.len(), 0);
    let mut dependent_counts: Vec<u32> =
        try_vec_with_capacity(ids.len(), "snapshot_graph_dependent_counts")?;
    dependent_counts.resize(ids.len(), 0);
    let mut deps_by_index: Vec<&BTreeSet<ChangeId>> =
        try_vec_with_capacity(ids.len(), "snapshot_graph_deps_by_index")?;
    let mut edge_count = 0usize;
    for (index, (id, dependencies)) in snapshot.actor_dependencies.iter().enumerate() {
        if ids[index] != *id {
            return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
        }
        remaining[index] = u32::try_from(dependencies.len())
            .map_err(|_| invalid_snapshot(SnapshotInvariant::ActorClock))?;
        edge_count += dependencies.len();
        for dependency in dependencies {
            let Ok(target) = ids.binary_search(dependency) else {
                return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
            };
            dependent_counts[target] += 1;
        }
        deps_by_index.push(dependencies);
    }
    // Actor-clock iteration ascends by (actor, sequence) and contiguity was
    // proven by `validate_actor_clock_matches_version`, so the same-actor
    // predecessor of every entry with sequence > 1 is exactly the previous
    // iteration item.
    let mut previous_entry: Option<(&(collab_types::ActorId, u64), &ChangeId)> = None;
    for (key, change_id) in snapshot.actor_clock.iter() {
        let (actor_id, sequence) = key;
        let dependencies = *ids
            .binary_search(change_id)
            .ok()
            .and_then(|index| deps_by_index.get(index))
            .ok_or_else(|| invalid_snapshot(SnapshotInvariant::ActorClock))?;
        if dependencies.len() > collab_types::MAX_DIRECT_DEPENDENCIES_V1 {
            return Err(CollabError::limit_exceeded(
                LimitKind::DirectDependencies,
                dependencies.len(),
                collab_types::MAX_DIRECT_DEPENDENCIES_V1,
            ));
        }
        if dependencies.contains(change_id) {
            return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
        }
        if *sequence > 1 {
            let previous = match previous_entry {
                Some(((previous_actor, previous_sequence), previous_change))
                    if *previous_actor == *actor_id && *previous_sequence == sequence - 1 =>
                {
                    previous_change
                }
                _ => return Err(invalid_snapshot(SnapshotInvariant::ActorClock)),
            };
            if !dependencies.contains(previous) {
                return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
            }
        }
        previous_entry = Some((key, change_id));
    }
    // Kahn's algorithm over a flat CSR adjacency (dependency -> dependents):
    // acyclicity holds exactly when every node is visited.
    // CSR arithmetic is u32. `edge_count` is the sum of the per-node counts
    // that were each u32-checked above, and it also equals the final prefix
    // sum, so the offsets fit whenever the edge total does. Node indices are
    // bounded by the same check.
    let edge_total =
        u32::try_from(edge_count).map_err(|_| invalid_snapshot(SnapshotInvariant::ActorClock))?;
    u32::try_from(ids.len()).map_err(|_| invalid_snapshot(SnapshotInvariant::ActorClock))?;
    let mut offsets: Vec<u32> = try_vec_with_capacity(ids.len() + 1, "snapshot_graph_offsets")?;
    offsets.resize(ids.len() + 1, 0);
    for index in 0..ids.len() {
        offsets[index + 1] = offsets[index] + dependent_counts[index];
    }
    debug_assert_eq!(offsets[ids.len()], edge_total);
    let mut cursors: Vec<u32> = try_vec_with_capacity(ids.len() + 1, "snapshot_graph_cursors")?;
    cursors.extend_from_slice(&offsets);
    let mut adjacency: Vec<u32> = try_vec_with_capacity(edge_count, "snapshot_graph_adjacency")?;
    adjacency.resize(edge_count, 0);
    for (index, dependencies) in snapshot.actor_dependencies.values().enumerate() {
        for dependency in dependencies {
            let target = ids
                .binary_search(dependency)
                .expect("dependency coverage was validated");
            debug_assert!(cursors[target] < offsets[target + 1]);
            adjacency[cursors[target] as usize] = index as u32;
            cursors[target] += 1;
        }
    }
    let mut ready: Vec<u32> = try_vec_with_capacity(ids.len(), "snapshot_graph_ready")?;
    ready.extend((0..ids.len() as u32).filter(|index| remaining[*index as usize] == 0));
    let mut visited = 0usize;
    while let Some(index) = ready.pop() {
        visited += 1;
        let start = offsets[index as usize] as usize;
        let end = offsets[index as usize + 1] as usize;
        for dependent in &adjacency[start..end] {
            let entry = &mut remaining[*dependent as usize];
            debug_assert!(*entry > 0);
            *entry -= 1;
            if *entry == 0 {
                ready.push(*dependent);
            }
        }
    }
    if visited != ids.len() {
        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
    }
    // Recomputed heads are exactly the nodes no dependency list references;
    // both that filter and `Version.heads` iterate in ascending order.
    if !ids
        .iter()
        .zip(dependent_counts.iter())
        .filter_map(|(id, count)| (*count == 0).then_some(id))
        .eq(snapshot.version.heads.iter())
    {
        return Err(invalid_snapshot(SnapshotInvariant::Frontier));
    }
    Ok(())
}

fn validate_operation_identities(snapshot: &Snapshot) -> Result<()> {
    // Every violation below maps to the same `OperationIdentity` invariant,
    // so uniqueness, index bounds, and actor-clock coverage can be proven on
    // one sorted vector instead of per-identity ordered-map operations.
    let mut operation_ids: Vec<OperationId> = Vec::new();
    for text in snapshot.texts.values() {
        operation_ids.extend(text.operation_ids());
    }
    operation_ids.extend(
        snapshot
            .component_kernel
            .generic_components()
            .map(|component| component.created_by()),
    );
    operation_ids.extend(snapshot.component_kernel.explicit_placement_operation_ids());
    // The operation 36 that created each root text (ADR-0022 decision 2.3, RT1) is an
    // identity-creating operation like the 129 of a component: unique, in range, and covered.
    operation_ids.extend(
        snapshot
            .component_kernel
            .root_texts()
            .map(|(_, created_by)| created_by),
    );
    // ADR-0024 rule K7: every status candidate and every message of a comment thread is an
    // operation of the accepted history: unique across the snapshot, in range, and covered by
    // the actor clock.
    for comment in snapshot.comments.values() {
        operation_ids.extend(comment.operation_ids());
    }
    if operation_ids
        .iter()
        .any(|id| id.operation_index as usize >= MAX_OPERATIONS_PER_CHANGE_V1)
    {
        return Err(invalid_snapshot(SnapshotInvariant::OperationIdentity));
    }
    operation_ids.sort_unstable();
    if operation_ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid_snapshot(SnapshotInvariant::OperationIdentity));
    }
    // `OperationId` orders by (actor, sequence, index) and the actor clock by
    // (actor, sequence), so coverage is one merge walk over the two sorted
    // sequences.
    let mut clock = snapshot.actor_clock.keys().peekable();
    for operation_id in &operation_ids {
        let key = (operation_id.actor_id, operation_id.actor_sequence);
        while clock.next_if(|clock_key| **clock_key < key).is_some() {}
        if clock.peek().copied() != Some(&key) {
            return Err(invalid_snapshot(SnapshotInvariant::OperationIdentity));
        }
    }
    Ok(())
}

fn validate_actor_clock_matches_version(
    version: &Version,
    actor_clock: &BTreeMap<(collab_types::ActorId, u64), ChangeId>,
) -> Result<()> {
    // Actor-clock keys ascend by (actor, sequence), so one ordered walk can
    // prove per-actor contiguity from sequence 1 and compare each actor's
    // maximum against the sorted `actor_max` map in lockstep. This checks
    // exactly what the previous map-rebuilding implementation checked.
    let mut expected = version.actor_max.iter();
    let mut open_group: Option<(collab_types::ActorId, u64)> = None;
    for (actor_id, sequence) in actor_clock.keys() {
        match open_group {
            Some((group_actor, last_sequence)) if group_actor == *actor_id => {
                if *sequence != last_sequence + 1 {
                    return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
                }
                open_group = Some((group_actor, *sequence));
            }
            closed => {
                if let Some((group_actor, last_sequence)) = closed {
                    if expected.next() != Some((&group_actor, &last_sequence)) {
                        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
                    }
                }
                if *sequence != 1 {
                    return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
                }
                open_group = Some((*actor_id, 1));
            }
        }
    }
    if let Some((group_actor, last_sequence)) = open_group {
        if expected.next() != Some((&group_actor, &last_sequence)) {
            return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
        }
    }
    if expected.next().is_some() {
        return Err(invalid_snapshot(SnapshotInvariant::ActorClock));
    }
    for head in &version.heads {
        if !actor_clock.values().any(|change_id| change_id == head) {
            return Err(invalid_snapshot(SnapshotInvariant::Frontier));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_text::{CausalContext, NoCausalContext, ProductionTextState};
    use collab_types::{ActorId, AtomRef, CanonicalValue, Operation, OperationId, TextInsertRun};
    use collab_types::{AnchorAssociation, AtomId, TextAnchor};
    use std::collections::BTreeSet;

    fn actor(hex: &str) -> ActorId {
        ActorId::from_hex(hex).unwrap()
    }

    fn covered_snapshot() -> Snapshot {
        let actor_id = actor("00000000000000000000000000000001");
        let change_id = ChangeId::from_bytes([7; 32]);
        Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version {
                actor_max: [(actor_id, 1)].into_iter().collect(),
                heads: [change_id].into_iter().collect(),
            },
            actor_clock: [((actor_id, 1), change_id)]
                .into_iter()
                .collect::<BTreeMap<_, _>>()
                .into(),
            actor_dependencies: BTreeMap::from([(change_id, BTreeSet::new())]).into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        }
    }

    fn operation(index: u32) -> OperationId {
        OperationId::new(actor("00000000000000000000000000000001"), 1, index).unwrap()
    }

    /// Records one root text, created by the operation 36 `creating`, in the kernel of `snapshot`
    /// and gives it an empty state (ADR-0022 decision 2.3, RT1). Returns the derived identity.
    fn with_root_text(snapshot: &mut Snapshot, creating: OperationId) -> TextId {
        let text_id = snapshot
            .component_kernel
            .create_root_text(creating)
            .unwrap();
        snapshot
            .texts
            .insert(text_id, Arc::new(ProductionTextState::new(text_id)));
        text_id
    }

    #[test]
    fn non_empty_snapshot_decodes_and_verifies_canonical_bytes() {
        let actor_id = actor("00000000000000000000000000000001");
        // The operation 36 at index 0 creates the root text, and the insert at index 1 fills it.
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let text_id = component_kernel
            .create_root_text(OperationId::new(actor_id, 1, 0).unwrap())
            .unwrap();
        let operation_id = OperationId::new(actor_id, 1, 1).unwrap();
        let mut text = ProductionTextState::new(text_id);
        text.apply_operation(
            operation_id,
            &Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "A😀B").unwrap(),
            ),
            &NoCausalContext,
        )
        .unwrap();

        let change_id = ChangeId::from_bytes([7; 32]);
        let mut texts = BTreeMap::new();
        texts.insert(text_id, text);
        let mut actor_max = BTreeMap::new();
        actor_max.insert(actor_id, 1);
        let mut heads = BTreeSet::new();
        heads.insert(change_id);
        let mut actor_clock = BTreeMap::new();
        actor_clock.insert((actor_id, 1), change_id);
        let snapshot = Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version { actor_max, heads },
            actor_clock: actor_clock.into(),
            actor_dependencies: BTreeMap::from([(change_id, BTreeSet::new())]).into(),
            texts: texts
                .into_iter()
                .map(|(id, text)| (id, Arc::new(text)))
                .collect::<BTreeMap<_, _>>()
                .into(),
            comments: BTreeMap::new().into(),
            quarantined: vec![ChangeId::from_bytes([8; 32])],
            component_kernel,
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };

        let bytes = snapshot.snapshot_blob_bytes().unwrap();
        let hash = snapshot.snapshot_blob_hash().unwrap();
        let decoded = Snapshot::verify_canonical_bytes(&bytes, hash).unwrap();

        assert_eq!(decoded.snapshot_blob_bytes().unwrap(), bytes);
        assert_eq!(
            decoded.canonical_state_bytes().unwrap(),
            snapshot.canonical_state_bytes().unwrap()
        );
        assert_eq!(decoded.snapshot_blob_hash().unwrap(), hash);
        assert_eq!(decoded.view_hash().unwrap(), snapshot.view_hash().unwrap());
        assert_eq!(decoded.texts.get(&text_id).unwrap().visible_text(), "A😀B");
        assert_eq!(decoded.quarantined, snapshot.quarantined);
    }

    #[test]
    fn direct_blob_assembly_matches_tree_encoding() {
        // Cross every header boundary the assembler writes: more than 23
        // actor-clock entries (array header widens), sequences above 23
        // (integer header widens), and dependency lists of size 0, 1, 2, and
        // 24 (dependency array header widens).
        let actor_one = actor("000000000000000000000000000000a1");
        let actor_two = actor("000000000000000000000000000000b2");
        let mut actor_clock = BTreeMap::new();
        let mut actor_dependencies = BTreeMap::new();
        let mut previous: Option<ChangeId> = None;
        for sequence in 1u64..=25 {
            let change_id = ChangeId::from_bytes([sequence as u8; 32]);
            actor_clock.insert((actor_one, sequence), change_id);
            let mut dependencies = BTreeSet::new();
            if let Some(previous) = previous {
                dependencies.insert(previous);
            }
            actor_dependencies.insert(change_id, dependencies);
            previous = Some(change_id);
        }
        let head_one = ChangeId::from_bytes([25; 32]);
        let wide_change = ChangeId::from_bytes([0xEE; 32]);
        let wide_dependencies: BTreeSet<ChangeId> = (0u8..24)
            .map(|index| ChangeId::from_bytes([index; 32]))
            .collect();
        actor_clock.insert((actor_two, 1), wide_change);
        actor_dependencies.insert(wide_change, wide_dependencies);
        let no_dependency_change = ChangeId::from_bytes([0xDD; 32]);
        actor_clock.insert((actor_two, 2), no_dependency_change);
        actor_dependencies.insert(no_dependency_change, BTreeSet::new());
        let mut actor_max = BTreeMap::new();
        actor_max.insert(actor_one, 25);
        actor_max.insert(actor_two, 2);
        let mut heads = BTreeSet::new();
        heads.insert(head_one);
        heads.insert(no_dependency_change);
        let snapshot = Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version { actor_max, heads },
            actor_clock: actor_clock.into(),
            actor_dependencies: actor_dependencies.into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };
        let assembled = snapshot.assemble_snapshot_blob().unwrap();
        let tree = collab_codec::encode(&snapshot.canonical_cbor().unwrap()).unwrap();
        assert_eq!(
            assembled.as_bytes(),
            tree.as_slice(),
            "direct blob assembly must be byte-identical to the tree encoding"
        );
        // Codec-level canonical decode proves shortest-form headers and
        // sorted map keys in the assembled bytes.
        collab_codec::decode_canonical_with_limits(
            assembled.as_bytes(),
            collab_codec::DecodeLimits::snapshot(MAX_SNAPSHOT_BYTES_V1),
        )
        .unwrap();
        assert_eq!(snapshot.snapshot_blob_bytes().unwrap(), tree);
    }

    #[test]
    fn snapshot_rejects_unsupported_version_structurally() {
        let snapshot = Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version::default(),
            actor_clock: BTreeMap::new().into(),
            actor_dependencies: BTreeMap::new().into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };

        let bytes = snapshot.snapshot_blob_bytes().unwrap();
        assert!(Snapshot::decode_canonical(&bytes).is_ok());
        for requested in [0, 1, 2, 3, 5, u64::MAX] {
            let CborValue::Map(mut fields) = collab_codec::decode_canonical(&bytes).unwrap() else {
                panic!("snapshot must encode as a map");
            };
            let (_, version) = fields
                .iter_mut()
                .find(|(key, _)| key == &CborValue::Text("snapshot_format_version".into()))
                .unwrap();
            *version = CborValue::Int(requested as i128);
            let mutated = encode(&CborValue::Map(fields)).unwrap();
            let error = Snapshot::decode_canonical(&mutated).unwrap_err();
            assert!(
                matches!(
                    error,
                    CollabError::UnsupportedArtifactVersion {
                        artifact: ArtifactKind::SnapshotBlob,
                        requested: actual,
                        supported: &[4],
                    } if actual == requested
                ),
                "{requested}: {error:?}"
            );
        }
    }

    #[test]
    fn snapshot_verify_rejects_hash_mismatch() {
        let snapshot = Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version::default(),
            actor_clock: BTreeMap::new().into(),
            actor_dependencies: BTreeMap::new().into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };
        let bytes = snapshot.snapshot_blob_bytes().unwrap();
        assert!(
            Snapshot::verify_canonical_bytes(&bytes, SnapshotBlobHash::from_bytes([9; 32]))
                .is_err()
        );
    }

    #[test]
    fn snapshot_byte_budget_is_structured_and_exact() {
        let snapshot = Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version::default(),
            actor_clock: BTreeMap::new().into(),
            actor_dependencies: BTreeMap::new().into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };
        let bytes = snapshot.snapshot_blob_bytes().unwrap();
        assert!(Snapshot::decode_canonical_with_max_bytes(&bytes, bytes.len()).is_ok());
        assert_eq!(
            Snapshot::decode_canonical_with_max_bytes(&bytes, bytes.len() - 1),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::SnapshotBytes,
                actual: bytes.len() as u64,
                maximum: (bytes.len() - 1) as u64,
            })
        );

        let mut deep = vec![0x81; 65];
        deep.push(0xf6);
        assert_eq!(
            Snapshot::decode_canonical(&deep),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::CborNestingDepth,
                actual: 65,
                maximum: 64,
            })
        );

        let above_v1_ceiling = vec![0xf6; MAX_SNAPSHOT_BYTES_V1 + 1];
        let expected = CollabError::LimitExceeded {
            limit: LimitKind::SnapshotBytes,
            actual: (MAX_SNAPSHOT_BYTES_V1 + 1) as u64,
            maximum: MAX_SNAPSHOT_BYTES_V1 as u64,
        };
        assert_eq!(
            Snapshot::decode_canonical_with_max_bytes(&above_v1_ceiling, usize::MAX),
            Err(expected.clone())
        );
        assert_eq!(
            Snapshot::verify_canonical_bytes_with_max_bytes(
                &above_v1_ceiling,
                SnapshotBlobHash::from_bytes([9; 32]),
                usize::MAX,
            ),
            Err(expected),
            "size admission must run before hashing and raised local limits"
        );
    }

    // RM4.5 R2c: a dataset, a table view, and a chart view are generic components of the kernel
    // store, so the snapshot fixtures create them through the kernel (operation 129) and write their
    // cells through operation 130. The causal context of the kernel calls knows no order, so two
    // writes are concurrent candidates of one register; whether a snapshot admits them is decided by
    // the dependency graph that the snapshot itself carries (ADR-0022 rule R1).
    use collab_types::{
        ComponentCreate, ComponentId, ComponentReference, ComponentSetField, MarkValue,
        PinnedDefinitionKey,
    };

    fn official_pinned(type_id: &str) -> PinnedDefinitionKey {
        let key = kernel::ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
        };
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: kernel::ComponentRegistry::official()
                .definition(&key)
                .unwrap()
                .hash(),
        }
    }

    fn text_value(value: &str) -> CanonicalValue {
        CanonicalValue::Text(value.into())
    }

    fn columns_value(columns: &[(&str, &str)]) -> CanonicalValue {
        CanonicalValue::Array(
            columns
                .iter()
                .map(|(field_id, column_type)| {
                    CanonicalValue::Map(vec![
                        (text_value("field_id"), text_value(field_id)),
                        (text_value("type"), text_value(column_type)),
                    ])
                })
                .collect(),
        )
    }

    /// Creates a component of the official definition `type_id` at operation `at`.
    fn create_official(
        component_kernel: &mut kernel::ComponentKernelMetadata,
        type_id: &str,
        at: OperationId,
        fields: Vec<(&str, CanonicalValue)>,
        references: Vec<(&str, ComponentId)>,
    ) -> ComponentId {
        component_kernel
            .create_generic(
                &ComponentCreate {
                    definition: official_pinned(type_id),
                    initial_fields: fields
                        .into_iter()
                        .map(|(name, value)| (name.to_owned(), value))
                        .collect(),
                    references: references
                        .into_iter()
                        .map(|(name, target)| {
                            (
                                name.to_owned(),
                                ComponentReference {
                                    target_scope: ScopeId::default(),
                                    target_component: target,
                                },
                            )
                        })
                        .collect(),
                },
                at,
                ScopeId::default(),
                &NoCausalContext,
            )
            .unwrap()
            .component_id
    }

    /// The causal relation of a fixture that builds kernel state directly (RM4.5 review fix F1):
    /// the writer observed the creation of the component that it writes (ADR-0022 rule O1), and
    /// operations of one change are ordered by their index. Two writers are concurrent with each
    /// other unless the fixture says otherwise, so the register candidates of a fixture stay what
    /// its snapshot clock describes.
    struct ObservesCreation(OperationId);

    impl CausalContext for ObservesCreation {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            candidate == self.0 || NoCausalContext.operation_happens_before(candidate, current)
        }
    }

    fn write_cell(
        component_kernel: &mut kernel::ComponentKernelMetadata,
        dataset: ComponentId,
        at: OperationId,
        row: &str,
        field: &str,
        value: CanonicalValue,
    ) {
        let created = component_kernel
            .generic_component(dataset)
            .expect("the fixture writes a component that it created")
            .created_by();
        component_kernel
            .set_generic_field(
                &ComponentSetField {
                    component_id: dataset,
                    field: "cells".into(),
                    key: Some(kernel::dataset_cell_key(row, field).unwrap()),
                    value: MarkValue::Set(value),
                },
                at,
                &ObservesCreation(created),
            )
            .unwrap();
    }

    /// A snapshot over `component_kernel` with the clock of `covered_snapshot`.
    fn covered_snapshot_with(component_kernel: kernel::ComponentKernelMetadata) -> Snapshot {
        let mut snapshot = covered_snapshot();
        snapshot.component_kernel = component_kernel;
        snapshot
    }

    /// A snapshot of one dataset with an int column `score`, created at `operation(0)`, and a
    /// text column `text` whose cells hold `total_text_length` bytes in all (65,536 bytes at most
    /// per cell, ADR-0023 rule D3), for the size boundary.
    fn snapshot_with_total_cell_text_length(total_text_length: usize) -> Snapshot {
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let dataset = create_official(
            &mut component_kernel,
            "core.dataset",
            operation(0),
            vec![("columns", columns_value(&[("text", "text")]))],
            Vec::new(),
        );
        let mut remaining = total_text_length;
        let mut row_index = 0_u32;
        while remaining > 0 {
            let length = remaining.min(60_000);
            write_cell(
                &mut component_kernel,
                dataset,
                operation(row_index + 1),
                &format!("row-{row_index:06}"),
                "text",
                text_value(&"r".repeat(length)),
            );
            remaining -= length;
            row_index += 1;
        }
        covered_snapshot_with(component_kernel)
    }

    #[test]
    #[ignore = "release boundary test intentionally materializes a 64 MiB snapshot"]
    fn snapshot_accepts_exactly_64_mib_and_rejects_one_byte_more() {
        let probe_length = MAX_SNAPSHOT_BYTES_V1 - 262_144;
        let probe_size = snapshot_with_total_cell_text_length(probe_length)
            .snapshot_blob_bytes()
            .unwrap()
            .len();
        let exact_length = probe_length + (MAX_SNAPSHOT_BYTES_V1 - probe_size);
        let snapshot = snapshot_with_total_cell_text_length(exact_length);
        let bytes = snapshot.snapshot_blob_bytes().unwrap();
        assert_eq!(bytes.len(), MAX_SNAPSHOT_BYTES_V1);
        Snapshot::decode_canonical(&bytes).unwrap();

        let mut oversized = bytes;
        oversized.push(0);
        assert_eq!(
            Snapshot::decode_canonical(&oversized),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::SnapshotBytes,
                actual: (MAX_SNAPSHOT_BYTES_V1 + 1) as u64,
                maximum: MAX_SNAPSHOT_BYTES_V1 as u64,
            })
        );
    }

    fn dependency_boundary_snapshot(dependency_count: usize) -> Snapshot {
        let root_actor = ActorId::from_bytes([0xff; 16]);
        let root_id = ChangeId::from_bytes([0xff; 32]);
        let mut actor_max = BTreeMap::from([(root_actor, 1)]);
        let mut actor_clock = BTreeMap::from([((root_actor, 1), root_id)]);
        let mut actor_dependencies = BTreeMap::new();
        let mut root_dependencies = BTreeSet::new();
        for index in 0..dependency_count {
            let mut actor_bytes = [0u8; 16];
            actor_bytes[8..].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            let actor_id = ActorId::from_bytes(actor_bytes);
            let mut change_bytes = [0u8; 32];
            change_bytes[24..].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            let change_id = ChangeId::from_bytes(change_bytes);
            actor_max.insert(actor_id, 1);
            actor_clock.insert((actor_id, 1), change_id);
            actor_dependencies.insert(change_id, BTreeSet::new());
            root_dependencies.insert(change_id);
        }
        actor_dependencies.insert(root_id, root_dependencies);
        Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version {
                actor_max,
                heads: BTreeSet::from([root_id]),
            },
            actor_clock: actor_clock.into(),
            actor_dependencies: actor_dependencies.into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        }
    }

    /// `head_count` independent single-change actors, so every change is a
    /// head and the frontier size is exactly `head_count`.
    fn frontier_boundary_snapshot(head_count: usize) -> Snapshot {
        let mut actor_max = BTreeMap::new();
        let mut actor_clock = BTreeMap::new();
        let mut actor_dependencies = BTreeMap::new();
        let mut heads = BTreeSet::new();
        for index in 0..head_count {
            let mut actor_bytes = [0u8; 16];
            actor_bytes[8..].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            let actor_id = ActorId::from_bytes(actor_bytes);
            let mut change_bytes = [0u8; 32];
            change_bytes[24..].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            let change_id = ChangeId::from_bytes(change_bytes);
            actor_max.insert(actor_id, 1);
            actor_clock.insert((actor_id, 1), change_id);
            actor_dependencies.insert(change_id, BTreeSet::new());
            heads.insert(change_id);
        }
        Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version { actor_max, heads },
            actor_clock: actor_clock.into(),
            actor_dependencies: actor_dependencies.into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        }
    }

    #[test]
    fn snapshot_frontier_head_boundary_is_exact_on_both_validators() {
        // Neither the general validator nor the decoded-topology validator had
        // any FrontierHeads coverage before this slice, and both resolved heads
        // with an O(heads x entries) scan before enforcing the budget. Both now
        // enforce it first, so both report the same typed limit error.
        let accepted = frontier_boundary_snapshot(MAX_FRONTIER_HEADS_V1);
        assert!(accepted.validate().is_ok());
        let bytes = frontier_boundary_snapshot(MAX_FRONTIER_HEADS_V1)
            .snapshot_blob_bytes()
            .unwrap();
        assert!(Snapshot::decode_canonical(&bytes).is_ok());

        let over_budget = MAX_FRONTIER_HEADS_V1 + 1;
        let expected = CollabError::LimitExceeded {
            limit: LimitKind::FrontierHeads,
            actual: over_budget as u64,
            maximum: MAX_FRONTIER_HEADS_V1 as u64,
        };
        assert_eq!(
            frontier_boundary_snapshot(over_budget).validate(),
            Err(expected.clone())
        );
        let over_bytes = frontier_boundary_snapshot(over_budget)
            .snapshot_blob_bytes()
            .unwrap();
        assert_eq!(Snapshot::decode_canonical(&over_bytes), Err(expected));
    }

    #[test]
    fn snapshot_direct_dependency_boundary_is_exact() {
        let accepted = dependency_boundary_snapshot(256);
        let bytes = accepted.snapshot_blob_bytes().unwrap();
        assert!(accepted.validate().is_ok());
        assert!(Snapshot::decode_canonical(&bytes).is_ok());

        assert_eq!(
            dependency_boundary_snapshot(257).validate(),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::DirectDependencies,
                actual: 257,
                maximum: 256,
            })
        );
    }

    #[test]
    fn snapshot_rejects_semantically_unsorted_and_duplicate_dependency_arrays() {
        let bytes = dependency_boundary_snapshot(2)
            .snapshot_blob_bytes()
            .unwrap();
        let CborValue::Map(fields) = collab_codec::decode_canonical(&bytes).unwrap() else {
            panic!("snapshot-v2 must be a map");
        };

        let mut unsorted = fields.clone();
        let (_, CborValue::Array(entries)) = unsorted
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("actor_clock".into()))
            .unwrap()
        else {
            panic!("snapshot-v2 actor clock must be an array");
        };
        entries.swap(0, 1);
        assert_eq!(
            Snapshot::decode_canonical(&encode(&CborValue::Map(unsorted)).unwrap()),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::CanonicalCache,
            })
        );

        let mut duplicate_dependency = fields;
        let (_, actor_clock_val) = duplicate_dependency
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("actor_clock".into()))
            .unwrap();
        let mut rows = test_clock_cbor::expand_actor_clock_cbor(actor_clock_val);
        let CborValue::Array(root) = rows.last_mut().unwrap() else {
            panic!("expanded actor-clock entry must be an array");
        };
        let CborValue::Array(dependencies) = &mut root[3] else {
            panic!("actor-clock dependencies must be an array");
        };
        dependencies.push(dependencies[0].clone());
        *actor_clock_val = test_clock_cbor::pack_actor_clock_cbor(&rows);
        assert!(matches!(
            Snapshot::decode_canonical(&encode(&CborValue::Map(duplicate_dependency)).unwrap()),
            Err(CollabError::Structural(_))
        ));
    }

    fn dependency_chain_snapshot(length: usize) -> Snapshot {
        let mut actor_max = BTreeMap::new();
        let mut actor_clock = BTreeMap::new();
        let mut actor_dependencies = BTreeMap::new();
        let mut previous = None;
        for index in 0..length {
            let mut actor_bytes = [0u8; 16];
            actor_bytes[8..].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            let actor_id = ActorId::from_bytes(actor_bytes);
            let mut change_bytes = [0u8; 32];
            change_bytes[24..].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            let change_id = ChangeId::from_bytes(change_bytes);
            actor_max.insert(actor_id, 1);
            actor_clock.insert((actor_id, 1), change_id);
            actor_dependencies.insert(change_id, previous.into_iter().collect());
            previous = Some(change_id);
        }
        Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version {
                actor_max,
                heads: previous.into_iter().collect(),
            },
            actor_clock: actor_clock.into(),
            actor_dependencies: actor_dependencies.into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        }
    }

    #[test]
    fn snapshot_validates_deep_dependencies_iteratively_and_rejects_cycles() {
        let deep = dependency_chain_snapshot(16_384);
        assert!(deep.validate().is_ok());

        let mut cycle = dependency_chain_snapshot(3);
        let first = *cycle.actor_clock.values().next().unwrap();
        let last = *cycle.actor_clock.values().next_back().unwrap();
        cycle
            .actor_dependencies
            .get_mut(&first)
            .unwrap()
            .insert(last);
        assert_eq!(
            cycle.validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::ActorClock,
            })
        );
    }

    #[test]
    fn snapshot_accepts_shared_dependencies_and_rejects_comparable_candidates() {
        let mut shared = dependency_chain_snapshot(3);
        let ids = shared.actor_clock.values().copied().collect::<Vec<_>>();
        shared
            .actor_dependencies
            .insert(ids[1], BTreeSet::from([ids[0]]));
        shared
            .actor_dependencies
            .insert(ids[2], BTreeSet::from([ids[0]]));
        shared.version.heads = BTreeSet::from([ids[1], ids[2]]);
        assert!(shared.validate().is_ok());

        // RM4.5 R2c: the candidates of a generic register must be pairwise concurrent (ADR-0022
        // rule R1), proven from the dependency graph of the snapshot. The class is the generic
        // admission's (InvalidEnvelope); the typed dataset reported OperationIdentity.
        let actor_id = actor("00000000000000000000000000000001");
        let first_change = ChangeId::from_bytes([1; 32]);
        let second_change = ChangeId::from_bytes([2; 32]);
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let dataset = create_official(
            &mut component_kernel,
            "core.dataset",
            OperationId::new(actor_id, 1, 0).unwrap(),
            vec![("columns", columns_value(&[("score", "int")]))],
            Vec::new(),
        );
        for (at, value) in [
            (OperationId::new(actor_id, 1, 1).unwrap(), 1),
            (OperationId::new(actor_id, 2, 0).unwrap(), 2),
        ] {
            write_cell(
                &mut component_kernel,
                dataset,
                at,
                "row",
                "score",
                CanonicalValue::Int(value),
            );
        }
        let comparable = Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version {
                actor_max: BTreeMap::from([(actor_id, 2)]),
                heads: BTreeSet::from([second_change]),
            },
            actor_clock: BTreeMap::from([
                ((actor_id, 1), first_change),
                ((actor_id, 2), second_change),
            ])
            .into(),
            actor_dependencies: BTreeMap::from([
                (first_change, BTreeSet::new()),
                (second_change, BTreeSet::from([first_change])),
            ])
            .into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel,
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };
        assert_eq!(
            comparable.validate(),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidEnvelope
            ))
        );
    }

    #[test]
    fn snapshot_rejects_global_operation_identity_reuse() {
        // RM4.5 R2c: a component identity is derived from its creating operation, so two
        // components cannot share an operation. The identity that can still be reused is the one
        // of a text run: a text run and a component creation under one OperationId name two objects.
        let mut reused = covered_snapshot();
        // The operation 36 at index 0 creates the root text; the run and the dataset share the
        // OperationId at index 1.
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let text_id = component_kernel.create_root_text(operation(0)).unwrap();
        let mut text = ProductionTextState::new(text_id);
        text.apply_operation(
            operation(1),
            &Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "a").unwrap(),
            ),
            &NoCausalContext,
        )
        .unwrap();
        reused.texts.insert(text_id, Arc::new(text));
        create_official(
            &mut component_kernel,
            "core.dataset",
            operation(1),
            vec![("columns", columns_value(&[("score", "int")]))],
            Vec::new(),
        );
        reused.component_kernel = component_kernel;
        assert_eq!(
            reused.validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::OperationIdentity,
            })
        );
    }

    #[test]
    fn validated_snapshot_rejects_reused_change_identity_and_quarantine_overlap() {
        let mut reused = covered_snapshot();
        let second_actor = actor("00000000000000000000000000000002");
        let reused_id = *reused.actor_clock.values().next().unwrap();
        reused.version.actor_max.insert(second_actor, 1);
        reused.actor_clock.insert((second_actor, 1), reused_id);
        assert_eq!(
            reused.validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::ChangeIdentityReuse,
            })
        );

        let mut overlap = covered_snapshot();
        overlap
            .quarantined
            .push(*overlap.actor_clock.values().next().unwrap());
        assert_eq!(
            overlap.validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::QuarantineOverlap,
            })
        );
    }

    #[test]
    fn decoded_snapshot_rejects_quarantine_overlap() {
        let mut snapshot = two_candidate_concurrent_snapshot();
        snapshot
            .quarantined
            .push(*snapshot.actor_clock.values().next().unwrap());
        let bytes = snapshot.snapshot_blob_bytes().unwrap();

        assert_eq!(
            Snapshot::decode_canonical(&bytes),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::QuarantineOverlap,
            })
        );
    }

    #[test]
    fn validated_snapshot_rejects_stale_same_actor_frontier_head() {
        let actor_id = actor("00000000000000000000000000000001");
        let first = ChangeId::from_bytes([1; 32]);
        let second = ChangeId::from_bytes([2; 32]);
        let mut snapshot = covered_snapshot();
        snapshot.version.actor_max.insert(actor_id, 2);
        snapshot.version.heads = [first].into_iter().collect();
        snapshot.actor_clock = [((actor_id, 1), first), ((actor_id, 2), second)]
            .into_iter()
            .collect();
        assert_eq!(
            snapshot.clone().validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::Frontier,
            })
        );
        snapshot.quarantined.push(second);
        assert_eq!(
            snapshot.validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::Frontier,
            })
        );
    }

    #[test]
    fn general_validator_reports_frontier_budget_before_resolving_heads() {
        // The general validator must answer the typed limit error even when the
        // heads are ALSO unresolvable, which is what proves the budget is
        // checked before head resolution rather than after. Resolving first
        // would answer Frontier here, and would scan O(heads x entries) with an
        // attacker-chosen head count. The decoded-topology path is covered by
        // snapshot_v2_frontier_head_boundary_is_exact_on_both_validators; this
        // test only exercises `validate`, because covered_snapshot() is a v1
        // snapshot and never reaches the decoded topology validator.
        let mut snapshot = covered_snapshot();
        snapshot.version.heads = (0..=MAX_FRONTIER_HEADS_V1)
            .map(|index| {
                let mut bytes = [0xAAu8; 32];
                bytes[0] = (index / 256) as u8;
                bytes[1] = (index % 256) as u8;
                ChangeId::from_bytes(bytes)
            })
            .collect();
        let over_budget = snapshot.version.heads.len();
        assert!(over_budget > MAX_FRONTIER_HEADS_V1);
        assert_eq!(
            snapshot.validate(),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::FrontierHeads,
                actual: over_budget as u64,
                maximum: MAX_FRONTIER_HEADS_V1 as u64,
            })
        );
    }

    #[test]
    fn both_validators_report_the_frontier_budget_even_when_more_is_wrong() {
        // Regression for a divergence the reorder itself could introduce: if
        // the two validators enforced the budget at different positions, an
        // input that is BOTH over budget and structurally invalid would answer
        // LimitExceeded on one path and ActorClock on the other. Both now check
        // the budget first, so both answer the limit.
        let mut snapshot = frontier_boundary_snapshot(MAX_FRONTIER_HEADS_V1 + 1);
        // An actor_max entry with no actor_clock rows fails the group walk.
        snapshot
            .version
            .actor_max
            .insert(ActorId::from_bytes([0xFF; 16]), 1);
        let expected = CollabError::LimitExceeded {
            limit: LimitKind::FrontierHeads,
            actual: (MAX_FRONTIER_HEADS_V1 + 1) as u64,
            maximum: MAX_FRONTIER_HEADS_V1 as u64,
        };
        let bytes = snapshot.clone().snapshot_blob_bytes().unwrap();
        assert_eq!(snapshot.validate(), Err(expected.clone()));
        assert_eq!(Snapshot::decode_canonical(&bytes), Err(expected));
    }

    #[test]
    fn named_snapshot_workspaces_report_typed_allocation_failure() {
        // Each hardened workspace carries its own resource name so an
        // allocation failure is attributable. Before this slice the general
        // validator's workspaces were infallible and would abort instead.
        // This pins the typed error shape for every name the slice introduced;
        // it does not prove which call site uses which name, and is not a
        // substitute for reading them.
        for resource in [
            "snapshot_accepted_ids",
            "snapshot_graph_remaining",
            "snapshot_graph_dependent_counts",
            "snapshot_graph_deps_by_index",
            "snapshot_graph_offsets",
            "snapshot_graph_cursors",
            "snapshot_graph_adjacency",
            "snapshot_graph_ready",
            "snapshot_unsorted_rejection_keys",
            "snapshot_resolved_head_clocks",
        ] {
            let result: Result<Vec<u64>> = try_vec_with_capacity(usize::MAX / 2, resource);
            assert_eq!(
                result.unwrap_err(),
                CollabError::AllocationFailed {
                    resource,
                    requested: u64::try_from(usize::MAX / 2).unwrap(),
                }
            );
        }
    }

    #[test]
    fn validated_snapshot_rejects_component_identity_and_key_drift() {
        // RM4.5 R2c: a component identity is derived from its creating operation (ADR-0022 rule
        // I1), so an envelope whose creating operation no longer derives its identity is
        // refused. The typed duplicate-identity case is unrepresentable: the store is keyed by
        // the identity.
        let blob = two_candidate_concurrent_snapshot()
            .snapshot_blob_bytes()
            .unwrap();
        let drifted = rebuild_blob_with_mutated_state(&blob, |state| {
            let envelope = dataset_envelope_mut(state);
            envelope[5] = identifier_cbor::operation_id_to_cbor(&operation(5));
        });
        assert_eq!(
            Snapshot::decode_canonical(&drifted),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidEnvelope
            ))
        );

        let mut key_drift = covered_snapshot();
        let keyed = key_drift
            .component_kernel
            .create_root_text(operation(0))
            .unwrap();
        key_drift.texts.insert(
            keyed,
            Arc::new(ProductionTextState::new(TextId::from_bytes([5; 16]))),
        );
        assert_eq!(
            key_drift.validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::ComponentKey,
            })
        );
    }

    #[test]
    fn validated_snapshot_rejects_dangling_and_invalid_views() {
        // RM4.5 R2c: a view whose source dataset does not exist is refused with the reference
        // class (ADR-0023 rule V1). A chart that names mistyped columns is no longer a snapshot
        // error: its columns are checked at projection (rule V2), so such a snapshot is admitted.
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let dataset = create_official(
            &mut component_kernel,
            "core.dataset",
            operation(0),
            vec![(
                "columns",
                columns_value(&[("name", "text"), ("score", "int")]),
            )],
            Vec::new(),
        );
        create_official(
            &mut component_kernel,
            "core.table-view",
            operation(1),
            Vec::new(),
            vec![("source", dataset)],
        );
        let blob = covered_snapshot_with(component_kernel.clone())
            .snapshot_blob_bytes()
            .unwrap();
        Snapshot::decode_canonical(&blob).expect("a view over its dataset is admitted");
        let dangling = rebuild_blob_with_mutated_state(&blob, |state| {
            let CborValue::Array(envelope) = component_envelope_mut(state, "core.table-view")
            else {
                panic!("an envelope is an array")
            };
            let CborValue::Map(references) = &mut envelope[9] else {
                panic!("references is a map")
            };
            let CborValue::Array(source) = &mut references[0].1 else {
                panic!("a reference is a pair")
            };
            source[1] = CborValue::Bytes(vec![0x7e; 16]);
        });
        assert_eq!(
            Snapshot::decode_canonical(&dangling),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidComponentReference
            ))
        );

        let mut invalid_chart = component_kernel;
        create_official(
            &mut invalid_chart,
            "core.chart-view",
            operation(2),
            vec![
                ("label_field", text_value("score")),
                ("value_field", text_value("name")),
            ],
            vec![("source", dataset)],
        );
        covered_snapshot_with(invalid_chart)
            .validate()
            .expect("rule V2: the column types of a chart are checked at projection");
    }

    #[test]
    fn validated_snapshot_rejects_invalid_anchor_and_operation_identity() {
        let mut invalid_anchor = covered_snapshot();
        let text_id = with_root_text(&mut invalid_anchor, operation(0));
        let anchor = TextAnchor {
            text_id,
            left: AtomRef::Start,
            right: AtomRef::Atom(AtomId::new(operation(9), 0)),
            association: AnchorAssociation::AfterConcurrent,
        };
        let derived_comment = collab_history::comment_id_for_create(operation(1)).unwrap();
        invalid_anchor.comments.insert(
            derived_comment,
            Arc::new(
                CommentThread::new(
                    derived_comment,
                    operation(1),
                    TextRange {
                        start: anchor,
                        end: anchor,
                    },
                    vec![(operation(1), CommentStatus::Open)],
                    vec![(
                        operation(1),
                        CommentMessage {
                            author: MetadataValue::Text("reviewer".into()),
                            body: "note".into(),
                        },
                    )],
                    None,
                    MetadataValue::Text("reviewer".into()),
                )
                .unwrap(),
            ),
        );
        assert_eq!(
            invalid_anchor.validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::Anchor,
            })
        );

        // RM4.5 R2c: a dataset whose creating operation is not covered by the actor clock is
        // refused. The register of its `columns` holds that operation as a candidate, so the
        // state builder refuses it with the envelope class before the identity scan runs.
        let mut uncovered_kernel = kernel::ComponentKernelMetadata::default();
        create_official(
            &mut uncovered_kernel,
            "core.dataset",
            OperationId::new(actor("00000000000000000000000000000001"), 2, 0).unwrap(),
            vec![("columns", columns_value(&[("name", "text")]))],
            Vec::new(),
        );
        assert_eq!(
            covered_snapshot_with(uncovered_kernel).validate(),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidEnvelope
            ))
        );

        let mut oversized_kernel = kernel::ComponentKernelMetadata::default();
        create_official(
            &mut oversized_kernel,
            "core.dataset",
            OperationId::new(
                actor("00000000000000000000000000000001"),
                1,
                MAX_OPERATIONS_PER_CHANGE_V1 as u32,
            )
            .unwrap(),
            vec![("columns", columns_value(&[("name", "text")]))],
            Vec::new(),
        );
        assert_eq!(
            covered_snapshot_with(oversized_kernel).validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::OperationIdentity,
            })
        );
    }

    /// A snapshot holding one root text (created by operation 0) and one comment thread on it
    /// whose single message and status candidate are `creating`, under the identity `comment_id`.
    fn snapshot_with_comment(creating: OperationId, comment_id: CommentId) -> Snapshot {
        let mut snapshot = covered_snapshot();
        let text_id = with_root_text(&mut snapshot, operation(0));
        let anchor = TextAnchor {
            text_id,
            left: AtomRef::Start,
            right: AtomRef::End,
            association: AnchorAssociation::BeforeConcurrent,
        };
        snapshot.comments.insert(
            comment_id,
            Arc::new(
                CommentThread::new(
                    comment_id,
                    creating,
                    TextRange {
                        start: anchor,
                        end: anchor,
                    },
                    vec![(creating, CommentStatus::Open)],
                    vec![(
                        creating,
                        CommentMessage {
                            author: MetadataValue::Text("reviewer".into()),
                            body: "note".into(),
                        },
                    )],
                    None,
                    MetadataValue::Text("reviewer".into()),
                )
                .unwrap(),
            ),
        );
        snapshot
    }

    #[test]
    fn comment_admission_follows_rule_k7() {
        // A thread whose identity is derived from its message and whose operation is covered.
        let creating = operation(1);
        let derived = collab_history::comment_id_for_create(creating).unwrap();
        snapshot_with_comment(creating, derived)
            .validate()
            .expect("a derived, covered comment thread is valid");

        // An identity that no message of the thread derives.
        assert_eq!(
            snapshot_with_comment(creating, CommentId::from_bytes([14; 16])).validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::ComponentKey,
            })
        );

        // A creating operation that the actor clock does not cover.
        let uncovered = OperationId::new(actor("000000000000000000000000000000ee"), 1, 0).unwrap();
        assert_eq!(
            snapshot_with_comment(
                uncovered,
                collab_history::comment_id_for_create(uncovered).unwrap()
            )
            .validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::OperationIdentity,
            })
        );

        // One operation recorded by two threads.
        let second = operation(2);
        let mut shared = snapshot_with_comment(creating, derived);
        let first_thread = shared.comments.get(&derived).unwrap().clone();
        let second_id = collab_history::comment_id_for_create(second).unwrap();
        shared.comments.insert(
            second_id,
            Arc::new(
                CommentThread::new(
                    second_id,
                    second,
                    *first_thread.anchor(),
                    vec![(second, CommentStatus::Open)],
                    vec![
                        (creating, first_thread.messages()[0].1.clone()),
                        (second, first_thread.messages()[0].1.clone()),
                    ],
                    None,
                    MetadataValue::Text("reviewer".into()),
                )
                .unwrap(),
            ),
        );
        assert_eq!(
            shared.validate(),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::OperationIdentity,
            })
        );
    }

    /// A covered snapshot over the given first changes `(actor, change, direct dependencies)`.
    /// The heads are the changes that no other change depends on.
    fn snapshot_over(changes: &[(ActorId, ChangeId, Vec<ChangeId>)]) -> Snapshot {
        let mut snapshot = covered_snapshot();
        let depended: BTreeSet<ChangeId> = changes
            .iter()
            .flat_map(|(_, _, dependencies)| dependencies.iter().copied())
            .collect();
        snapshot.version = Version {
            actor_max: changes.iter().map(|(actor, _, _)| (*actor, 1)).collect(),
            heads: changes
                .iter()
                .map(|(_, change, _)| *change)
                .filter(|change| !depended.contains(change))
                .collect(),
        };
        snapshot.actor_clock = changes
            .iter()
            .map(|(actor, change, _)| ((*actor, 1), *change))
            .collect::<BTreeMap<_, _>>()
            .into();
        snapshot.actor_dependencies = changes
            .iter()
            .map(|(_, change, dependencies)| (*change, dependencies.iter().copied().collect()))
            .collect::<BTreeMap<ChangeId, BTreeSet<ChangeId>>>()
            .into();
        snapshot
    }

    /// Inserts a thread on the whole of `text_id`, created by `creating`, with the given status
    /// candidates and message operations (each with the same message). Lists must be ascending.
    fn insert_thread(
        snapshot: &mut Snapshot,
        text_id: TextId,
        creating: OperationId,
        status: Vec<(OperationId, CommentStatus)>,
        message_operations: Vec<OperationId>,
    ) {
        let anchor = TextAnchor {
            text_id,
            left: AtomRef::Start,
            right: AtomRef::End,
            association: AnchorAssociation::BeforeConcurrent,
        };
        let comment_id = collab_history::comment_id_for_create(creating).unwrap();
        let message = CommentMessage {
            author: MetadataValue::Text("reviewer".into()),
            body: "note".into(),
        };
        snapshot.comments.insert(
            comment_id,
            Arc::new(
                CommentThread::new(
                    comment_id,
                    creating,
                    TextRange {
                        start: anchor,
                        end: anchor,
                    },
                    status,
                    message_operations
                        .into_iter()
                        .map(|operation| (operation, message.clone()))
                        .collect(),
                    None,
                    MetadataValue::Text("reviewer".into()),
                )
                .unwrap(),
            ),
        );
    }

    #[test]
    fn comment_admission_follows_the_causal_history_of_the_snapshot() {
        // Change A (actor 1) creates the text (operation 0) and the thread (operation 1).
        // Changes B (actor 2) and C (actor 3) follow A and are concurrent with each other.
        // Change D (actor 4) is concurrent with all of them.
        let actor_of = |digit: u8| actor(&format!("{:032x}", digit));
        let (a, b, c, d) = (
            ChangeId::from_bytes([7; 32]),
            ChangeId::from_bytes([8; 32]),
            ChangeId::from_bytes([9; 32]),
            ChangeId::from_bytes([10; 32]),
        );
        let history = || {
            snapshot_over(&[
                (actor_of(1), a, vec![]),
                (actor_of(2), b, vec![a]),
                (actor_of(3), c, vec![a]),
                (actor_of(4), d, vec![]),
            ])
        };
        let op = |digit: u8, index: u32| OperationId::new(actor_of(digit), 1, index).unwrap();
        let create = op(1, 1);
        let invalid = |invariant| Err(CollabError::InvalidSnapshot { invariant });

        // Valid: two concurrent status writes that follow the thread, and a reply that follows it.
        let mut valid = history();
        let text_id = with_root_text(&mut valid, op(1, 0));
        insert_thread(
            &mut valid,
            text_id,
            create,
            vec![
                (op(2, 0), CommentStatus::Resolved),
                (op(3, 0), CommentStatus::Open),
            ],
            vec![create, op(2, 1)],
        );
        valid
            .validate()
            .expect("a thread consistent with the causal history is valid");

        // Rule K7 (R1): the creating candidate and a status write that follows it are comparable.
        let mut comparable = history();
        let text_id = with_root_text(&mut comparable, op(1, 0));
        insert_thread(
            &mut comparable,
            text_id,
            create,
            vec![
                (create, CommentStatus::Open),
                (op(2, 0), CommentStatus::Resolved),
            ],
            vec![create],
        );
        assert_eq!(
            comparable.validate(),
            invalid(SnapshotInvariant::OperationIdentity)
        );

        // Rule K5: a reply of change D, which does not follow the thread.
        let mut stray_reply = history();
        let text_id = with_root_text(&mut stray_reply, op(1, 0));
        insert_thread(
            &mut stray_reply,
            text_id,
            create,
            vec![(create, CommentStatus::Open)],
            vec![create, op(4, 0)],
        );
        assert_eq!(
            stray_reply.validate(),
            invalid(SnapshotInvariant::OperationIdentity)
        );

        // Rule K5: a status write of change D, which does not follow the thread.
        let mut stray_status = history();
        let text_id = with_root_text(&mut stray_status, op(1, 0));
        insert_thread(
            &mut stray_status,
            text_id,
            create,
            vec![(op(4, 0), CommentStatus::Resolved)],
            vec![create],
        );
        assert_eq!(
            stray_status.validate(),
            invalid(SnapshotInvariant::OperationIdentity)
        );

        // Rule O1a: the text is created by change D, which the thread's creation does not follow.
        let mut early_thread = history();
        let text_id = with_root_text(&mut early_thread, op(4, 0));
        insert_thread(
            &mut early_thread,
            text_id,
            create,
            vec![(create, CommentStatus::Open)],
            vec![create],
        );
        assert_eq!(
            early_thread.validate(),
            invalid(SnapshotInvariant::TextOwnership)
        );
    }

    #[test]
    fn an_underived_comment_identity_is_reported_before_any_other_comment_fault() {
        // The decoder checks the derived identity while it decodes a thread, so `validate` checks it
        // first as well: a snapshot with two faults reports `component_key` on both paths.
        let underived = CommentId::from_bytes([14; 16]);
        let component_key = Err(CollabError::InvalidSnapshot {
            invariant: SnapshotInvariant::ComponentKey,
        });

        // An underived identity and an operation that the actor clock does not cover.
        let uncovered = OperationId::new(actor("000000000000000000000000000000ee"), 1, 0).unwrap();
        assert_eq!(
            snapshot_with_comment(uncovered, underived).validate(),
            component_key
        );

        // An underived identity and an anchor on a text that the snapshot does not hold.
        let mut unknown_text = snapshot_with_comment(operation(1), underived);
        let thread = unknown_text.comments.get(&underived).unwrap().clone();
        let mut anchor = thread.anchor().start;
        anchor.text_id = TextId::from_bytes([0x5b; 16]);
        unknown_text.comments.insert(
            underived,
            Arc::new(
                CommentThread::new(
                    underived,
                    thread.creating_operation(),
                    TextRange {
                        start: anchor,
                        end: anchor,
                    },
                    vec![(operation(1), CommentStatus::Open)],
                    thread.messages().to_vec(),
                    None,
                    MetadataValue::Text("reviewer".into()),
                )
                .unwrap(),
            ),
        );
        assert_eq!(unknown_text.validate(), component_key);
    }

    fn two_candidate_concurrent_snapshot() -> Snapshot {
        two_candidate_concurrent_snapshot_with_kernel(kernel::ComponentKernelMetadata::default())
    }

    fn two_candidate_concurrent_snapshot_with_kernel(
        mut component_kernel: kernel::ComponentKernelMetadata,
    ) -> Snapshot {
        // RM4.5 review fix F2 (rule O1 at snapshot admission): the dataset is created by the first
        // change of actor one, and the two concurrent writers observe it: the second change of
        // actor one and the first change of actor two both depend on the creating change, and
        // neither depends on the other.
        let actor_one = actor("00000000000000000000000000000001");
        let actor_two = actor("00000000000000000000000000000002");
        let first_change = ChangeId::from_bytes([1; 32]);
        let second_change = ChangeId::from_bytes([2; 32]);
        let third_change = ChangeId::from_bytes([3; 32]);
        let dataset = create_official(
            &mut component_kernel,
            "core.dataset",
            OperationId::new(actor_one, 1, 0).unwrap(),
            vec![("columns", columns_value(&[("score", "int")]))],
            Vec::new(),
        );
        for (at, value) in [
            (OperationId::new(actor_one, 2, 0).unwrap(), 1),
            (OperationId::new(actor_two, 1, 0).unwrap(), 2),
        ] {
            write_cell(
                &mut component_kernel,
                dataset,
                at,
                "row",
                "score",
                CanonicalValue::Int(value),
            );
        }
        Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version {
                actor_max: BTreeMap::from([(actor_one, 2), (actor_two, 1)]),
                heads: BTreeSet::from([second_change, third_change]),
            },
            actor_clock: BTreeMap::from([
                ((actor_one, 1), first_change),
                ((actor_two, 1), second_change),
                ((actor_one, 2), third_change),
            ])
            .into(),
            actor_dependencies: BTreeMap::from([
                (first_change, BTreeSet::new()),
                (second_change, BTreeSet::from([first_change])),
                (third_change, BTreeSet::from([first_change])),
            ])
            .into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel,
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        }
    }

    #[test]
    fn decoded_snapshot_primes_caches_with_exact_input_bytes() {
        let snapshot = two_candidate_concurrent_snapshot();
        let blob = snapshot.snapshot_blob_bytes().unwrap();
        let state = snapshot.canonical_state_bytes().unwrap();
        let expected_hash = snapshot.state_hash().unwrap();

        let decoded = Snapshot::decode_canonical(&blob).unwrap();
        assert_eq!(decoded.snapshot_blob_bytes().unwrap(), blob);
        assert_eq!(decoded.canonical_state_bytes().unwrap(), state);
        assert_eq!(decoded.state_hash().unwrap(), expected_hash);
        assert_eq!(
            decoded.state_hash().unwrap(),
            state_hash_for_bytes(&state).unwrap()
        );
        // Repeated reads stay byte-stable.
        assert_eq!(decoded.snapshot_blob_bytes().unwrap(), blob);
        assert_eq!(decoded.canonical_state_bytes().unwrap(), state);
    }

    #[test]
    fn snapshot_rehydrates_candidate_sources() {
        // RM4.5 R2c: a generic register carries OperationIds only, and the causal relation of its
        // candidates is derived from the actor clock and the dependencies at admission, so there
        // is no resident candidate source to rehydrate. The decoded snapshot holds the same two
        // concurrent candidates and re-encodes to the same bytes and hashes.
        let snapshot = two_candidate_concurrent_snapshot();
        let state_bytes = snapshot.canonical_state_bytes().unwrap();
        let blob_bytes = snapshot.snapshot_blob_bytes().unwrap();
        let state_hash = snapshot.state_hash().unwrap();
        let blob_hash = snapshot.snapshot_blob_hash().unwrap();

        let decoded = Snapshot::decode_canonical(&blob_bytes).unwrap();
        let candidates: Vec<usize> = decoded
            .component_kernel()
            .generic_components()
            .filter_map(|component| match component.fields().get("cells") {
                Some(kernel::GenericFieldState::Map(entries)) => Some(
                    entries
                        .values()
                        .map(|register| register.candidate_count())
                        .sum(),
                ),
                _ => None,
            })
            .collect();
        assert_eq!(candidates, vec![2]);
        assert_eq!(decoded.canonical_state_bytes().unwrap(), state_bytes);
        assert_eq!(decoded.snapshot_blob_bytes().unwrap(), blob_bytes);
        assert_eq!(decoded.state_hash().unwrap(), state_hash);
        assert_eq!(decoded.snapshot_blob_hash().unwrap(), blob_hash);
    }

    #[test]
    fn direct_snapshot_validation_rechecks_candidate_sources() {
        // RM4.5 R2c: the typed candidate sources are gone, so the direct check that remains is the
        // one of the registers themselves: a snapshot built in memory (not decoded) is refused by
        // `validate` when a candidate is not covered by its actor clock, and when two candidates
        // are comparable in its dependency graph (ADR-0022 rule R1).
        let mut snapshot = two_candidate_concurrent_snapshot();
        let first_change = ChangeId::from_bytes([1; 32]);
        let second_change = ChangeId::from_bytes([2; 32]);
        let third_change = ChangeId::from_bytes([3; 32]);
        snapshot
            .clone()
            .validate()
            .expect("the concurrent fixture is valid");
        snapshot.actor_dependencies = BTreeMap::from([
            (first_change, BTreeSet::new()),
            (third_change, BTreeSet::from([first_change])),
            (second_change, BTreeSet::from([third_change])),
        ])
        .into();
        snapshot.version.heads = BTreeSet::from([second_change]);
        assert_eq!(
            snapshot.validate(),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidEnvelope
            )),
            "the second candidate now depends on the change of the first candidate"
        );
    }

    #[test]
    fn actor_clock_source_resolver_falls_back_for_non_monotonic_candidates() {
        // RM4.5 R2c: the resolver of resident candidate sources is gone. Its job, answering the
        // causal relation of candidate operations that arrive in any order, is done by the
        // snapshot happens-before that the register admission uses; the same lookups are
        // asserted on it.
        let actor_one = actor("00000000000000000000000000000001");
        let actor_two = actor("00000000000000000000000000000002");
        let (c1, c2, c3, c4) = (
            ChangeId::from_bytes([1; 32]),
            ChangeId::from_bytes([2; 32]),
            ChangeId::from_bytes([3; 32]),
            ChangeId::from_bytes([4; 32]),
        );
        let clock = BTreeMap::from([
            ((actor_one, 1), c1),
            ((actor_one, 2), c2),
            ((actor_two, 1), c3),
            ((actor_two, 2), c4),
        ]);
        let dependencies = BTreeMap::from([
            (c1, BTreeSet::new()),
            (c2, BTreeSet::from([c1])),
            (c3, BTreeSet::new()),
            (c4, BTreeSet::from([c2, c3])),
        ]);
        let op = |actor_id, sequence| OperationId::new(actor_id, sequence, 0).unwrap();
        let before = |candidate, current| {
            kernel::snapshot_happens_before(&clock, &dependencies, candidate, current)
        };
        // Queries in a non-monotonic order, over one actor chain and across actors.
        assert!(!before(op(actor_one, 2), op(actor_one, 1)));
        assert!(before(op(actor_one, 1), op(actor_one, 2)));
        assert!(!before(op(actor_two, 1), op(actor_one, 2)));
        assert!(before(op(actor_one, 1), op(actor_two, 2)));
        assert!(before(op(actor_two, 1), op(actor_two, 2)));
        assert!(!before(op(actor_one, 1), op(actor_two, 1)));
        assert!(!before(op(actor_two, 3), op(actor_one, 2)));
        assert!(!before(op(actor_one, 2), op(actor_two, 3)));
    }

    #[test]
    fn workspace_allocation_failure_is_a_typed_error() {
        let result: Result<Vec<u64>> = try_vec_with_capacity(usize::MAX / 2, "test_workspace");
        match result {
            Err(CollabError::AllocationFailed {
                resource,
                requested,
            }) => {
                assert_eq!(resource, "test_workspace");
                assert_eq!(requested, u64::try_from(usize::MAX / 2).unwrap());
            }
            other => panic!("expected AllocationFailed, got {other:?}"),
        }
    }

    #[test]
    fn snapshot_singleton_fast_path_still_rejects_uncovered_candidate_identity() {
        // RM4.5 R2c: a register with one candidate that no actor-clock entry covers is refused
        // with the envelope class, whatever the other registers of the dataset hold.
        let actor_one = actor("00000000000000000000000000000001");
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let dataset = create_official(
            &mut component_kernel,
            "core.dataset",
            OperationId::new(actor_one, 1, 0).unwrap(),
            vec![("columns", columns_value(&[("score", "int")]))],
            Vec::new(),
        );
        write_cell(
            &mut component_kernel,
            dataset,
            OperationId::new(actor("000000000000000000000000000000aa"), 1, 0).unwrap(),
            "row",
            "score",
            CanonicalValue::Int(1),
        );
        write_cell(
            &mut component_kernel,
            dataset,
            OperationId::new(actor("00000000000000000000000000000002"), 1, 0).unwrap(),
            "row-2",
            "score",
            CanonicalValue::Int(2),
        );
        let snapshot = two_candidate_concurrent_snapshot_with_components(component_kernel);
        assert_eq!(
            snapshot.validate(),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidEnvelope
            ))
        );
    }

    /// The fixture clock of `two_candidate_concurrent_snapshot` over a given kernel.
    fn two_candidate_concurrent_snapshot_with_components(
        component_kernel: kernel::ComponentKernelMetadata,
    ) -> Snapshot {
        let mut snapshot = two_candidate_concurrent_snapshot();
        snapshot.component_kernel = component_kernel;
        snapshot
    }

    #[test]
    fn snapshot_rejects_comparable_pair_among_many_singleton_registers() {
        // RM4.5 R2c: one register holds a comparable pair, (actor, 1, 1) before (actor, 2, 0),
        // among registers that hold one candidate each; the envelope class refuses it.
        let actor_id = actor("00000000000000000000000000000001");
        let first_change = ChangeId::from_bytes([1; 32]);
        let second_change = ChangeId::from_bytes([2; 32]);
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let dataset = create_official(
            &mut component_kernel,
            "core.dataset",
            OperationId::new(actor_id, 1, 0).unwrap(),
            vec![("columns", columns_value(&[("score", "int")]))],
            Vec::new(),
        );
        for (at, value) in [
            (OperationId::new(actor_id, 1, 1).unwrap(), 1),
            (OperationId::new(actor_id, 2, 0).unwrap(), 2),
        ] {
            write_cell(
                &mut component_kernel,
                dataset,
                at,
                "conflict",
                "score",
                CanonicalValue::Int(value),
            );
        }
        for index in 0..8u32 {
            write_cell(
                &mut component_kernel,
                dataset,
                OperationId::new(actor_id, 2, index + 1).unwrap(),
                &format!("singleton-{index}"),
                "score",
                CanonicalValue::Int(i128::from(index)),
            );
        }
        let snapshot = Snapshot {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            version: Version {
                actor_max: BTreeMap::from([(actor_id, 2)]),
                heads: BTreeSet::from([second_change]),
            },
            actor_clock: BTreeMap::from([
                ((actor_id, 1), first_change),
                ((actor_id, 2), second_change),
            ])
            .into(),
            actor_dependencies: BTreeMap::from([
                (first_change, BTreeSet::new()),
                (second_change, BTreeSet::from([first_change])),
            ])
            .into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel,
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };
        assert_eq!(
            snapshot.validate(),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidEnvelope
            ))
        );
    }

    /// The register rows of the first dataset envelope in a canonical state:
    /// `components[i][6]["registers"]`.
    /// The component array of a canonical state.
    fn components_mut(state: &mut CborValue) -> &mut Vec<CborValue> {
        let CborValue::Map(fields) = state else {
            panic!("canonical state must be a map");
        };
        let (_, CborValue::Array(components)) = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("components".into()))
            .expect("components field")
        else {
            panic!("components must be an array");
        };
        components
    }

    /// The envelope of the first component of definition `type_id` in a canonical state:
    /// `components[i]`.
    fn component_envelope_mut<'a>(state: &'a mut CborValue, type_id: &str) -> &'a mut CborValue {
        let CborValue::Map(fields) = state else {
            panic!("canonical state must be a map");
        };
        let (_, CborValue::Array(components)) = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("components".into()))
            .expect("components field")
        else {
            panic!("components must be an array");
        };
        components
            .iter_mut()
            .find(|component| match component {
                CborValue::Array(envelope) => envelope[2] == CborValue::Text(type_id.into()),
                _ => false,
            })
            .expect("component envelope")
    }

    /// The envelope items of the first dataset component in a canonical state.
    fn dataset_envelope_mut(state: &mut CborValue) -> &mut Vec<CborValue> {
        let CborValue::Array(envelope) = component_envelope_mut(state, "core.dataset") else {
            panic!("an envelope is an array");
        };
        envelope
    }

    /// The register of cell `(row, field)` of the first dataset: `cells[hex key]`.
    fn dataset_cell_register_mut<'a>(
        state: &'a mut CborValue,
        row: &str,
        field: &str,
    ) -> &'a mut CborValue {
        let key = kernel::dataset_cell_key(row, field).unwrap();
        let envelope = dataset_envelope_mut(state);
        let CborValue::Map(durable_state) = &mut envelope[7] else {
            panic!("durable state must be a map");
        };
        let (_, CborValue::Map(cells)) = durable_state
            .iter_mut()
            .find(|(name, _)| name == &CborValue::Text("cells".into()))
            .expect("cells field")
        else {
            panic!("cells must be a map");
        };
        &mut cells
            .iter_mut()
            .find(|(name, _)| name == &CborValue::Text(key.clone()))
            .expect("cell register")
            .1
    }

    fn rebuild_blob_with_mutated_state(
        blob: &[u8],
        mutate_state: impl FnOnce(&mut CborValue),
    ) -> Vec<u8> {
        let CborValue::Map(mut fields) = collab_codec::decode_canonical(blob).unwrap() else {
            panic!("snapshot-v2 must be a map");
        };
        let state_entry = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("canonical_state".into()))
            .expect("canonical_state field");
        let CborValue::Bytes(state_bytes) = &state_entry.1 else {
            panic!("canonical_state must be a byte string");
        };
        let mut state = collab_codec::decode_canonical(state_bytes).unwrap();
        mutate_state(&mut state);
        state_entry.1 = CborValue::Bytes(encode(&state).unwrap());
        encode(&CborValue::Map(fields)).unwrap()
    }

    /// A snapshot of one root text: the operation 36 at index 0 creates it and an insert at index 1
    /// fills it, both of the one change of actor 1 (ADR-0022 decision 2.3, RT1).
    fn root_text_snapshot() -> Snapshot {
        let mut snapshot = covered_snapshot();
        let text_id = with_root_text(&mut snapshot, operation(0));
        let mut text = ProductionTextState::new(text_id);
        text.apply_operation(
            operation(1),
            &Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").unwrap(),
            ),
            &NoCausalContext,
        )
        .unwrap();
        snapshot.texts.insert(text_id, Arc::new(text));
        snapshot
    }

    #[test]
    fn root_binding_with_another_derivation_is_an_ownership_conflict() {
        // The text identity of a root binding is the derivation of its creating operation. A
        // binding that keeps the operation but names another identity is refused, and so is one
        // that keeps the identity but names another operation.
        let snapshot = root_text_snapshot();
        let blob = snapshot.snapshot_blob_bytes().unwrap();
        Snapshot::decode_canonical(&blob).expect("the control snapshot decodes");
        let wrong_identity = rebuild_blob_with_mutated_state(&blob, |state| {
            let CborValue::Map(entries) = state else {
                panic!("state is a map")
            };
            let (_, roots) = entries
                .iter_mut()
                .find(|(key, _)| key == &CborValue::Text("root_owned_resources".into()))
                .unwrap();
            let CborValue::Array(roots) = roots else {
                panic!("roots are an array")
            };
            let CborValue::Array(binding) = &mut roots[0] else {
                panic!("a binding is an array")
            };
            binding[1] = CborValue::Bytes(vec![7; 16]);
        });
        assert_eq!(
            Snapshot::decode_canonical(&wrong_identity),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::OwnershipConflict
            ))
        );
        let wrong_operation = rebuild_blob_with_mutated_state(&blob, |state| {
            let CborValue::Map(entries) = state else {
                panic!("state is a map")
            };
            let (_, roots) = entries
                .iter_mut()
                .find(|(key, _)| key == &CborValue::Text("root_owned_resources".into()))
                .unwrap();
            let CborValue::Array(roots) = roots else {
                panic!("roots are an array")
            };
            let CborValue::Array(binding) = &mut roots[0] else {
                panic!("a binding is an array")
            };
            binding[2] = identifier_cbor::operation_id_to_cbor(&operation(5));
        });
        assert_eq!(
            Snapshot::decode_canonical(&wrong_operation),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::OwnershipConflict
            ))
        );
    }

    #[test]
    fn root_binding_creator_outside_the_actor_clock_is_refused() {
        // The creator of a root text is part of the accepted history that the actor clock records
        // (the same coverage as the provenance of a registry entry, rule R-i). Actor 2 is not in
        // the clock, on the decode path and on the in-memory validation path.
        let mut snapshot = covered_snapshot();
        let outsider = OperationId::new(actor("00000000000000000000000000000002"), 1, 0).unwrap();
        with_root_text(&mut snapshot, outsider);
        let expected = Err(CollabError::InvalidSnapshot {
            invariant: SnapshotInvariant::OperationIdentity,
        });
        assert_eq!(snapshot.clone().validate().map(|_| ()), expected);
        let blob = snapshot.snapshot_blob_bytes().unwrap();
        assert_eq!(Snapshot::decode_canonical(&blob).map(|_| ()), expected);
    }

    #[test]
    fn text_run_before_its_creator_is_refused_at_admission() {
        // Rule O1a for texts (ADR-0022 decision 2.3): every run and mark of a text happens after
        // the creator of the text. Here the creator sits at index 1 and the run at index 0 of one
        // change, so the run is not after it.
        let mut snapshot = covered_snapshot();
        let text_id = snapshot
            .component_kernel
            .create_root_text(operation(1))
            .unwrap();
        let mut text = ProductionTextState::new(text_id);
        text.apply_operation(
            operation(0),
            &Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").unwrap(),
            ),
            &NoCausalContext,
        )
        .unwrap();
        snapshot.texts.insert(text_id, Arc::new(text));
        let blob = snapshot.snapshot_blob_bytes().unwrap();
        assert_eq!(
            Snapshot::decode_canonical(&blob).map(|_| ()),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::TextOwnership,
            })
        );
        // The ordered control decodes.
        Snapshot::decode_canonical(&root_text_snapshot().snapshot_blob_bytes().unwrap())
            .expect("the ordered snapshot decodes");
    }

    #[test]
    fn in_memory_validate_applies_rule_o1a() {
        // RM4.6 P2, ADR-0022 decision 2.3 rule T7(c): the in-memory validation refuses a run that
        // is not after the creator of its text, as the canonical-bytes admission does. The creator
        // sits at index 1 and the run at index 0 of one change.
        let mut snapshot = covered_snapshot();
        let text_id = snapshot
            .component_kernel
            .create_root_text(operation(1))
            .unwrap();
        let mut text = ProductionTextState::new(text_id);
        text.apply_operation(
            operation(0),
            &Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").unwrap(),
            ),
            &NoCausalContext,
        )
        .unwrap();
        snapshot.texts.insert(text_id, Arc::new(text));
        assert_eq!(
            snapshot.clone().validate().map(|_| ()),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::TextOwnership,
            })
        );
        root_text_snapshot()
            .validate()
            .expect("the ordered control validates");
    }

    #[test]
    fn a_text_without_an_owner_or_an_owner_without_a_text_is_an_ownership_conflict() {
        let ownership = Err(CollabError::ComponentKernel(
            collab_types::ComponentKernelError::OwnershipConflict,
        ));
        // A text that neither a root binding nor a component owns: no implicit root ownership.
        let mut orphan = covered_snapshot();
        let text_id = TextId::from_bytes([40; 16]);
        orphan
            .texts
            .insert(text_id, Arc::new(ProductionTextState::new(text_id)));
        assert_eq!(orphan.validate().map(|_| ()), ownership);
        // A root binding whose text has no state.
        let mut stateless = covered_snapshot();
        stateless
            .component_kernel
            .create_root_text(operation(0))
            .unwrap();
        assert_eq!(stateless.validate().map(|_| ()), ownership);
        // Both at once cannot hide each other.
        let mut both = root_text_snapshot();
        both.texts.insert(
            TextId::from_bytes([41; 16]),
            Arc::new(ProductionTextState::new(TextId::from_bytes([41; 16]))),
        );
        assert_eq!(both.validate().map(|_| ()), ownership);
        // The control: one binding, one text.
        root_text_snapshot()
            .validate()
            .expect("the control is valid");
    }

    #[test]
    fn snapshot_rejects_reordered_nested_dataset_register_rows() {
        // RM4.5 R2c: the cells of a dataset are the entries of one canonical map, whose order the
        // encoder fixes, so the reorderable sequence of a state is its component array. Two
        // datasets in swapped order are refused by the exact canonical-byte gate, and a repeated
        // envelope is refused as a duplicate identity.
        let actor_one = actor("00000000000000000000000000000001");
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        for index in 0..3u32 {
            let dataset = create_official(
                &mut component_kernel,
                "core.dataset",
                OperationId::new(actor_one, 1, index).unwrap(),
                vec![("columns", columns_value(&[("score", "int")]))],
                Vec::new(),
            );
            write_cell(
                &mut component_kernel,
                dataset,
                OperationId::new(actor_one, 1, index + 10).unwrap(),
                "row",
                "score",
                CanonicalValue::Int(i128::from(index)),
            );
        }
        let snapshot = covered_snapshot_with(component_kernel);
        let blob = snapshot.snapshot_blob_bytes().unwrap();
        Snapshot::decode_canonical(&blob).expect("the fixture is canonical");

        let mutated = rebuild_blob_with_mutated_state(&blob, |state| {
            components_mut(state).swap(0, 1);
        });
        assert_eq!(
            Snapshot::decode_canonical(&mutated),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::CanonicalCache,
            })
        );

        let duplicate = rebuild_blob_with_mutated_state(&blob, |state| {
            let components = components_mut(state);
            components.push(components[0].clone());
        });
        assert_eq!(
            Snapshot::decode_canonical(&duplicate),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidEnvelope
            ))
        );
    }

    #[test]
    fn snapshot_rejects_unsorted_register_candidates() {
        // RM4.5 R2c: the candidates of a cell register are sorted by OperationId (ADR-0022 rule
        // R1); two concurrent candidates in reverse order are refused with the envelope class.
        let blob = two_candidate_concurrent_snapshot()
            .snapshot_blob_bytes()
            .unwrap();
        let mutated = rebuild_blob_with_mutated_state(&blob, |state| {
            let CborValue::Array(candidates) = dataset_cell_register_mut(state, "row", "score")
            else {
                panic!("a register is an array of candidates");
            };
            assert_eq!(candidates.len(), 2);
            candidates.swap(0, 1);
        });
        assert_eq!(
            Snapshot::decode_canonical(&mutated),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidEnvelope
            ))
        );
    }

    #[test]
    fn snapshot_reports_duplicate_identity_for_nonadjacent_duplicate_clock_keys() {
        let blob = two_candidate_concurrent_snapshot()
            .snapshot_blob_bytes()
            .unwrap();
        let CborValue::Map(mut fields) = collab_codec::decode_canonical(&blob).unwrap() else {
            panic!("snapshot-v2 must be a map");
        };
        let (_, actor_clock_val) = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("actor_clock".into()))
            .expect("actor clock field");
        let mut entries = test_clock_cbor::expand_actor_clock_cbor(actor_clock_val);
        assert_eq!(entries.len(), 3, "the fixture clock holds three changes");
        // Re-add actor one's key after actor two with a fresh change id: a
        // non-adjacent duplicate (actor, sequence) key.
        let CborValue::Array(first_entry) = &entries[0] else {
            panic!("actor clock entry must be an array");
        };
        let mut duplicate = first_entry.clone();
        duplicate[2] = CborValue::bytes_inline(&[9; 32]);
        duplicate[3] = CborValue::Array(Vec::new());
        entries.push(CborValue::Array(duplicate));
        *actor_clock_val = test_clock_cbor::pack_actor_clock_cbor(&entries);
        assert!(matches!(
            Snapshot::decode_canonical(&encode(&CborValue::Map(fields)).unwrap()),
            Err(CollabError::Structural(_))
        ));
    }

    fn kernel_empty_snapshot() -> Snapshot {
        Snapshot::from_parts(
            DocumentId::from_bytes([1; 16]),
            ScopeId::from_bytes([0; 16]),
            &ChangeGraph::default(),
            SnapshotMaterializedRefs {
                texts: &BTreeMap::new(),
                comments: &BTreeMap::new(),
            },
            kernel::ComponentKernelMetadata::default(),
        )
    }

    fn mutate_kernel_blob(
        snapshot: &Snapshot,
        edit: impl FnOnce(&mut BTreeMap<String, CborValue>),
    ) -> Vec<u8> {
        let mut wrapper = map_fields(
            collab_codec::decode_canonical(&snapshot.snapshot_blob_bytes().unwrap()).unwrap(),
            "wrapper",
        )
        .unwrap();
        let state = expect_bytes(wrapper.remove("canonical_state").unwrap(), "state").unwrap();
        let mut state =
            map_fields(collab_codec::decode_canonical(&state).unwrap(), "state").unwrap();
        edit(&mut state);
        let state = canonical_map(
            state
                .into_iter()
                .map(|(key, value)| (CborValue::Text(key), value)),
        )
        .unwrap();
        wrapper.insert(
            "canonical_state".into(),
            CborValue::Bytes(encode(&state).unwrap()),
        );
        encode(
            &canonical_map(
                wrapper
                    .into_iter()
                    .map(|(key, value)| (CborValue::Text(key), value)),
            )
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn kernel_empty_snapshot_roundtrips_exactly() {
        let kernel = kernel_empty_snapshot();
        let bytes = kernel.snapshot_blob_bytes().unwrap();
        assert_eq!(kernel.format_version(), 4);
        assert_eq!(encode(&kernel.canonical_cbor().unwrap()).unwrap(), bytes);
        let decoded = Snapshot::decode_canonical(&bytes).unwrap();
        assert_eq!(decoded.snapshot_blob_bytes().unwrap(), bytes);
        assert_eq!(decoded.state_hash().unwrap(), kernel.state_hash().unwrap());
        assert_eq!(
            decoded.snapshot_blob_hash().unwrap(),
            snapshot_blob_hash_for_bytes(&bytes).unwrap()
        );
        // ADR-0023 decision 1: the official set has 24 definitions.
        assert_eq!(
            decoded.component_kernel().registry().definitions().count(),
            24
        );
        assert!(decoded.component_state().unwrap().components().is_empty());
    }

    #[test]
    fn kernel_dataset_snapshot_preserves_hidden_candidates_and_provenance() {
        let kernel = two_candidate_concurrent_snapshot();
        let encoded = kernel.snapshot_blob_bytes().unwrap();
        let restored = Snapshot::decode_canonical(&encoded).unwrap();
        assert_eq!(
            kernel
                .component_kernel()
                .generic_components()
                .collect::<Vec<_>>(),
            restored
                .component_kernel()
                .generic_components()
                .collect::<Vec<_>>()
        );
        assert_eq!(kernel.actor_clock(), restored.actor_clock());
        assert_eq!(restored.snapshot_blob_bytes().unwrap(), encoded);
    }

    /// The official `core.dataset@1` manifest with a custom identity, as a 131 carries it.
    fn custom_dataset_manifest(type_id: &str) -> CanonicalValue {
        let official = kernel::ComponentRegistry::official()
            .definition(&kernel::ComponentDefinitionKey {
                type_id: "core.dataset".into(),
                schema_version: 1,
            })
            .unwrap()
            .manifest()
            .unwrap();
        let CanonicalValue::Map(mut entries) = official else {
            panic!("official manifests are maps")
        };
        for (key, value) in &mut entries {
            if key == &CanonicalValue::Text("type_id".into()) {
                *value = CanonicalValue::Text(type_id.into());
            }
        }
        CanonicalValue::Map(entries)
    }

    #[test]
    fn kernel_unknown_renderer_type_and_extensions_are_preserved() {
        // The custom definition is introduced by operation 131 and carries its provenance
        // (rule R-p). The envelope is then retyped to it and pinned to its hash (rule R-c).
        let actor_one = actor("00000000000000000000000000000001");
        let introducer = OperationId::new(actor_one, 1, 1).unwrap();
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        component_kernel
            .append_registry_definitions(
                &[custom_dataset_manifest("example.dataset")],
                introducer,
                &NoCausalContext,
            )
            .unwrap();
        let snapshot = two_candidate_concurrent_snapshot_with_kernel(component_kernel);
        let bytes = mutate_kernel_blob(&snapshot, |state| {
            let CborValue::Array(registry) = state.get_mut("component_registry").unwrap() else {
                panic!()
            };
            let CborValue::Array(entries) = &registry[1] else {
                panic!()
            };
            let custom = entries
                .iter()
                .find(|entry| {
                    let CborValue::Array(entry) = entry else {
                        panic!()
                    };
                    map_fields(entry[1].clone(), "manifest").unwrap()["type_id"]
                        == CborValue::Text("example.dataset".into())
                })
                .unwrap();
            let CborValue::Array(custom) = custom else {
                panic!()
            };
            let custom_hash = custom[0].clone();
            let CborValue::Array(components) = state.get_mut("components").unwrap() else {
                panic!()
            };
            let CborValue::Array(envelope) = &mut components[0] else {
                panic!()
            };
            envelope[2] = CborValue::Text("example.dataset".into());
            envelope[6] = custom_hash;
            envelope[10] = canonical_map(vec![(
                CborValue::Text("example.future".into()),
                CborValue::Bytes(vec![0, 255, 17]),
            )])
            .unwrap();
        });
        let restored = Snapshot::decode_canonical(&bytes).unwrap();
        assert_eq!(restored.snapshot_blob_bytes().unwrap(), bytes);
        let state = restored.component_state().unwrap();
        let envelope = state.components().values().next().unwrap();
        assert_eq!(envelope.definition().type_id, "example.dataset");
        assert_eq!(
            envelope.extensions()["example.future"],
            CanonicalValue::Bytes(vec![0, 255, 17])
        );
        let capabilities = restored
            .component_kernel()
            .registry()
            .capabilities(envelope, false)
            .unwrap();
        assert!(!capabilities.renderer_available);
        assert!(capabilities.can_preserve && capabilities.can_validate && capabilities.can_mutate);
        // RM4.5 R2c: the official dataset commands are the generic ones, so the creation and the
        // field write are both supported by the generic profile (ADR-0022 decision 5).
        assert!(capabilities.unavailable_commands.is_empty());
        assert_eq!(
            capabilities.supported_commands,
            [
                "CreateComponent",
                "SetField",
                "AttachComponent",
                "MoveComponent",
                "DetachComponent",
                "TombstoneComponent",
                "RestoreComponent"
            ]
        );
    }

    #[test]
    fn kernel_provenance_must_be_covered_by_the_actor_clock() {
        // Rule R-i: every introduced-by member is covered by the snapshot actor clock. The
        // clock of the two-candidate fixture covers (actor one, sequences 1 and 2) and (actor two,
        // sequence 1) only.
        let actor_one = actor("00000000000000000000000000000001");
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        component_kernel
            .append_registry_definitions(
                &[custom_dataset_manifest("example.covered")],
                OperationId::new(actor_one, 1, 1).unwrap(),
                &NoCausalContext,
            )
            .unwrap();
        let snapshot = two_candidate_concurrent_snapshot_with_kernel(component_kernel);
        let bytes = snapshot.snapshot_blob_bytes().unwrap();
        Snapshot::decode_canonical(&bytes).expect("covered provenance is admitted");

        let uncovered_members = [
            OperationId::new(actor_one, 3, 1).unwrap(),
            OperationId::new(actor("00000000000000000000000000000003"), 1, 1).unwrap(),
        ];
        for uncovered in uncovered_members {
            let mutated = mutate_kernel_blob(&snapshot, |state| {
                let CborValue::Array(registry) = state.get_mut("component_registry").unwrap()
                else {
                    panic!()
                };
                let CborValue::Array(entries) = &mut registry[1] else {
                    panic!()
                };
                let entry = entries
                    .iter_mut()
                    .find(|entry| {
                        let CborValue::Array(entry) = entry else {
                            panic!()
                        };
                        map_fields(entry[1].clone(), "manifest").unwrap()["type_id"]
                            == CborValue::Text("example.covered".into())
                    })
                    .unwrap();
                let CborValue::Array(entry) = entry else {
                    panic!()
                };
                entry[2] =
                    CborValue::Array(vec![identifier_cbor::operation_id_to_cbor(&uncovered)]);
            });
            assert_eq!(
                Snapshot::decode_canonical(&mutated).unwrap_err(),
                invalid_snapshot(SnapshotInvariant::OperationIdentity),
                "{uncovered:?} is not covered by the actor clock"
            );
        }
    }

    #[test]
    fn kernel_definition_budget_is_enforced_at_snapshot_admission() {
        // Rule B-4: a snapshot whose registry holds 1,024 definitions is admitted, and one
        // holding 1,025 is refused with LimitExceeded.
        let actor_one = actor("00000000000000000000000000000001");
        let introducer = OperationId::new(actor_one, 1, 1).unwrap();
        // The fills are counted from the official set, so the totals are 1,024 and 1,025.
        let official = kernel::ComponentRegistry::official().definitions().count();
        let fill = |count: usize| -> Vec<CanonicalValue> {
            (0..count)
                .map(|index| custom_dataset_manifest(&format!("example.budget-{index:04}")))
                .collect()
        };
        let mut at_limit = kernel::ComponentKernelMetadata::default();
        at_limit
            .append_registry_definitions(&fill(1024 - official), introducer, &NoCausalContext)
            .unwrap();
        let admitted = two_candidate_concurrent_snapshot_with_kernel(at_limit)
            .snapshot_blob_bytes()
            .unwrap();
        Snapshot::decode_canonical(&admitted).expect("1,024 definitions are admitted");

        let mut over_limit = kernel::ComponentKernelMetadata::default();
        over_limit
            .append_registry_definitions(&fill(1025 - official), introducer, &NoCausalContext)
            .unwrap();
        let refused = two_candidate_concurrent_snapshot_with_kernel(over_limit)
            .snapshot_blob_bytes()
            .unwrap();
        assert!(matches!(
            Snapshot::decode_canonical(&refused),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::LimitExceeded {
                    resource: "component definitions",
                    actual: 1025,
                    maximum: 1024,
                }
            ))
        ));
    }

    #[test]
    fn kernel_unregistered_definition_is_inspectable_but_never_mutable() {
        let kernel = two_candidate_concurrent_snapshot();
        let bytes = mutate_kernel_blob(&kernel, |state| {
            let CborValue::Array(components) = state.get_mut("components").unwrap() else {
                panic!()
            };
            let CborValue::Array(envelope) = &mut components[0] else {
                panic!()
            };
            envelope[2] = CborValue::Text("unknown.dataset".into());
        });
        assert!(matches!(
            Snapshot::decode_canonical(&bytes),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::UnsupportedComponentVersion
            ))
        ));
        assert!(matches!(
            SnapshotInspection::decode_with_max_bytes(&bytes, bytes.len() - 1),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::SnapshotBytes,
                ..
            })
        ));
        let inspection = SnapshotInspection::decode_with_max_bytes(&bytes, bytes.len()).unwrap();
        assert_eq!(inspection.bytes(), bytes);
        assert!(inspection.admission_error().is_some());
        assert!(inspection.admit().is_err());
    }

    #[test]
    fn kernel_registry_base_must_be_the_official_set() {
        // Rule R-i (RR1): a snapshot names the official set by the SHA-256 of the official file.
        // Another value is a registry mismatch (H8 recovery refuses it the same way).
        let kernel = kernel_empty_snapshot();
        let other = mutate_kernel_blob(&kernel, |state| {
            let CborValue::Array(registry) = state.get_mut("component_registry").unwrap() else {
                panic!()
            };
            let mut value = kernel::official_registry_sha256();
            value[0] ^= 0x01;
            registry[0] = CborValue::Bytes(value.to_vec());
        });
        assert!(matches!(
            Snapshot::decode_canonical(&other),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::RegistryMismatch
            ))
        ));
        // An untouched document carries no definition at all.
        let untouched = mutate_kernel_blob(&kernel, |state| {
            let CborValue::Array(registry) = state.get_mut("component_registry").unwrap() else {
                panic!()
            };
            assert_eq!(registry.len(), 3);
            assert!(matches!(&registry[1], CborValue::Array(entries) if entries.is_empty()));
        });
        Snapshot::decode_canonical(&untouched).expect("an unchanged blob decodes");
    }

    #[test]
    fn kernel_root_bindings_and_registry_conflicts_fail_closed() {
        let kernel = kernel_empty_snapshot();
        // RT1: a root binding is `[0, text-id, created-by]`, and its text identity is the
        // derivation of its creating operation, so an identity that names no derivation is an
        // ownership conflict.
        let invalid_roots = mutate_kernel_blob(&kernel, |state| {
            state.insert(
                "root_owned_resources".into(),
                CborValue::Array(vec![CborValue::Array(vec![
                    CborValue::Int(0),
                    CborValue::Bytes(vec![1; 16]),
                    identifier_cbor::operation_id_to_cbor(&operation(0)),
                ])]),
            );
        });
        assert!(matches!(
            Snapshot::decode_canonical(&invalid_roots),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::OwnershipConflict
            ))
        ));
        // The earlier two-element binding without a creator is a grammar failure now.
        let legacy_roots = mutate_kernel_blob(&kernel, |state| {
            state.insert(
                "root_owned_resources".into(),
                CborValue::Array(vec![CborValue::Array(vec![
                    CborValue::Int(0),
                    CborValue::Bytes(vec![1; 16]),
                ])]),
            );
        });
        assert!(matches!(
            Snapshot::decode_canonical(&legacy_roots),
            Err(CollabError::Codec(_))
        ));
        // A repeated entry repeats its definition hash. The entries are sorted and unique by
        // hash (ADR-0022 rule R-i), so the duplicate is structurally invalid.
        let actor_one = actor("00000000000000000000000000000001");
        let introducer = OperationId::new(actor_one, 1, 1).unwrap();
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        component_kernel
            .append_registry_definitions(
                &[custom_dataset_manifest("example.dataset")],
                introducer,
                &NoCausalContext,
            )
            .unwrap();
        let with_custom = two_candidate_concurrent_snapshot_with_kernel(component_kernel);
        let duplicate = mutate_kernel_blob(&with_custom, |state| {
            let CborValue::Array(registry) = state.get_mut("component_registry").unwrap() else {
                panic!()
            };
            let CborValue::Array(entries) = &mut registry[1] else {
                panic!()
            };
            entries.push(entries[0].clone());
        });
        assert!(matches!(
            Snapshot::decode_canonical(&duplicate),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidDefinition
            ))
        ));
    }

    #[test]
    fn snapshot_reader_reports_version_before_large_nested_state() {
        // One bounded byte-string boundary witness, no document/history build.
        let bytes = encode(
            &canonical_map(vec![
                (
                    CborValue::Text("snapshot_format_version".into()),
                    CborValue::Int(3),
                ),
                (
                    CborValue::Text("canonical_state_epoch".into()),
                    CborValue::Int(3),
                ),
                (
                    CborValue::Text("canonical_state".into()),
                    CborValue::Bytes(vec![0; 16 * 1024 * 1024 + 1]),
                ),
                (
                    CborValue::Text("actor_clock".into()),
                    CborValue::Array(vec![]),
                ),
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            Snapshot::decode_canonical(&bytes).unwrap_err(),
            CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::SnapshotBlob,
                requested: 3,
                supported: &[4]
            }
        );
        assert!(matches!(
            Snapshot::decode_canonical_with_max_bytes(&bytes, bytes.len() - 1),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::SnapshotBytes,
                ..
            })
        ));
    }

    // ---- RM4.6 P4 (BK7, rule B-4): the live and the tombstoned budgets at snapshot admission ----

    /// A kernel of `live` datasets left Detached and `tombstoned` datasets that an accepted
    /// Tombstone took, every operation of the one change `operation(0..)` of the covered snapshot.
    fn kernel_of_lifecycles(live: usize, tombstoned: usize) -> kernel::ComponentKernelMetadata {
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let mut index = 0u32;
        let mut next = || {
            let id = operation(index);
            index += 1;
            id
        };
        // A dataset owns no text, so the state of the kernel needs none.
        let dataset = |component_kernel: &mut kernel::ComponentKernelMetadata, at| {
            create_official(
                component_kernel,
                "core.dataset",
                at,
                vec![("columns", columns_value(&[("score", "int")]))],
                vec![],
            )
        };
        for _ in 0..live {
            dataset(&mut component_kernel, next());
        }
        let doomed: Vec<ComponentId> = (0..tombstoned)
            .map(|_| dataset(&mut component_kernel, next()))
            .collect();
        for component_id in doomed {
            component_kernel
                .insert_placement(
                    kernel::PlacementLogEntry {
                        operation_id: next(),
                        component_id,
                        action: collab_types::PlacementAction::Tombstone,
                    },
                    &NoCausalContext,
                )
                .unwrap();
        }
        component_kernel
    }

    fn admission_class(live: usize, tombstoned: usize) -> std::result::Result<(), CollabError> {
        let snapshot = covered_snapshot_with(kernel_of_lifecycles(live, tombstoned));
        // The blob is produced whatever the counts are (rule B-1: a state past a budget exists), and
        // only its admission refuses (rule B-4), through the decode and through the validation.
        let blob = snapshot.snapshot_blob_bytes().unwrap();
        let validated = snapshot.validate().map(|_| ());
        let decoded = Snapshot::decode_canonical(&blob).map(|_| ());
        assert_eq!(validated, decoded, "validate and decode refuse alike");
        decoded
    }

    fn limit_exceeded(resource: &'static str, actual: usize, maximum: usize) -> CollabError {
        CollabError::ComponentKernel(collab_types::ComponentKernelError::LimitExceeded {
            resource,
            actual,
            maximum,
        })
    }

    /// The operation that the `change`-th change of `dependency_chain_snapshot` carries.
    fn chain_operation(change: usize) -> OperationId {
        let mut actor_bytes = [0u8; 16];
        actor_bytes[8..].copy_from_slice(&(change as u64 + 1).to_be_bytes());
        OperationId::new(ActorId::from_bytes(actor_bytes), 1, 0).unwrap()
    }

    /// The causal relation of `dependency_chain_snapshot`: each change depends on the one before.
    struct ChainOrder;

    impl CausalContext for ChainOrder {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            let rank = |id: OperationId| {
                u64::from_be_bytes(id.actor_id.as_bytes()[8..].try_into().unwrap())
            };
            rank(candidate) < rank(current)
        }
    }

    /// A snapshot of `live` datasets and `tombstoned` datasets that an accepted Tombstone took, each
    /// operation in a change of its own (an operation index is bounded per change, so the full-size
    /// states need a change per operation).
    fn chain_snapshot_of_lifecycles(live: usize, tombstoned: usize) -> Snapshot {
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let mut change = 0usize;
        let mut dataset = |component_kernel: &mut kernel::ComponentKernelMetadata| {
            let id = create_official(
                component_kernel,
                "core.dataset",
                chain_operation(change),
                vec![("columns", columns_value(&[("score", "int")]))],
                vec![],
            );
            change += 1;
            id
        };
        for _ in 0..live {
            dataset(&mut component_kernel);
        }
        let doomed: Vec<ComponentId> = (0..tombstoned)
            .map(|_| dataset(&mut component_kernel))
            .collect();
        for component_id in doomed {
            component_kernel
                .insert_placement(
                    kernel::PlacementLogEntry {
                        operation_id: chain_operation(change),
                        component_id,
                        action: collab_types::PlacementAction::Tombstone,
                    },
                    &ChainOrder,
                )
                .unwrap();
            change += 1;
        }
        dependency_chain_snapshot(change).with_component_kernel(component_kernel)
    }

    #[test]
    fn live_and_tombstoned_budgets_are_separate_at_admission() {
        let _guard = kernel::budget_override(kernel::Budgets {
            live_components: 4,
            tombstoned_components: 4,
            ..kernel::Budgets::HARD
        });
        // Four live and four tombstoned components are eight components, more than either budget,
        // and are admitted: the budgets count each lifecycle on its own.
        admission_class(4, 4).expect("4 live and 4 tombstoned are within both budgets");
        admission_class(4, 0).expect("4 live");
        admission_class(0, 4).expect("4 tombstoned");
        assert_eq!(
            admission_class(5, 4).unwrap_err(),
            limit_exceeded("live components per scope", 5, 4)
        );
        assert_eq!(
            admission_class(4, 5).unwrap_err(),
            limit_exceeded("tombstoned components per scope", 5, 4)
        );
        // Both over: the live budget is judged first.
        assert_eq!(
            admission_class(5, 5).unwrap_err(),
            limit_exceeded("live components per scope", 5, 4)
        );
    }

    #[test]
    fn the_budget_constants_are_the_adr_table() {
        assert_eq!(kernel::MAX_LIVE_COMPONENTS, 65_536);
        assert_eq!(kernel::MAX_TOMBSTONED_COMPONENTS, 65_536);
        assert_eq!(kernel::MAX_DEFINITIONS, 1_024);
        assert_eq!(kernel::CANONICAL_STATE_MAX_VALUES, 1_048_576);
        assert_eq!(kernel::SNAPSHOT_MAX_BYTES, 64 * 1024 * 1024);
        let reserve = kernel::Budgets::HARD.local_reserve();
        assert_eq!(reserve.live_components, 64_881, "ceil(0.99 x 65,536)");
        assert_eq!(reserve.tombstoned_components, 64_881);
        assert_eq!(reserve.definitions, 1_014);
        assert_eq!(reserve.values, 1_038_091, "ceil(0.99 x 1,048,576)");
        assert_eq!(reserve.bytes, 63 * 1024 * 1024, "64 MiB less 1 MiB");
        assert_eq!(kernel::LOCAL_DEFINITION_RESERVE, 1_014);
        assert_eq!(kernel::LOCAL_VALUE_RESERVE, 1_038_091);
        assert_eq!(kernel::LOCAL_BYTE_RESERVE, 63 * 1024 * 1024);
        assert_eq!(kernel::LOCAL_LIVE_RESERVE, 64_881);
        assert_eq!(kernel::LOCAL_TOMBSTONED_RESERVE, 64_881);
    }

    #[test]
    fn a_placement_log_longer_than_the_old_cap_is_admitted() {
        // The cap of 16,384 placement entries is gone: the log is bounded by the snapshot bytes and
        // values only. One dataset is tombstoned and restored 8,200 times (16,401 entries with its
        // attach, each in a change of its own), which is beyond the old cap and far below every
        // budget.
        let mut component_kernel = kernel::ComponentKernelMetadata::default();
        let dataset = create_official(
            &mut component_kernel,
            "core.dataset",
            chain_operation(0),
            vec![("columns", columns_value(&[("score", "int")]))],
            vec![],
        );
        let at_root = |action: fn(
            collab_types::PlacementTarget,
            collab_types::BlockRef,
            collab_types::BlockRef,
        ) -> collab_types::PlacementAction| {
            action(
                collab_types::PlacementTarget::ScopeRoot,
                collab_types::BlockRef::Start,
                collab_types::BlockRef::End,
            )
        };
        let attach = at_root(
            |target, before, after| collab_types::PlacementAction::Attach {
                target,
                before,
                after,
            },
        );
        let restore = at_root(
            |target, before, after| collab_types::PlacementAction::Restore {
                target,
                before,
                after,
            },
        );
        let mut changes = 1usize;
        let mut place = |component_kernel: &mut kernel::ComponentKernelMetadata,
                         action: collab_types::PlacementAction| {
            component_kernel
                .insert_placement(
                    kernel::PlacementLogEntry {
                        operation_id: chain_operation(changes),
                        component_id: dataset,
                        action,
                    },
                    &ChainOrder,
                )
                .unwrap();
            changes += 1;
        };
        place(&mut component_kernel, attach);
        for _ in 0..8_200 {
            place(
                &mut component_kernel,
                collab_types::PlacementAction::Tombstone,
            );
            place(&mut component_kernel, restore.clone());
        }
        let entries = changes - 1;
        assert!(entries > 16_384, "{entries} entries");
        let snapshot = dependency_chain_snapshot(changes).with_component_kernel(component_kernel);
        let blob = snapshot.snapshot_blob_bytes().unwrap();
        snapshot
            .clone()
            .validate()
            .expect("a long log is admitted by validation");
        let decoded = Snapshot::decode_canonical(&blob).expect("a long log is admitted by decode");
        assert_eq!(
            decoded.component_kernel().explicit_placement_log().len(),
            entries
        );
    }

    /// The full-size admission of ADR-0022 decision 8.5, at the kernel: 65,536 live and 65,536
    /// tombstoned components are admitted and one more of either is refused. Run with `--ignored`.
    /// The blob of that state is refused by the 1,048,576-value limit of the decode profile
    /// before the count budgets bind, which the second half of the test records (the planner
    /// reading R8 of the P4 failure list).
    #[test]
    #[ignore = "builds 131,072 components"]
    fn full_size_live_and_tombstoned_budgets_at_admission() {
        let admitted = chain_snapshot_of_lifecycles(
            kernel::MAX_LIVE_COMPONENTS,
            kernel::MAX_TOMBSTONED_COMPONENTS,
        );
        admitted
            .clone()
            .validate()
            .expect("65,536 live and 65,536 tombstoned are admitted at the kernel");
        let over_live = chain_snapshot_of_lifecycles(
            kernel::MAX_LIVE_COMPONENTS + 1,
            kernel::MAX_TOMBSTONED_COMPONENTS,
        );
        assert_eq!(
            over_live.validate().map(|_| ()).unwrap_err(),
            limit_exceeded(
                "live components per scope",
                kernel::MAX_LIVE_COMPONENTS + 1,
                kernel::MAX_LIVE_COMPONENTS
            )
        );
        let over_tombstoned = chain_snapshot_of_lifecycles(
            kernel::MAX_LIVE_COMPONENTS,
            kernel::MAX_TOMBSTONED_COMPONENTS + 1,
        );
        assert_eq!(
            over_tombstoned.validate().map(|_| ()).unwrap_err(),
            limit_exceeded(
                "tombstoned components per scope",
                kernel::MAX_TOMBSTONED_COMPONENTS + 1,
                kernel::MAX_TOMBSTONED_COMPONENTS
            )
        );
        // The blob of the admitted state holds more than 1,048,576 values.
        let blob = admitted.snapshot_blob_bytes().unwrap();
        assert!(matches!(
            Snapshot::decode_canonical(&blob),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::CborTotalValues,
                ..
            })
        ));
    }

    #[test]
    fn snapshot_state_hash_is_memoized_and_matches_canonical_state_bytes() {
        let snapshot = covered_snapshot();
        assert!(
            snapshot.state_hash_cache.get().is_none(),
            "new snapshot must start with an empty state hash cache"
        );

        let expected = state_hash_for_bytes(&snapshot.canonical_state_bytes().unwrap()).unwrap();
        let first = snapshot.state_hash().unwrap();
        assert_eq!(first, expected);
        assert_eq!(
            snapshot.state_hash_cache.get().copied(),
            Some(expected),
            "state_hash() must memoize the computed KernelStateHash"
        );

        let second = snapshot.state_hash().unwrap();
        assert_eq!(second, first);

        let decoded = Snapshot::decode_canonical(&snapshot.snapshot_blob_bytes().unwrap())
            .unwrap()
            .0;
        assert!(
            decoded.state_hash_cache.get().is_none(),
            "decoded snapshot must start with an empty state hash cache"
        );
        let decoded_hash = decoded.state_hash().unwrap();
        assert_eq!(decoded_hash, first);
        assert_eq!(decoded.state_hash_cache.get().copied(), Some(first));
    }

    #[test]
    fn snapshot_with_component_kernel_invalidates_cached_state_hash_and_preserves_clone_eq() {
        let snapshot = covered_snapshot();
        let unhashed_clone = snapshot.clone();

        let original_hash = snapshot.state_hash().unwrap();
        assert_eq!(
            snapshot.state_hash_cache.get().copied(),
            Some(original_hash)
        );
        assert!(unhashed_clone.state_hash_cache.get().is_none());

        // PartialEq/Eq must ignore derived cache state.
        assert_eq!(snapshot, unhashed_clone);
        assert_eq!(unhashed_clone, snapshot);

        let hashed_clone = snapshot.clone();
        assert_eq!(hashed_clone, snapshot);
        assert_eq!(hashed_clone, unhashed_clone);
        assert_eq!(hashed_clone.state_hash().unwrap(), original_hash);

        let updated_kernel = kernel_of_lifecycles(1, 0);

        let updated = snapshot.with_component_kernel(updated_kernel);
        assert!(
            updated.state_hash_cache.get().is_none(),
            "with_component_kernel() must invalidate any previously cached state hash"
        );

        let updated_hash = updated.state_hash().unwrap();
        let expected_updated =
            state_hash_for_bytes(&updated.canonical_state_bytes().unwrap()).unwrap();
        assert_eq!(updated_hash, expected_updated);
        assert_ne!(
            updated_hash, original_hash,
            "with_component_kernel() must never return a stale cached state hash"
        );
        assert_ne!(updated, unhashed_clone);
    }

    #[test]
    fn domain_separated_digest_vectors_match_frozen_sha256_expectations() {
        assert_eq!(
            state_hash_for_bytes(b"").unwrap().to_hex(),
            "715fc827089ed720f5e0d7785817f442126ed38090bc2416eeaef053375dfcc0"
        );
        assert_eq!(
            state_hash_for_bytes(b"arcanine-state-vector")
                .unwrap()
                .to_hex(),
            "580e0beabdd159f7651d488d5b4411faa246a25950f7eb23ab46d806fcbd6a5b"
        );

        assert_eq!(
            snapshot_blob_hash_for_bytes(b"").unwrap().to_hex(),
            "11e91bbc5a1d3d449e683a678d8391246065c37604b4417a1b7b9ac22f60804d"
        );
        assert_eq!(
            snapshot_blob_hash_for_bytes(b"arcanine-blob-vector")
                .unwrap()
                .to_hex(),
            "25c19b68f13a7125fefef61d21b5879f6c496bb24445518057028027d37c53f4"
        );

        assert_eq!(
            view_hash_for_texts(&BTreeMap::new()).unwrap().to_hex(),
            "ae3936bce48a2c17cc09d005c5df35cb08040d90f76fe55e76591a0aae025dbd"
        );
        let text_id = TextId::from_bytes([0x01; 16]);
        let mut text_state = ProductionTextState::new(text_id);
        text_state
            .apply_insert_run(
                operation(0),
                &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "hello").unwrap(),
                &NoCausalContext,
            )
            .unwrap();
        let texts = BTreeMap::from([(text_id, Arc::new(text_state))]);
        assert_eq!(
            view_hash_for_texts(&texts).unwrap().to_hex(),
            "47f91440d59b1cbce82aa0aceeb8a8005c9eed50dd6302cf0b299dae9f7dcd2a"
        );

        assert_eq!(
            frontier_hash_for_heads(Vec::new()).unwrap().to_hex(),
            "3e09a7c280d33c71ce88acc3ea7e3c1fec8c7b55a714c5414b4a3ed1a6de388f"
        );
        let head_a = ChangeId::from_bytes([0x01; 32]);
        let head_b = ChangeId::from_bytes([0x02; 32]);
        assert_eq!(
            frontier_hash_for_heads([head_b, head_a, head_b])
                .unwrap()
                .to_hex(),
            "7e816cb617596a85651f1addd5d208a38fd476e19c025ef9f948ac9bbfbe0098"
        );

        assert_eq!(
            collab_types::encode_hex(&kernel::official_registry_sha256()),
            "3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282"
        );
    }
}

#[cfg(test)]
mod test_clock_cbor {
    use super::*;

    pub(crate) fn expand_actor_clock_cbor(value: &CborValue) -> Vec<CborValue> {
        let CborValue::Array(streams) = value else {
            panic!("actor clock is not an array")
        };
        let mut rows = Vec::new();
        for raw_stream in streams {
            let CborValue::Array(stream) = raw_stream else {
                panic!("actor clock stream is not an array")
            };
            let actor = &stream[0];
            let CborValue::Array(spans) = &stream[1] else {
                panic!("actor clock spans is not an array")
            };
            let CborValue::Array(overrides) = &stream[2] else {
                panic!("actor clock overrides is not an array")
            };
            let mut ov_map: BTreeMap<i128, (bool, Vec<CborValue>)> = BTreeMap::new();
            for raw_ov in overrides {
                let CborValue::Array(ov) = raw_ov else {
                    panic!("dep override is not an array")
                };
                let CborValue::Int(seq) = ov[0] else {
                    panic!("dep override seq is not int")
                };
                let CborValue::Bool(include_prev) = ov[1] else {
                    panic!("dep override include_prev is not bool")
                };
                let CborValue::Array(extras) = &ov[2] else {
                    panic!("dep override extras is not array")
                };
                ov_map.insert(seq, (include_prev, extras.clone()));
            }
            for raw_span in spans {
                let CborValue::Array(span) = raw_span else {
                    panic!("span is not an array")
                };
                let CborValue::Int(start_seq) = span[0] else {
                    panic!("span start_seq is not int")
                };
                let bytes = expect_bytes(span[1].clone(), "span-cids").unwrap();
                let count = bytes.len() / 32;
                for idx in 0..count {
                    let seq = start_seq + idx as i128;
                    let cid = bytes[idx * 32..(idx + 1) * 32].to_vec();
                    let prev_cid = if idx == 0 {
                        None
                    } else {
                        Some(bytes[(idx - 1) * 32..idx * 32].to_vec())
                    };
                    let deps = match ov_map.get(&seq) {
                        Some((include_prev, extras)) => {
                            let mut list = extras.clone();
                            if *include_prev {
                                let prev_bytes = prev_cid.unwrap();
                                let pos = list.partition_point(|item| {
                                    expect_bytes(item.clone(), "dep").unwrap() < prev_bytes
                                });
                                list.insert(pos, CborValue::Bytes(prev_bytes));
                            }
                            list
                        }
                        None => prev_cid.into_iter().map(CborValue::Bytes).collect(),
                    };
                    rows.push(CborValue::Array(vec![
                        actor.clone(),
                        CborValue::Int(seq),
                        CborValue::Bytes(cid),
                        CborValue::Array(deps),
                    ]));
                }
            }
        }
        rows
    }

    pub(crate) fn pack_actor_clock_cbor(rows: &[CborValue]) -> CborValue {
        let mut streams = Vec::new();
        let mut index = 0usize;
        while index < rows.len() {
            let CborValue::Array(first_row) = &rows[index] else {
                panic!("expanded row must be array")
            };
            let actor = first_row[0].clone();
            let actor_bytes = expect_bytes(actor.clone(), "actor").unwrap();
            let mut end = index + 1;
            while end < rows.len() {
                let CborValue::Array(next_row) = &rows[end] else {
                    panic!("expanded row must be array")
                };
                if expect_bytes(next_row[0].clone(), "actor").unwrap() != actor_bytes {
                    break;
                }
                end += 1;
            }

            let mut spans: Vec<(i128, Vec<u8>)> = Vec::new();
            let mut overrides: Vec<CborValue> = Vec::new();
            let mut prev_seq_and_cid: Option<(i128, Vec<u8>)> = None;
            for raw_row in &rows[index..end] {
                let CborValue::Array(row) = raw_row else {
                    unreachable!()
                };
                let CborValue::Int(seq) = row[1] else {
                    panic!("expanded row seq must be int")
                };
                let cid_bytes = expect_bytes(row[2].clone(), "cid").unwrap();
                let CborValue::Array(deps) = &row[3] else {
                    panic!("expanded row deps must be array")
                };

                let continues_span = prev_seq_and_cid
                    .as_ref()
                    .is_some_and(|(prev_seq, _)| *prev_seq + 1 == seq);
                if continues_span {
                    let prev_cid = prev_seq_and_cid.as_ref().unwrap().1.clone();
                    spans.last_mut().unwrap().1.extend_from_slice(&cid_bytes);
                    let dep_bytes: Vec<Vec<u8>> = deps
                        .iter()
                        .map(|d| expect_bytes(d.clone(), "dep").unwrap())
                        .collect();
                    if dep_bytes.len() == 1 && dep_bytes[0] == prev_cid {
                        // Default predecessor dependency; omitted.
                    } else if let Some(pos) = dep_bytes.iter().position(|d| *d == prev_cid) {
                        let mut extras = deps.clone();
                        extras.remove(pos);
                        overrides.push(CborValue::Array(vec![
                            CborValue::Int(seq),
                            CborValue::Bool(true),
                            CborValue::Array(extras),
                        ]));
                    } else {
                        overrides.push(CborValue::Array(vec![
                            CborValue::Int(seq),
                            CborValue::Bool(false),
                            CborValue::Array(deps.clone()),
                        ]));
                    }
                } else {
                    spans.push((seq, cid_bytes.clone()));
                    if !deps.is_empty() {
                        overrides.push(CborValue::Array(vec![
                            CborValue::Int(seq),
                            CborValue::Bool(false),
                            CborValue::Array(deps.clone()),
                        ]));
                    }
                }
                prev_seq_and_cid = Some((seq, cid_bytes));
            }

            let spans_cbor = spans
                .into_iter()
                .map(|(start_seq, bytes)| {
                    CborValue::Array(vec![CborValue::Int(start_seq), CborValue::Bytes(bytes)])
                })
                .collect();
            streams.push(CborValue::Array(vec![
                actor,
                CborValue::Array(spans_cbor),
                CborValue::Array(overrides),
            ]));
            index = end;
        }
        CborValue::Array(streams)
    }
}

#[cfg(test)]
mod review_rm42_snapshot_classes {
    use super::*;
    use collab_codec::{decode_canonical, encode, CborValue};

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len() / 2)
            .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    fn golden_blob(id: &str) -> Vec<u8> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/conformance/vectors/block-kernel-v4-goldens.json"
        );
        let goldens: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let case = goldens["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == id)
            .unwrap();
        hex(case["snapshot_blob_hex"].as_str().unwrap())
    }

    /// Applies one malformed-clock mutation to a decoded snapshot. Returns None when the
    /// mutation does not apply to this snapshot.
    fn mutate(base: &[u8], mutation: &str) -> Option<Vec<u8>> {
        let CborValue::Map(mut fields) = decode_canonical(base).unwrap() else {
            panic!("snapshot is not a map")
        };
        {
            let (_, value) = fields
                .iter_mut()
                .find(|(key, _)| key == &CborValue::Text("actor_clock".into()))
                .unwrap();
            let mut entries = test_clock_cbor::expand_actor_clock_cbor(value);
            match mutation {
                "uncovered-dependency" => {
                    let CborValue::Array(entry) = entries.last_mut().unwrap() else {
                        panic!()
                    };
                    let CborValue::Array(deps) = &mut entry[3] else {
                        panic!()
                    };
                    if deps.is_empty() {
                        deps.push(CborValue::Bytes(vec![0x99; 32]));
                    } else {
                        deps[0] = CborValue::Bytes(vec![0x99; 32]);
                    }
                    // The wrapper requires every dependency list ascending by change identifier
                    // (a canonical-cache fact). A golden whose last change has several
                    // dependencies would otherwise be rejected for that order, not for the
                    // uncovered dependency that this mutation models.
                    deps.sort_by(|left, right| {
                        let (CborValue::Bytes(left), CborValue::Bytes(right)) = (left, right)
                        else {
                            panic!("a dependency is a change identifier")
                        };
                        left.cmp(right)
                    });
                }
                "drop-middle-clock-entry" => {
                    if entries.len() < 3 {
                        return None;
                    }
                    entries.remove(1);
                }
                "self-dependency-cycle" => {
                    let last_id = {
                        let CborValue::Array(entry) = entries.last().unwrap() else {
                            panic!()
                        };
                        entry[2].clone()
                    };
                    let CborValue::Array(entry) = &mut entries[0] else {
                        panic!()
                    };
                    let CborValue::Array(deps) = &mut entry[3] else {
                        panic!()
                    };
                    deps.push(last_id);
                }
                "sequence-zero" => {
                    let CborValue::Array(entry) = &mut entries[0] else {
                        panic!()
                    };
                    entry[1] = CborValue::Int(0);
                }
                "drop-predecessor" => {
                    let rows: Vec<Vec<CborValue>> = entries
                        .iter()
                        .map(|entry| {
                            let CborValue::Array(row) = entry else {
                                panic!()
                            };
                            row.clone()
                        })
                        .collect();
                    let mut target = None;
                    for (index, row) in rows.iter().enumerate() {
                        let CborValue::Int(sequence) = row[1] else {
                            panic!()
                        };
                        if sequence <= 1 {
                            continue;
                        }
                        if let Some(previous) = rows.iter().position(|other| {
                            other[0] == row[0] && other[1] == CborValue::Int(sequence - 1)
                        }) {
                            target = Some((index, rows[previous][2].clone()));
                            break;
                        }
                    }
                    let (index, predecessor_id) = target?;
                    let CborValue::Array(entry) = &mut entries[index] else {
                        panic!()
                    };
                    let CborValue::Array(deps) = &mut entry[3] else {
                        panic!()
                    };
                    deps.retain(|dep| dep != &predecessor_id);
                }
                other => panic!("unknown mutation {other}"),
            }
            *value = test_clock_cbor::pack_actor_clock_cbor(&entries);
        }
        Some(encode(&CborValue::Map(fields)).unwrap())
    }

    /// Failure detected (RM4.2 item 1): a malformed clock on untrusted snapshot input
    /// changes error class, for example a placed snapshot whose placement causal graph
    /// reports Structural where HEAD ea5f80a reports InvalidSnapshot ActorClock or
    /// ComponentKernel InvalidPlacement. The expected classes below were measured at HEAD
    /// ea5f80a with the same mutations, with the two exceptions named here. The test fails on
    /// any class that differs.
    ///
    /// RM4.5 R2c had edited six entries of `populated-conflict-v4` and `snapshot-tail-v4` to
    /// `ComponentKernel(InvalidEnvelope)`, because the generic registers of their datasets were
    /// checked against the actor clock while the component kernel decoded, before the wrapper
    /// validated that clock. RM4.5 review fix F1 moved the register checks after the wrapper
    /// validation (`Snapshot::decode_canonical`), and four of the six entries are the HEAD
    /// measurement again. The two `drop-middle-clock-entry` entries of those goldens report
    /// `ActorClock` and not the HEAD `OperationIdentity`: the HEAD class came from the
    /// introduced-by provenance of a registry entry that the regenerated goldens no longer
    /// carry (their registry is the official set, whose entries have none), so the wrapper's
    /// dependency check is the first to refuse the dropped entry.
    #[test]
    fn malformed_clock_error_classes_match_head_for_every_golden_mutation() {
        let expected: &[(&str, &str, &str)] = &[
            (
                "populated-conflict-v4",
                "uncovered-dependency",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "populated-conflict-v4",
                "drop-middle-clock-entry",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "populated-conflict-v4",
                "self-dependency-cycle",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "populated-conflict-v4",
                "sequence-zero",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "snapshot-tail-v4",
                "uncovered-dependency",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "snapshot-tail-v4",
                "drop-middle-clock-entry",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "snapshot-tail-v4",
                "self-dependency-cycle",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "snapshot-tail-v4",
                "sequence-zero",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "placed-hierarchy-and-lifecycle-v4",
                "uncovered-dependency",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "placed-hierarchy-and-lifecycle-v4",
                "drop-middle-clock-entry",
                "ComponentKernel(InvalidPlacement)",
            ),
            // RM4.6 P2 (planner ruling 6): a dependency cycle is always the wrapper's ActorClock,
            // raised before any kernel reduction, whether or not the placement log is empty. The
            // interim ComponentKernel(InvalidPlacement) pin of RM4.2 is replaced.
            (
                "placed-hierarchy-and-lifecycle-v4",
                "self-dependency-cycle",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "placed-hierarchy-and-lifecycle-v4",
                "sequence-zero",
                "ComponentKernel(InvalidPlacement)",
            ),
            (
                "placed-hierarchy-and-lifecycle-v4",
                "drop-predecessor",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "supported-profile-aliases-v4",
                "uncovered-dependency",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "supported-profile-aliases-v4",
                "drop-middle-clock-entry",
                "InvalidSnapshot { invariant: OperationIdentity }",
            ),
            (
                "supported-profile-aliases-v4",
                "self-dependency-cycle",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
            (
                "supported-profile-aliases-v4",
                "sequence-zero",
                "InvalidSnapshot { invariant: ActorClock }",
            ),
        ];
        for &(id, mutation, class) in expected {
            let base = golden_blob(id);
            Snapshot::decode_canonical(&base)
                .unwrap_or_else(|error| panic!("{id} control must decode: {error:?}"));
            let Some(bytes) = mutate(&base, mutation) else {
                panic!("{id} {mutation} must apply to the golden");
            };
            let error = Snapshot::decode_canonical(&bytes).unwrap_err();
            assert_eq!(format!("{error:?}"), class, "{id} {mutation}");
        }
    }
}

/// RM4.5 R3 item 4: the fixed-width identifier decoders of the snapshot wrapper, the canonical
/// state, and the component kernel are consolidated onto the shared codec in collab-types. This
/// table pins the pre-consolidation outcome of every site (the hand-written `expect_bytes` then
/// `try_from_slice` chain): a value that is not a byte string is a codec error that names the
/// site's own shape, and a byte string of the wrong width is `InvalidIdLength`. It was observed
/// green on the hand-written decoders before the sites moved.
#[cfg(test)]
mod fixed_id_decoder_outcomes {
    use super::*;
    use collab_codec::{canonical_map, decode_canonical, encode, CborValue};

    /// A snapshot of the binary-v1 vectors: the populated one holds comments, a dataset, and
    /// views with references, so every site below is reachable.
    fn golden_blob(id: &str) -> Vec<u8> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/conformance/vectors/binary-v1-goldens.json"
        );
        let goldens: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let case = goldens["snapshots"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == id)
            .unwrap();
        let text = case["snapshot_blob_hex"].as_str().unwrap();
        (0..text.len() / 2)
            .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    fn field_mut<'a>(entries: &'a mut [(CborValue, CborValue)], name: &str) -> &'a mut CborValue {
        &mut entries
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text(name.into()))
            .unwrap_or_else(|| panic!("no field {name}"))
            .1
    }

    /// Edits the canonical state of `blob` and re-wraps it, leaving the wrapper otherwise intact.
    fn edit_state(blob: &[u8], edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>)) -> Vec<u8> {
        let CborValue::Map(mut wrapper) = decode_canonical(blob).unwrap() else {
            panic!("a snapshot blob is a map")
        };
        let CborValue::Bytes(state_bytes) = field_mut(&mut wrapper, "canonical_state").clone()
        else {
            panic!("canonical_state is a byte string")
        };
        let CborValue::Map(mut state) = decode_canonical(&state_bytes).unwrap() else {
            panic!("the canonical state is a map")
        };
        edit(&mut state);
        *field_mut(&mut wrapper, "canonical_state") =
            CborValue::Bytes(encode(&canonical_map(state).unwrap()).unwrap());
        encode(&canonical_map(wrapper).unwrap()).unwrap()
    }

    fn edit_wrapper(blob: &[u8], edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>)) -> Vec<u8> {
        let CborValue::Map(mut wrapper) = decode_canonical(blob).unwrap() else {
            panic!("a snapshot blob is a map")
        };
        edit(&mut wrapper);
        encode(&canonical_map(wrapper).unwrap()).unwrap()
    }

    fn array_mut(value: &mut CborValue) -> &mut Vec<CborValue> {
        let CborValue::Array(items) = value else {
            panic!("an array")
        };
        items
    }

    /// The first component envelope that holds a reference.
    fn envelope_with_reference(components: &mut CborValue) -> &mut Vec<CborValue> {
        array_mut(components)
            .iter_mut()
            .map(array_mut)
            .find(|envelope| matches!(&envelope[9], CborValue::Map(items) if !items.is_empty()))
            .expect("the populated golden holds a component with a reference")
    }

    struct Site {
        name: &'static str,
        shape: &'static str,
        width: usize,
        build: fn(&[u8], CborValue) -> Vec<u8>,
    }

    fn sites() -> Vec<Site> {
        vec![
            Site {
                name: "state document-id",
                shape: "document-id",
                width: 16,
                build: |blob, bad| edit_state(blob, |state| *field_mut(state, "document_id") = bad),
            },
            Site {
                name: "state scope-id",
                shape: "scope-id",
                width: 16,
                build: |blob, bad| edit_state(blob, |state| *field_mut(state, "scope_id") = bad),
            },
            Site {
                name: "wrapper actor clock actor-id",
                shape: "actor-id",
                width: 16,
                build: |blob, bad| {
                    edit_wrapper(blob, |wrapper| {
                        let entries = array_mut(field_mut(wrapper, "actor_clock"));
                        array_mut(&mut entries[0])[0] = bad;
                    })
                },
            },
            Site {
                name: "state comment-id",
                shape: "comment-id",
                width: 16,
                build: |blob, bad| {
                    edit_state(blob, |state| {
                        let comments = array_mut(field_mut(state, "comments"));
                        array_mut(&mut comments[0])[0] = bad;
                    })
                },
            },
            Site {
                name: "envelope state-scope",
                shape: "state-scope",
                width: 16,
                build: |blob, bad| {
                    edit_state(blob, |state| {
                        let components = array_mut(field_mut(state, "components"));
                        array_mut(&mut components[0])[4] = bad;
                    })
                },
            },
            Site {
                name: "envelope reference target-scope",
                shape: "target-scope",
                width: 16,
                build: |blob, bad| {
                    edit_state(blob, |state| {
                        let envelope = envelope_with_reference(field_mut(state, "components"));
                        let CborValue::Map(references) = &mut envelope[9] else {
                            panic!("references are a map")
                        };
                        array_mut(&mut references[0].1)[0] = bad;
                    })
                },
            },
        ]
    }

    #[test]
    fn fixed_id_decoders_of_collab_snapshot_keep_their_head_outcomes() {
        let blob = golden_blob("populated");
        Snapshot::decode_canonical(&blob).expect("the control snapshot decodes");
        for site in sites() {
            // Control: the edit machinery itself keeps the snapshot decodable when the element
            // is replaced by a well-formed identifier of the site's width. A scope or document
            // identifier that differs is not a decode failure of this layer.
            for (case, malformed, expected) in [
                (
                    "text",
                    CborValue::Text("x".into()),
                    CollabError::Codec(format!("invalid CBOR shape: {}", site.shape)),
                ),
                (
                    "integer",
                    CborValue::Int(7),
                    CollabError::Codec(format!("invalid CBOR shape: {}", site.shape)),
                ),
                (
                    "null",
                    CborValue::Null,
                    CollabError::Codec(format!("invalid CBOR shape: {}", site.shape)),
                ),
                (
                    "empty",
                    CborValue::Bytes(Vec::new()),
                    CollabError::InvalidIdLength {
                        expected: site.width,
                        actual: 0,
                    },
                ),
                (
                    "one short",
                    CborValue::Bytes(vec![1; site.width - 1]),
                    CollabError::InvalidIdLength {
                        expected: site.width,
                        actual: site.width - 1,
                    },
                ),
                (
                    "one long",
                    CborValue::Bytes(vec![1; site.width + 1]),
                    CollabError::InvalidIdLength {
                        expected: site.width,
                        actual: site.width + 1,
                    },
                ),
            ] {
                let mutated = (site.build)(&blob, malformed);
                let error = Snapshot::decode_canonical(&mutated).unwrap_err();
                assert_eq!(error, expected, "{} with a {case} element", site.name);
            }
        }
    }
}

/// RM4.6 P2: rule O1 and the cyclic-clock rule on the in-memory validation and graph derivation
/// paths (ADR-0022 decision 8.1, planner rulings 6 and 7).
#[cfg(test)]
mod p2_admission_tests {
    use super::*;

    fn golden_blob(id: &str) -> Vec<u8> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/conformance/vectors/block-kernel-v4-goldens.json"
        );
        let goldens: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let case = goldens["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == id)
            .unwrap();
        let text = case["snapshot_blob_hex"].as_str().unwrap();
        (0..text.len() / 2)
            .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    /// The placed golden: three actor-1 and actor-2 changes with placements, decoded in memory.
    fn placed() -> Snapshot {
        Snapshot::decode_canonical(&golden_blob("placed-hierarchy-and-lifecycle-v4"))
            .unwrap()
            .0
    }

    /// The change of the last clock entry (actor 2), which authors the concurrent placements.
    fn last_change(snapshot: &Snapshot) -> ChangeId {
        *snapshot.actor_clock.values().next_back().unwrap()
    }

    #[test]
    fn in_memory_validate_applies_rule_o1() {
        // The last change loses its dependencies, so its placements are concurrent with the 129 of
        // the components they name: rule O1 refuses the snapshot, in memory as on the decode path
        // (the golden rejection placement-entry-concurrent-with-component-creation).
        let control = placed();
        control.clone().validate().expect("the golden validates");
        let mut snapshot = placed();
        let last = last_change(&snapshot);
        snapshot.actor_dependencies.get_mut(&last).unwrap().clear();
        assert_eq!(
            snapshot.validate().map(|_| ()),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidPlacement
            ))
        );
    }

    #[test]
    fn graph_derivation_applies_rule_o1() {
        // `derive_state_from_graph` reads the causal graph of the runtime. A graph in which the
        // placements are concurrent with their creations is refused with the same class.
        let snapshot = placed();
        let mut dependencies: BTreeMap<ChangeId, BTreeSet<ChangeId>> = snapshot
            .actor_dependencies
            .iter()
            .map(|(id, deps)| (*id, deps.clone()))
            .collect();
        let last = last_change(&snapshot);
        let derive = |dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>| {
            let graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
                snapshot.version.clone(),
                snapshot
                    .actor_clock
                    .iter()
                    .map(|(key, id)| (*key, *id))
                    .collect(),
                dependencies.clone(),
                std::iter::empty(),
            )
            .unwrap();
            snapshot
                .component_kernel
                .derive_state_from_graph(snapshot.scope_id, &graph, snapshot.materialized_refs())
                .map(|_| ())
        };
        derive(&dependencies).expect("the golden graph derives");
        dependencies.get_mut(&last).unwrap().clear();
        assert_eq!(
            derive(&dependencies),
            Err(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidPlacement
            ))
        );
    }

    /// Happens-before for the test below: the setup actor 0x01 precedes every other actor, and the
    /// other actors are concurrent with each other.
    struct SetupPrecedes;

    impl collab_text::CausalContext for SetupPrecedes {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            if candidate.actor_id == current.actor_id {
                return (candidate.actor_sequence, candidate.operation_index)
                    < (current.actor_sequence, current.operation_index);
            }
            candidate.actor_id == collab_types::ActorId::from_bytes([0x01; 16])
        }
    }

    #[test]
    fn undo_then_redo_returns_byte_identical_canonical_state() {
        // Item (c) of the P2 goal at the canonical-bytes level: a concurrent entry with the lowest
        // actor sorts before the entries of the case, so inserting it undoes the whole suffix after
        // the setup and redoes it. Removing it again undoes and redoes the suffix once more, and
        // the canonical state and the snapshot blob are the bytes they were.
        let snapshot = Snapshot::decode_canonical(&golden_blob("placed-concurrent-undo-redo-v4"))
            .unwrap()
            .0;
        let original_state = snapshot.canonical_state_bytes().unwrap();
        let original_blob = snapshot.snapshot_blob_bytes().unwrap();
        let component = snapshot
            .component_kernel
            .generic_components()
            .next()
            .expect("the case holds components")
            .component_id();
        let operation =
            OperationId::new(collab_types::ActorId::from_bytes([0x00; 16]), 1, 0).unwrap();
        let mut kernel = snapshot.component_kernel.clone();
        let report = kernel
            .insert_placement(
                kernel::PlacementLogEntry {
                    operation_id: operation,
                    component_id: component,
                    action: collab_types::PlacementAction::Move {
                        target: collab_types::PlacementTarget::ScopeRoot,
                        before: collab_types::BlockRef::Start,
                        after: collab_types::BlockRef::End,
                    },
                },
                &SetupPrecedes,
            )
            .unwrap();
        assert!(
            report.undone >= 3,
            "the entry lands before {} entries",
            report.undone
        );
        assert_eq!(report.applied, report.undone + 1);
        kernel.remove_placement(&operation, &SetupPrecedes).unwrap();
        let restored = snapshot.clone().with_component_kernel(kernel);
        assert_eq!(restored.canonical_state_bytes().unwrap(), original_state);
        assert_eq!(restored.snapshot_blob_bytes().unwrap(), original_blob);
        restored
            .validate()
            .expect("the restored snapshot is admitted");
    }

    #[test]
    fn a_dependency_cycle_is_actor_clock_whether_or_not_the_log_is_empty() {
        // Planner ruling 6: the wrapper clock validation reports a cycle before any kernel
        // reduction, so a placed snapshot reports the same class as an unplaced one.
        let mut placed = placed();
        assert!(!placed.component_kernel.explicit_placement_log().is_empty());
        let first = *placed.actor_clock.values().next().unwrap();
        let last = last_change(&placed);
        placed
            .actor_dependencies
            .get_mut(&first)
            .unwrap()
            .insert(last);
        assert_eq!(
            placed.validate().map(|_| ()),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::ActorClock,
            })
        );
        let mut unplaced = Snapshot::decode_canonical(&golden_blob("populated-conflict-v4"))
            .unwrap()
            .0;
        assert!(unplaced
            .component_kernel
            .explicit_placement_log()
            .is_empty());
        let first = *unplaced.actor_clock.values().next().unwrap();
        let last = last_change(&unplaced);
        unplaced
            .actor_dependencies
            .get_mut(&first)
            .unwrap()
            .insert(last);
        assert_eq!(
            unplaced.validate().map(|_| ()),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::ActorClock,
            })
        );
    }
}

#[cfg(test)]
mod compact_actor_clock_tests {
    use super::*;
    use collab_text::{CausalContext, ProductionTextState};
    use collab_types::{ActorId, AtomRef, TextInsertRun};

    struct AlwaysPrecedes;
    impl CausalContext for AlwaysPrecedes {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            (
                candidate.actor_sequence,
                candidate.actor_id,
                candidate.operation_index,
            ) < (
                current.actor_sequence,
                current.actor_id,
                current.operation_index,
            )
        }
    }

    fn build_multi_actor_merge_snapshot() -> Snapshot {
        let doc = DocumentId::from_bytes([0x11; 16]);
        let scope = ScopeId::from_bytes([0x22; 16]);
        let actor_a = ActorId::from_bytes([0x0a; 16]);
        let actor_b = ActorId::from_bytes([0x0b; 16]);

        let mut actor_clock = BTreeMap::new();
        let mut actor_dependencies = BTreeMap::new();

        // actor_a: contiguous 1..=30 sequential chain
        let mut prev_a: Option<ChangeId> = None;
        for seq in 1..=30u64 {
            let cid = ChangeId::from_bytes([seq as u8; 32]);
            actor_clock.insert((actor_a, seq), cid);
            let mut deps = BTreeSet::new();
            if let Some(prev) = prev_a {
                deps.insert(prev);
            }
            actor_dependencies.insert(cid, deps);
            prev_a = Some(cid);
        }
        let a10 = ChangeId::from_bytes([10; 32]);
        let a30 = ChangeId::from_bytes([30; 32]);

        // actor_b seq 1: cross-actor dep on a10 (include_prev = false, extra_deps = [a10])
        let b1 = ChangeId::from_bytes([0xb1; 32]);
        actor_clock.insert((actor_b, 1), b1);
        actor_dependencies.insert(b1, BTreeSet::from([a10]));

        // actor_b seq 2: default dep on b1 (no override)
        let b2 = ChangeId::from_bytes([0xb2; 32]);
        actor_clock.insert((actor_b, 2), b2);
        actor_dependencies.insert(b2, BTreeSet::from([b1]));

        // actor_b seq 3: merge dep on b2 AND a30 (include_prev = true, extra_deps = [a30])
        let b3 = ChangeId::from_bytes([0xb3; 32]);
        actor_clock.insert((actor_b, 3), b3);
        actor_dependencies.insert(b3, BTreeSet::from([b2, a30]));

        Snapshot {
            document_id: doc,
            scope_id: scope,
            version: Version {
                actor_max: BTreeMap::from([(actor_a, 30), (actor_b, 3)]),
                heads: BTreeSet::from([b3]),
            },
            actor_clock: actor_clock.into(),
            actor_dependencies: actor_dependencies.into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        }
    }

    fn mutate_wrapper_clock(blob: &[u8], f: impl FnOnce(&mut CborValue)) -> Vec<u8> {
        let CborValue::Map(mut fields) = collab_codec::decode_canonical(blob).unwrap() else {
            panic!("expected wrapper map");
        };
        let (_, clock_val) = fields
            .iter_mut()
            .find(|(k, _)| k == &CborValue::Text("actor_clock".into()))
            .unwrap();
        f(clock_val);
        encode(&canonical_map(fields).unwrap()).unwrap()
    }

    #[test]
    fn compact_actor_clock_direct_assembly_round_trip_and_budget_measure_match_exact_cbor_values() {
        let snap = build_multi_actor_merge_snapshot();
        let assembled = snap.assemble_snapshot_blob().unwrap();
        let tree = encode(&snap.canonical_cbor().unwrap()).unwrap();
        assert_eq!(assembled.as_bytes(), tree.as_slice());

        let CborValue::Map(wrapper) = collab_codec::decode_canonical(assembled.as_bytes()).unwrap()
        else {
            panic!("expected wrapper map");
        };
        let (_, CborValue::Array(streams)) = wrapper
            .iter()
            .find(|(k, _)| k == &CborValue::Text("actor_clock".into()))
            .unwrap()
        else {
            panic!("expected actor_clock streams array");
        };
        assert_eq!(streams.len(), 2, "two actor streams, not 33 flat entries");

        // Stream 0 (actor_a): [actor_a, [[1, 960B]], []]
        let CborValue::Array(s0) = &streams[0] else {
            panic!("stream 0 array");
        };
        assert_eq!(s0.len(), 3);
        let CborValue::Array(s0_spans) = &s0[1] else {
            panic!("stream 0 spans");
        };
        assert_eq!(s0_spans.len(), 1);
        assert_eq!(s0[2], CborValue::Array(vec![]));

        // Stream 1 (actor_b): overrides at seq 1 (include_prev=false) and seq 3 (include_prev=true)
        let CborValue::Array(s1) = &streams[1] else {
            panic!("stream 1 array");
        };
        let CborValue::Array(s1_overrides) = &s1[2] else {
            panic!("stream 1 overrides");
        };
        assert_eq!(s1_overrides.len(), 2);

        let state_bytes = snap.canonical_state_bytes().unwrap();
        let measure = snap.budget_measure().unwrap();
        let expected_values = collab_codec::cbor_value_count(assembled.as_bytes())
            .unwrap()
            .max(collab_codec::cbor_value_count(&state_bytes).unwrap());
        assert_eq!(measure.bytes, assembled.as_bytes().len());
        assert_eq!(measure.values, expected_values);
        assert!(
            collab_codec::cbor_value_count(assembled.as_bytes()).unwrap() <= 40,
            "compact wrapper values must not scale with 30-change chain"
        );

        let decoded = Snapshot::decode_canonical(assembled.as_bytes()).unwrap();
        assert_eq!(decoded.actor_clock, snap.actor_clock);
        assert_eq!(decoded.actor_dependencies, snap.actor_dependencies);
        assert_eq!(decoded.version, snap.version);
        assert_eq!(
            decoded.canonical_state_bytes().unwrap(),
            snap.canonical_state_bytes().unwrap()
        );
        assert_eq!(decoded.snapshot_blob_bytes().unwrap(), assembled.as_bytes());
    }

    #[test]
    fn per_text_canonical_fragment_cache_survives_when_new_actor_edits_other_text() {
        let doc = DocumentId::from_bytes([0x33; 16]);
        let scope = ScopeId::from_bytes([0x44; 16]);
        let actor_1 = ActorId::from_bytes([0x01; 16]);
        let actor_2 = ActorId::from_bytes([0x02; 16]);

        let op_t1 = OperationId::new(actor_1, 1, 0).unwrap();
        let op_t2 = OperationId::new(actor_1, 1, 1).unwrap();
        let mut kernel = kernel::ComponentKernelMetadata::default();
        let t1 = kernel.create_root_text(op_t1).unwrap();
        let t2 = kernel.create_root_text(op_t2).unwrap();
        kernel.flatten_layers();

        let mut s1 = ProductionTextState::new(t1);
        s1.apply_insert_run(
            OperationId::new(actor_1, 2, 0).unwrap(),
            &TextInsertRun::new(t1, AtomRef::Start, AtomRef::End, "first text").unwrap(),
            &AlwaysPrecedes,
        )
        .unwrap();
        let mut s2 = ProductionTextState::new(t2);
        s2.apply_insert_run(
            OperationId::new(actor_1, 2, 1).unwrap(),
            &TextInsertRun::new(t2, AtomRef::Start, AtomRef::End, "second").unwrap(),
            &AlwaysPrecedes,
        )
        .unwrap();

        let c1 = ChangeId::from_bytes([0x11; 32]);
        let c2 = ChangeId::from_bytes([0x22; 32]);
        let texts_1 = BTreeMap::from([(t1, Arc::new(s1)), (t2, Arc::new(s2))]);
        let snap_1 = Snapshot {
            document_id: doc,
            scope_id: scope,
            version: Version {
                actor_max: BTreeMap::from([(actor_1, 2)]),
                heads: BTreeSet::from([c2]),
            },
            actor_clock: BTreeMap::from([((actor_1, 1), c1), ((actor_1, 2), c2)]).into(),
            actor_dependencies: BTreeMap::from([(c1, BTreeSet::new()), (c2, BTreeSet::from([c1]))])
                .into(),
            texts: texts_1.clone().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel.clone(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };
        let blob_1 = snap_1.snapshot_blob_bytes().unwrap();
        assert!(Snapshot::decode_canonical(&blob_1).is_ok());
        let cached_t1_before = snap_1.texts()[&t1].canonical_fragment_cached().unwrap();

        // Brand-new actor_2 (sorting after actor_1, or even actor_0 sorting BEFORE actor_1!) edits ONLY t2.
        let actor_0 = ActorId::from_bytes([0x00; 16]);
        let mut texts_2 = texts_1;
        Arc::make_mut(texts_2.get_mut(&t2).unwrap())
            .apply_insert_run(
                OperationId::new(actor_0, 1, 0).unwrap(),
                &TextInsertRun::new(t2, AtomRef::Start, AtomRef::End, "pre-").unwrap(),
                &AlwaysPrecedes,
            )
            .unwrap();
        let _ = actor_2;
        let c3 = ChangeId::from_bytes([0x33; 32]);
        let snap_2 = Snapshot {
            document_id: doc,
            scope_id: scope,
            version: Version {
                actor_max: BTreeMap::from([(actor_0, 1), (actor_1, 2)]),
                heads: BTreeSet::from([c3]),
            },
            actor_clock: BTreeMap::from([
                ((actor_0, 1), c3),
                ((actor_1, 1), c1),
                ((actor_1, 2), c2),
            ])
            .into(),
            actor_dependencies: BTreeMap::from([
                (c1, BTreeSet::new()),
                (c2, BTreeSet::from([c1])),
                (c3, BTreeSet::from([c2])),
            ])
            .into(),
            texts: texts_2.into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel,
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };
        let blob_2 = snap_2.snapshot_blob_bytes().unwrap();
        assert!(Snapshot::decode_canonical(&blob_2).is_ok());

        assert!(Arc::ptr_eq(&snap_1.texts()[&t1], &snap_2.texts()[&t1]));
        assert!(Arc::ptr_eq(
            &cached_t1_before,
            &snap_2.texts()[&t1].canonical_fragment_cached().unwrap()
        ));
    }

    #[test]
    fn compact_actor_clock_enforces_bijectivity_and_structural_rejections() {
        let actor_a = ActorId::from_bytes([0x0a; 16]);
        let actor_b = ActorId::from_bytes([0x0b; 16]);
        let c1 = ChangeId::from_bytes([0x01; 32]);
        let c2 = ChangeId::from_bytes([0x02; 32]);
        let c3 = ChangeId::from_bytes([0x03; 32]);
        let b1 = ChangeId::from_bytes([0xb1; 32]);

        let snap = Snapshot {
            document_id: DocumentId::from_bytes([0x55; 16]),
            scope_id: ScopeId::from_bytes([0x66; 16]),
            version: Version {
                actor_max: BTreeMap::from([(actor_a, 3), (actor_b, 1)]),
                heads: BTreeSet::from([b1, c3]),
            },
            actor_clock: BTreeMap::from([
                ((actor_a, 1), c1),
                ((actor_a, 2), c2),
                ((actor_a, 3), c3),
                ((actor_b, 1), b1),
            ])
            .into(),
            actor_dependencies: BTreeMap::from([
                (c1, BTreeSet::new()),
                (c2, BTreeSet::from([c1])),
                (c3, BTreeSet::from([c2])),
                (b1, BTreeSet::from([c1])),
            ])
            .into(),
            texts: BTreeMap::new().into(),
            comments: BTreeMap::new().into(),
            quarantined: Vec::new(),
            component_kernel: kernel::ComponentKernelMetadata::default(),
            canonical_state_cache: CanonicalBytesCache::new(),
            snapshot_blob_cache: CanonicalBytesCache::new(),
            state_hash_cache: StateHashCache::new(),
        };
        let base_blob = snap.snapshot_blob_bytes().unwrap();
        assert!(Snapshot::decode_canonical(&base_blob).is_ok());

        let stream = |actor: ActorId, spans: Vec<CborValue>, overrides: Vec<CborValue>| {
            CborValue::Array(vec![
                actor.to_cbor(),
                CborValue::Array(spans),
                CborValue::Array(overrides),
            ])
        };
        let span = |start: u64, bytes: &[u8]| {
            CborValue::Array(vec![
                CborValue::Int(i128::from(start)),
                CborValue::Bytes(bytes.to_vec()),
            ])
        };
        let ov = |seq: u64, include_prev: bool, extras: Vec<ChangeId>| {
            CborValue::Array(vec![
                CborValue::Int(i128::from(seq)),
                CborValue::Bool(include_prev),
                CborValue::Array(extras.into_iter().map(|id| id.to_cbor()).collect()),
            ])
        };

        let mut a_123 = Vec::with_capacity(96);
        a_123.extend_from_slice(c1.as_bytes());
        a_123.extend_from_slice(c2.as_bytes());
        a_123.extend_from_slice(c3.as_bytes());

        // 1. Empty spans -> Structural
        let empty_spans = mutate_wrapper_clock(&base_blob, |clock| {
            let CborValue::Array(streams) = clock else {
                unreachable!()
            };
            streams[0] = stream(actor_a, vec![], vec![]);
        });
        assert!(matches!(
            Snapshot::decode_canonical(&empty_spans),
            Err(CollabError::Structural(_))
        ));

        // 2. change_ids.len() == 0 or len % 32 != 0 -> Structural
        for bad_len in [0usize, 31, 33] {
            let bad_cids = mutate_wrapper_clock(&base_blob, |clock| {
                let CborValue::Array(streams) = clock else {
                    unreachable!()
                };
                streams[0] = stream(actor_a, vec![span(1, &vec![0xaa; bad_len])], vec![]);
            });
            assert!(
                matches!(
                    Snapshot::decode_canonical(&bad_cids),
                    Err(CollabError::Structural(_))
                ),
                "bad change_ids len {bad_len}"
            );
        }

        // 3. Overlapping spans, duplicate (actor_id, seq), or duplicate ChangeId -> Structural
        let mut a_12 = Vec::with_capacity(64);
        a_12.extend_from_slice(c1.as_bytes());
        a_12.extend_from_slice(c2.as_bytes());
        let overlapping = mutate_wrapper_clock(&base_blob, |clock| {
            let CborValue::Array(streams) = clock else {
                unreachable!()
            };
            streams[0] = stream(
                actor_a,
                vec![span(1, &a_12), span(2, c3.as_bytes())],
                vec![],
            );
        });
        assert!(matches!(
            Snapshot::decode_canonical(&overlapping),
            Err(CollabError::Structural(_))
        ));

        let mut dup_cid = Vec::with_capacity(96);
        dup_cid.extend_from_slice(c1.as_bytes());
        dup_cid.extend_from_slice(c1.as_bytes());
        dup_cid.extend_from_slice(c3.as_bytes());
        let dup_change_id = mutate_wrapper_clock(&base_blob, |clock| {
            let CborValue::Array(streams) = clock else {
                unreachable!()
            };
            streams[0] = stream(actor_a, vec![span(1, &dup_cid)], vec![]);
        });
        assert!(matches!(
            Snapshot::decode_canonical(&dup_change_id),
            Err(CollabError::Structural(_))
        ));

        // 4. Adjacent spans [[1, c1], [2, c2_c3]] -> InvalidSnapshot::CanonicalCache
        let mut a_23 = Vec::with_capacity(64);
        a_23.extend_from_slice(c2.as_bytes());
        a_23.extend_from_slice(c3.as_bytes());
        let adjacent = mutate_wrapper_clock(&base_blob, |clock| {
            let CborValue::Array(streams) = clock else {
                unreachable!()
            };
            streams[0] = stream(
                actor_a,
                vec![span(1, c1.as_bytes()), span(2, &a_23)],
                vec![ov(2, false, vec![c1])],
            );
        });
        assert_eq!(
            Snapshot::decode_canonical(&adjacent),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::CanonicalCache
            })
        );

        // 5. Duplicate stream actor with disjoint spans [actor_a(1), actor_a(3)] -> CanonicalCache
        let dup_stream_disjoint = mutate_wrapper_clock(&base_blob, |clock| {
            let CborValue::Array(streams) = clock else {
                unreachable!()
            };
            let s_b = streams[1].clone();
            *streams = vec![
                stream(actor_a, vec![span(1, c1.as_bytes())], vec![]),
                stream(actor_a, vec![span(3, c3.as_bytes())], vec![]),
                s_b,
            ];
        });
        assert_eq!(
            Snapshot::decode_canonical(&dup_stream_disjoint),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::CanonicalCache
            })
        );

        // 6. Redundant default override ([1, false, []] or [2, true, []]) -> CanonicalCache
        for bad_ov in [ov(1, false, vec![]), ov(2, true, vec![])] {
            let redundant = mutate_wrapper_clock(&base_blob, |clock| {
                let CborValue::Array(streams) = clock else {
                    unreachable!()
                };
                streams[0] = stream(actor_a, vec![span(1, &a_123)], vec![bad_ov.clone()]);
            });
            assert_eq!(
                Snapshot::decode_canonical(&redundant),
                Err(CollabError::InvalidSnapshot {
                    invariant: SnapshotInvariant::CanonicalCache
                })
            );
        }

        // 7. include_prev == true at span start ([1, true, [b1]]) -> CanonicalCache
        let include_prev_at_start = mutate_wrapper_clock(&base_blob, |clock| {
            let CborValue::Array(streams) = clock else {
                unreachable!()
            };
            streams[0] = stream(actor_a, vec![span(1, &a_123)], vec![ov(1, true, vec![b1])]);
        });
        assert_eq!(
            Snapshot::decode_canonical(&include_prev_at_start),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::CanonicalCache
            })
        );

        // 8. prev_in_span inside extra_deps:
        //    - include_prev == true -> Structural (duplicate direct dependency)
        //    - include_prev == false -> CanonicalCache (must use include_prev = true)
        let prev_with_true = mutate_wrapper_clock(&base_blob, |clock| {
            let CborValue::Array(streams) = clock else {
                unreachable!()
            };
            streams[0] = stream(actor_a, vec![span(1, &a_123)], vec![ov(2, true, vec![c1])]);
        });
        assert!(matches!(
            Snapshot::decode_canonical(&prev_with_true),
            Err(CollabError::Structural(_))
        ));

        let prev_with_false = mutate_wrapper_clock(&base_blob, |clock| {
            let CborValue::Array(streams) = clock else {
                unreachable!()
            };
            streams[0] = stream(actor_a, vec![span(1, &a_123)], vec![ov(2, false, vec![c1])]);
        });
        assert_eq!(
            Snapshot::decode_canonical(&prev_with_false),
            Err(CollabError::InvalidSnapshot {
                invariant: SnapshotInvariant::CanonicalCache
            })
        );

        // 9. Override seq outside stream's spans -> Structural
        for out_of_span_seq in [0u64, 4, 99] {
            let out_of_span = mutate_wrapper_clock(&base_blob, |clock| {
                let CborValue::Array(streams) = clock else {
                    unreachable!()
                };
                streams[0] = stream(
                    actor_a,
                    vec![span(1, &a_123)],
                    vec![ov(out_of_span_seq, false, vec![b1])],
                );
            });
            assert!(
                matches!(
                    Snapshot::decode_canonical(&out_of_span),
                    Err(CollabError::Structural(_))
                ),
                "override seq {out_of_span_seq} outside span 1..=3"
            );
        }
    }
}
