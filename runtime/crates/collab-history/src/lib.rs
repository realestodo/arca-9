use collab_types::identifier_cbor::{
    anchor_association_from_u64, anchor_association_to_u64, atom_ref_from_cbor, atom_ref_to_cbor,
    text_anchor_from_cbor, text_anchor_to_cbor, CborId,
};
pub use collab_types::identifier_cbor::{
    block_ref_from_cbor, block_ref_to_cbor, operation_id_from_cbor, operation_id_to_cbor,
    placement_target_from_cbor, placement_target_to_cbor,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use collab_codec::{
    canonical_map, decode_canonical_with_limits, encode, expect_array, expect_array_min,
    expect_bytes, expect_i64, expect_text, expect_u64, CborValue, DecodeLimits,
};
use collab_types::inline_catalog::{validate_inline, InlineKind};
use collab_types::mark_catalog::validate_mark;
use collab_types::{
    ActorId, AnchorAssociation, ArtifactKind, AtomInterval, CanonicalValue, ChangeId,
    ChangeMetadata, ChangeSetHash, CollabError, CommentAppendMessage, CommentCreate, CommentId,
    CommentMessage, CommentSetStatus, CommentStatus, ComponentCreate, ComponentId,
    ComponentPlacementOp, ComponentReference, ComponentSetField, DefinitionKey, DocumentId,
    LimitKind, MarkBoundaryMode, MarkMask, MarkValue, MetadataValue, Operation, OperationId,
    PinnedDefinitionKey, PlacementAction, PlacementTarget, ProtectedAction,
    ProtectedDefinitionRule, RegistryAppend, Result, RuntimeConfig, ScopeId, ScopePolicyEntry,
    ScopePolicyState, ScopePolicyV1, ScopeRootLeading, ScopeRootLeadingEntry, ScopeRootPolicy,
    TextAnchor, TextDeleteAtoms, TextId, TextInsertInline, TextInsertRun, TextMarkSpan,
    TextPolicyOverride, TextRange, TransactionId, CHANGE_FORMAT_VERSION,
};
use sha2::{Digest, Sha256};

mod host_command;
pub use host_command::{
    decode_bulk_host_command, decode_bulk_host_step, decode_created_identities,
    decode_host_command, decode_host_command_with_limits, decode_host_precondition,
    decode_host_step, encode_created_identities, encode_host_command,
    encode_host_conditional_transaction, encode_host_precondition, encode_host_step,
    encode_host_transaction, host_precondition_from_cbor, host_precondition_to_cbor, HostCommand,
    HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG, HOST_COMMAND_STEP_TAGS, HOST_COMMAND_TRANSACTION_TAG,
    MAX_BULK_HOST_COMMAND_BYTES, MAX_BULK_HOST_COMMAND_OPS, MAX_HOST_PRECONDITIONS,
};
mod read_surface;
pub use collab_types::{SeedTextRunSpan, SuccessorIdMap};
pub use read_surface::{
    decode_budget_report_view, decode_comment_view, decode_component_view, decode_document_view,
    decode_effective_registry_view, decode_placement_diagnostics_view, decode_read_batch_view,
    decode_read_query, decode_reference_resolution_view, decode_scope_policy_view,
    decode_subtree_view, decode_successor_id_map, decode_text_view, encode_budget_report_view,
    encode_comment_ids, encode_comment_view, encode_component_children, encode_component_view,
    encode_document_view, encode_effective_registry_view, encode_placement_diagnostics_view,
    encode_read_batch_view, encode_read_query, encode_reference_resolution_view, encode_root_texts,
    encode_scope_policy_view, encode_subtree_view, encode_successor_id_map, encode_text_view,
    sha256_bytes, BudgetDimensionView, BudgetReportView, BudgetTier, CommentView, ComponentView,
    DocumentView, EffectiveRegistryEntry, FieldView, InlineView, MarkRangeView,
    PlacementDiagnosticView, PlacementDiagnosticsView, ReadBatchView, ReadQuery,
    ReferenceResolutionView, SubtreeView, TextView, BUDGET_REPORT_VIEW_VERSION,
    MAX_READ_BATCH_QUERIES, READ_QUERY_TAGS, SUCCESSOR_ID_MAP_VERSION,
};
mod reapply_plan;
pub use reapply_plan::{
    decode_atomic_group_extension, decode_checkpoint_restore_extension, decode_lineage_extension,
    decode_predecessor_link, decode_seal_link, decode_successor_reapply_plan,
    derive_successor_seed_actor, encode_atomic_group_extension,
    encode_checkpoint_restore_extension, encode_lineage_extension,
    encode_lineage_extension_with_checkpoint_restore, encode_predecessor_link, encode_seal_link,
    encode_successor_reapply_plan, AtomicGroupExtension, CheckpointRestoreExtension,
    ReapplyBlockRef, ReapplyFieldKey, ReapplyIdRef, ReapplyPlacementTarget, ReapplyReference,
    ReapplySkipReason, ReapplySkippedItem, ReapplyStep, ReapplyTextPos, ReapplyTextSpan,
    SuccessorReapplyPlan, ATOMIC_GROUP_EXTENSION_KIND, CHECKPOINT_RESTORE_EXTENSION_KIND,
    SUCCESSOR_REAPPLY_PLAN_VERSION,
};

const CHANGE_DOMAIN: &[u8] = b"collab-runtime/change/v2";
pub const SUPPORTED_CHANGE_FORMAT_VERSIONS: &[u64] = &[CHANGE_FORMAT_VERSION as u64];
pub const TRANSACTION_ID_DOMAIN: &[u8] = b"collab-runtime/transaction-id/v1";
const CHANGE_SET_DOMAIN: &[u8] = b"collab-runtime/change-set/v1";
pub const TEXT_ANCHOR_FORMAT_VERSION: u16 = 1;

pub fn encode_text_anchor_v1(anchor: &TextAnchor) -> Result<Vec<u8>> {
    encode(&text_anchor_to_cbor(anchor)).map_err(codec_error)
}

pub fn decode_text_anchor(version: u64, bytes: &[u8]) -> Result<TextAnchor> {
    decode_text_anchor_with_limits(version, bytes, DecodeLimits::text_anchor())
}

pub fn decode_text_anchor_with_limits(
    version: u64,
    bytes: &[u8],
    limits: DecodeLimits,
) -> Result<TextAnchor> {
    if version != u64::from(TEXT_ANCHOR_FORMAT_VERSION) {
        return Err(CollabError::UnsupportedArtifactVersion {
            artifact: ArtifactKind::TextAnchor,
            requested: version,
            supported: &[TEXT_ANCHOR_FORMAT_VERSION as u64],
        });
    }
    let limits = limits.tighten_with(DecodeLimits::text_anchor());
    text_anchor_from_cbor(decode_canonical_with_limits(bytes, limits).map_err(codec_error)?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeBody {
    format_version: u16,
    document_id: DocumentId,
    scope_id: ScopeId,
    actor_id: ActorId,
    actor_sequence: u64,
    dependencies: Vec<ChangeId>,
    transaction_id: TransactionId,
    metadata: ChangeMetadata,
    operations: Vec<Operation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeBodyInit {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub actor_id: ActorId,
    pub actor_sequence: u64,
    pub dependencies: Vec<ChangeId>,
    pub transaction_id: TransactionId,
    pub metadata: ChangeMetadata,
    pub operations: Vec<Operation>,
}

impl ChangeBody {
    pub fn new(init: ChangeBodyInit) -> Result<Self> {
        if init.actor_sequence == 0 {
            return Err(CollabError::InvalidActorSequence);
        }
        if init.operations.is_empty() {
            return Err(CollabError::EmptyOperations);
        }
        validate_operations(&init.operations)?;
        let mut dependencies = init.dependencies;
        dependencies.sort();
        dependencies.dedup();
        Ok(Self {
            format_version: CHANGE_FORMAT_VERSION,
            document_id: init.document_id,
            scope_id: init.scope_id,
            actor_id: init.actor_id,
            actor_sequence: init.actor_sequence,
            dependencies,
            transaction_id: init.transaction_id,
            metadata: init.metadata,
            operations: init.operations,
        })
    }

    pub fn operation_id(&self, operation_index: usize) -> Result<OperationId> {
        let operation_index =
            u32::try_from(operation_index).map_err(|_| CollabError::InvalidOperationIndex)?;
        OperationId::new(self.actor_id, self.actor_sequence, operation_index)
    }

    pub fn format_version(&self) -> u16 {
        self.format_version
    }

    pub fn document_id(&self) -> DocumentId {
        self.document_id
    }

    pub fn scope_id(&self) -> ScopeId {
        self.scope_id
    }

    pub fn actor_id(&self) -> ActorId {
        self.actor_id
    }

    pub fn actor_sequence(&self) -> u64 {
        self.actor_sequence
    }

    pub fn dependencies(&self) -> &[ChangeId] {
        &self.dependencies
    }

    pub fn transaction_id(&self) -> TransactionId {
        self.transaction_id
    }

    pub fn metadata(&self) -> &ChangeMetadata {
        &self.metadata
    }

    pub fn operations(&self) -> &[Operation] {
        &self.operations
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        encode(&self.to_cbor()?).map_err(codec_error)
    }

    pub fn change_id(&self) -> Result<ChangeId> {
        change_id_for_bytes(&self.canonical_bytes()?)
    }

    pub fn decode_canonical(bytes: &[u8]) -> Result<Self> {
        Self::decode_canonical_with_config(bytes, &RuntimeConfig::default())
    }

    pub fn decode_canonical_with_config(bytes: &[u8], config: &RuntimeConfig) -> Result<Self> {
        let max_change_bytes = config.effective_max_change_bytes();
        if bytes.len() > max_change_bytes {
            return Err(CollabError::limit_exceeded(
                LimitKind::ChangeBytes,
                bytes.len(),
                max_change_bytes,
            ));
        }
        let value = decode_canonical_with_limits(bytes, DecodeLimits::change(max_change_bytes))
            .map_err(codec_error)?;
        Self::from_cbor(value)
    }

    fn to_cbor(&self) -> Result<CborValue> {
        Ok(CborValue::Array(vec![
            CborValue::Int(self.format_version as i128),
            self.document_id.to_cbor(),
            self.scope_id.to_cbor(),
            self.actor_id.to_cbor(),
            CborValue::Int(self.actor_sequence as i128),
            CborValue::Array(self.dependencies.iter().map(|id| id.to_cbor()).collect()),
            self.transaction_id.to_cbor(),
            metadata_to_cbor(&self.metadata)?,
            CborValue::Array(
                self.operations
                    .iter()
                    .map(operation_to_cbor)
                    .collect::<Result<Vec<_>>>()?,
            ),
        ]))
    }

    fn from_cbor(value: CborValue) -> Result<Self> {
        let mut items = expect_array(value, 9, "change-body").map_err(codec_error)?;
        let operations = pop(&mut items);
        let metadata = pop(&mut items);
        let transaction_id = pop(&mut items);
        let dependencies = pop(&mut items);
        let actor_sequence = pop(&mut items);
        let actor_id = pop(&mut items);
        let scope_id = pop(&mut items);
        let document_id = pop(&mut items);
        let format_version = pop(&mut items);

        let format_version = expect_u64(format_version, "format-version").map_err(codec_error)?;
        if !SUPPORTED_CHANGE_FORMAT_VERSIONS.contains(&format_version) {
            return Err(CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::ChangeBody,
                requested: format_version,
                supported: SUPPORTED_CHANGE_FORMAT_VERSIONS,
            });
        }
        let document_id = DocumentId::from_cbor_as(document_id, "document-id")?;
        let scope_id = ScopeId::from_cbor_as(scope_id, "scope-id")?;
        let actor_id = ActorId::from_cbor_as(actor_id, "actor-id")?;
        let actor_sequence = expect_u64(actor_sequence, "actor-sequence").map_err(codec_error)?;
        let dependencies = match dependencies {
            CborValue::Array(items) => {
                let mut deps: Vec<ChangeId> = Vec::with_capacity(items.len());
                for item in items {
                    let dependency = ChangeId::from_cbor_as(item, "dependency")?;
                    // The dependency list is a set encoded in ascending
                    // order. Normalizing a received list instead would give
                    // one logical change a second ChangeId, because the
                    // ChangeId hashes the received bytes.
                    if deps.last().is_some_and(|previous| *previous >= dependency) {
                        return Err(CollabError::Structural(
                            "dependencies must be strictly ascending".into(),
                        ));
                    }
                    deps.push(dependency);
                }
                deps
            }
            _ => {
                return Err(CollabError::Structural(
                    "dependencies must be an array".into(),
                ))
            }
        };
        let transaction_id = TransactionId::from_cbor_as(transaction_id, "transaction-id")?;
        let metadata = metadata_from_cbor(metadata)?;
        let operations = match operations {
            CborValue::Array(items) if !items.is_empty() => items
                .into_iter()
                .map(operation_from_cbor)
                .collect::<Result<Vec<_>>>()?,
            _ => return Err(CollabError::EmptyOperations),
        };
        Self::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id,
            actor_sequence,
            dependencies,
            transaction_id,
            metadata,
            operations,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedChange {
    id: ChangeId,
    canonical_bytes: Vec<u8>,
    body: ChangeBody,
}

pub type ChangeRecord = ValidatedChange;

impl ValidatedChange {
    pub fn from_body(body: ChangeBody) -> Result<Self> {
        let canonical_bytes = body.canonical_bytes()?;
        // A replica decodes a change under the decode limits of the change profile (nesting depth,
        // container and text sizes), so a change that this runtime authors must respect them too:
        // whatever the author commits, a replica applies (step 2 review, finding R7). The byte
        // limit is the size of the change itself, so only the structural limits can refuse it.
        decode_canonical_with_limits(
            &canonical_bytes,
            DecodeLimits::change(canonical_bytes.len()),
        )
        .map_err(CollabError::from)?;
        let id = change_id_for_bytes(&canonical_bytes)?;
        Ok(Self {
            id,
            canonical_bytes,
            body,
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        Self::decode_with_config(bytes, &RuntimeConfig::default())
    }

    pub fn decode_with_config(bytes: &[u8], config: &RuntimeConfig) -> Result<Self> {
        let body = ChangeBody::decode_canonical_with_config(bytes, config)?;
        let id = change_id_for_bytes(bytes)?;
        let mut canonical_bytes = Vec::new();
        canonical_bytes
            .try_reserve_exact(bytes.len())
            .map_err(|_| CollabError::AllocationFailed {
                resource: "change_canonical_bytes",
                requested: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            })?;
        canonical_bytes.extend_from_slice(bytes);
        let record = Self {
            id,
            canonical_bytes,
            body,
        };
        validate_record_limits(&record, config)?;
        Ok(record)
    }

    pub fn id(&self) -> ChangeId {
        self.id
    }

    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical_bytes
    }

    pub fn body(&self) -> &ChangeBody {
        &self.body
    }

    /// Re-validates this record against a (possibly stricter) admission
    /// configuration without re-decoding. Decode-once ingress paths call this
    /// so a laxer edge decode cannot bypass a stricter local profile; the
    /// checks are exactly the ones `decode_with_config` runs after decoding.
    pub fn validate_limits(&self, config: &RuntimeConfig) -> Result<()> {
        validate_record_limits(self, config)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Version {
    pub actor_max: BTreeMap<ActorId, u64>,
    pub heads: BTreeSet<ChangeId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngestStatus {
    Accepted {
        promoted: Vec<ChangeId>,
        rebuild_required: bool,
    },
    Pending,
    Duplicate,
    Quarantined {
        canonical: ChangeId,
        quarantined: ChangeId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingForkAction {
    ViolatesPreviousActorDependency(ChangeId),
    ConflictingReady {
        pending_id: ChangeId,
        existing_id: ChangeId,
        existing_is_compacted: bool,
    },
}

pub mod instrumentation;
mod staging;
mod version_vector;

pub use staging::GraphSavepoint;

#[cfg(test)]
thread_local! {
    /// Dependency-set lookups made on this thread (test builds only). Happens-before
    /// queries must answer from the version vectors without reading any dependency set.
    static DEPENDENCY_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Debug, Clone, Default)]
pub struct ChangeGraph {
    // Accepted and pending records are stored behind `Arc` so a clone of the
    // graph copies only the BTreeMap spines plus refcount bumps instead of
    // deep-copying every record's canonical bytes and operations. Records are
    // immutable after admission (never mutated in place), so the sharing is
    // sound. A remote apply no longer clones the graph: it stages it through
    // savepoints (RM4.6 P5), and a clone is left for the rare paths.
    accepted: BTreeMap<ChangeId, Arc<ChangeRecord>>,
    pending: BTreeMap<ChangeId, Arc<ChangeRecord>>,
    pending_bytes: usize,
    quarantined: BTreeSet<ChangeId>,
    // The members of `quarantined` whose branch failed semantic validation after the change was
    // stored (RM4.5 review fix F1). They keep their dependents out of the accepted set, but they
    // are not canonical state: a replica that received the same change when it was ready refused
    // it and forgot it, so the canonical quarantine list must not tell the two apart. Never
    // serialized.
    semantic_quarantined: BTreeSet<ChangeId>,
    compacted_actor_clock_index: BTreeMap<(ActorId, u64), ChangeId>,
    compacted_dependencies: BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    // Reverse membership set of the compacted actor-clock index. The compacted
    // index is immutable after construction, so this is derived once and used
    // for O(log n) membership instead of O(n) `.values()` scans on the ingest
    // dedup and dependency-proof hot paths. Never serialized.
    compacted_change_ids: BTreeSet<ChangeId>,
    // Frontier of the compacted coverage. A rebuild after quarantine replays
    // the surviving accepted records on top of it, so a quarantined branch
    // that had superseded compacted heads restores them. Never serialized.
    compacted_heads: BTreeSet<ChangeId>,
    actor_clock_index: BTreeMap<(ActorId, u64), ChangeId>,
    pending_clock_index: BTreeMap<(ActorId, u64), ChangeId>,
    actor_max: BTreeMap<ActorId, u64>,
    heads: BTreeSet<ChangeId>,
    // Derived promotion indexes (never serialized). `pending_dependents` maps
    // each dependency id to the pending records waiting on it and
    // `pending_by_actor_clock` keys every pending record by its actor clock
    // (covering forks, unlike `pending_clock_index`'s single winner).
    // `promotion_candidates` is drained by promote_ready and is maintained as
    // a superset of the pending records that could be ready or violating;
    // every candidate is re-verified when popped, so stale entries are
    // harmless.
    pending_dependents: BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    pending_by_actor_clock: BTreeMap<(ActorId, u64), BTreeSet<ChangeId>>,
    promotion_candidates: BTreeSet<ChangeId>,
    // Reverse dependency index over accepted records (dependency id, which
    // may be compacted, -> accepted ids that directly depend on it). Joined
    // with `pending_dependents` it closes a quarantine doom branch with one
    // reverse BFS instead of the historical whole-map fixpoint sweep.
    // Maintained at the three accepted-map mutation sites: accept_ready
    // inserts edges, rebuild_indexes_from_accepted clears and re-derives
    // them, and compaction clears the index (no accepted records remain).
    accepted_dependents: BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    // Per-change version vectors (RM4.2 item 5, CO4): derived local state, never
    // serialized. Only accepted and compacted changes have entries, so a pending,
    // quarantined, or unknown identity answers false in every query.
    actor_slots: BTreeMap<ActorId, u32>,
    positions: BTreeMap<ChangeId, (u32, u64)>,
    vectors: BTreeMap<ChangeId, version_vector::Vector>,
    // The staging journal (RM4.6 P5, audit CO5): present only while a savepoint is open, never cloned,
    // never part of the state. See the `staging` module.
    staging: staging::StagingSlot,
}

impl ChangeGraph {
    pub fn accepted(&self) -> &BTreeMap<ChangeId, Arc<ChangeRecord>> {
        // Storage read: counted with `record` and `direct_dependencies` so that a
        // breadth-first fallback over stored records cannot bypass the counter (RM4.2 item 9).
        #[cfg(test)]
        DEPENDENCY_LOOKUPS.with(|lookups| lookups.set(lookups.get() + 1));
        &self.accepted
    }

    pub fn pending(&self) -> &BTreeMap<ChangeId, Arc<ChangeRecord>> {
        &self.pending
    }

    pub fn quarantined(&self) -> &BTreeSet<ChangeId> {
        &self.quarantined
    }

    /// The quarantined changes that are canonical state: the losers of an actor fork and the
    /// branches that depend on them. A change that failed semantic validation after it was stored
    /// (see `quarantine_semantic_failure`) is not listed, because a replica that received it when
    /// it was ready refuses it without any record, and the canonical state must not depend on
    /// which of the two paths the change took.
    pub fn canonical_quarantined(&self) -> impl Iterator<Item = ChangeId> + '_ {
        self.quarantined
            .difference(&self.semantic_quarantined)
            .copied()
    }

    pub fn from_snapshot_coverage_with_dependencies(
        version: Version,
        actor_clock_index: BTreeMap<(ActorId, u64), ChangeId>,
        compacted_dependencies: BTreeMap<ChangeId, BTreeSet<ChangeId>>,
        quarantined: impl IntoIterator<Item = ChangeId>,
    ) -> Result<Self> {
        validate_snapshot_coverage(&version, &actor_clock_index)?;
        let compacted_change_ids = actor_clock_index.values().copied().collect::<BTreeSet<_>>();
        if compacted_dependencies
            .keys()
            .any(|id| !compacted_change_ids.contains(id))
            || compacted_dependencies
                .values()
                .flatten()
                .any(|id| !compacted_change_ids.contains(id))
        {
            return Err(CollabError::Structural(
                "compacted dependency graph is not causally closed".into(),
            ));
        }
        // Same-actor predecessor edge (SPEC-002 section 5): a covered change at sequence s > 1
        // whose predecessor at s - 1 is covered must name that predecessor in its set. Without
        // the edge the set is not a chain, and the version vectors would describe a history
        // that is not the actor's stream (RM4.2 item 10).
        for (&(actor_id, sequence), &id) in &actor_clock_index {
            if sequence <= 1 {
                continue;
            }
            let Some(&previous) = actor_clock_index.get(&(actor_id, sequence - 1)) else {
                continue;
            };
            let has_edge = compacted_dependencies
                .get(&id)
                .is_some_and(|dependencies| dependencies.contains(&previous));
            if !has_edge {
                return Err(CollabError::Structural(
                    "compacted dependency set lacks the same-actor predecessor edge".into(),
                ));
            }
        }
        let mut graph = Self {
            accepted: BTreeMap::new(),
            pending: BTreeMap::new(),
            pending_bytes: 0,
            quarantined: quarantined.into_iter().collect(),
            semantic_quarantined: BTreeSet::new(),
            compacted_actor_clock_index: actor_clock_index,
            compacted_dependencies,
            compacted_change_ids,
            compacted_heads: version.heads.clone(),
            actor_clock_index: BTreeMap::new(),
            pending_clock_index: BTreeMap::new(),
            actor_max: version.actor_max,
            heads: version.heads,
            pending_dependents: BTreeMap::new(),
            pending_by_actor_clock: BTreeMap::new(),
            promotion_candidates: BTreeSet::new(),
            accepted_dependents: BTreeMap::new(),
            actor_slots: BTreeMap::new(),
            positions: BTreeMap::new(),
            vectors: BTreeMap::new(),
            staging: staging::StagingSlot::default(),
        };
        graph.install_compacted_versions()?;
        Ok(graph)
    }

    pub fn version(&self) -> Version {
        Version {
            actor_max: self.actor_max.clone(),
            heads: self.heads.clone(),
        }
    }

    pub fn actor_clock_index(&self) -> BTreeMap<(ActorId, u64), ChangeId> {
        let mut out = self.compacted_actor_clock_index.clone();
        out.extend(
            self.actor_clock_index
                .iter()
                .map(|(clock, id)| (*clock, *id)),
        );
        out
    }

    /// Merged (compacted then live) actor-clock entries in ascending key
    /// order, the live index overriding the compacted one on a shared key —
    /// exactly the view `actor_clock_index` materializes, without the
    /// O(total changes) clone. This feeds the canonical state encoding, which
    /// runs on every state hash, so key order must stay identical to the
    /// merged map's iteration order.
    pub fn actor_clock_entries(&self) -> impl Iterator<Item = ((ActorId, u64), ChangeId)> + '_ {
        let mut compacted = self.compacted_actor_clock_index.iter().peekable();
        let mut live = self.actor_clock_index.iter().peekable();
        std::iter::from_fn(move || match (compacted.peek(), live.peek()) {
            (Some((compacted_key, _)), Some((live_key, _))) => match compacted_key.cmp(live_key) {
                Ordering::Less => compacted.next().map(|(key, id)| (*key, *id)),
                Ordering::Greater => live.next().map(|(key, id)| (*key, *id)),
                Ordering::Equal => {
                    compacted.next();
                    live.next().map(|(key, id)| (*key, *id))
                }
            },
            (Some(_), None) => compacted.next().map(|(key, id)| (*key, *id)),
            (None, Some(_)) => live.next().map(|(key, id)| (*key, *id)),
            (None, None) => None,
        })
    }

    pub fn direct_dependencies(&self, id: ChangeId) -> impl Iterator<Item = &ChangeId> {
        #[cfg(test)]
        DEPENDENCY_LOOKUPS.with(|lookups| lookups.set(lookups.get() + 1));
        self.accepted
            .get(&id)
            .into_iter()
            .flat_map(|record| record.body().dependencies.iter())
            .chain(
                self.compacted_dependencies
                    .get(&id)
                    .into_iter()
                    .flat_map(|dependencies| dependencies.iter()),
            )
    }

    pub fn previous_change_for_actor(&self, actor_id: ActorId) -> Option<ChangeId> {
        let sequence = self.actor_max.get(&actor_id)?;
        self.change_id_for_actor_clock(actor_id, *sequence)
    }

    pub fn head_count(&self) -> usize {
        self.heads.len()
    }

    pub fn heads_len_after_accepting(&self, record: &ChangeRecord) -> usize {
        if self.heads.contains(&record.id()) {
            return self.heads.len();
        }
        let removed = record
            .body()
            .dependencies()
            .iter()
            .filter(|dep| self.heads.contains(dep))
            .count();
        self.heads.len().saturating_sub(removed).saturating_add(1)
    }

    pub fn is_compacted_actor_clock(&self, actor_id: ActorId, sequence: u64) -> bool {
        self.compacted_actor_clock_index
            .contains_key(&(actor_id, sequence))
    }

    pub fn min_pending_for_actor_clock(
        &self,
        actor_id: ActorId,
        sequence: u64,
    ) -> Option<ChangeId> {
        self.pending_clock_index.get(&(actor_id, sequence)).copied()
    }

    pub fn clone_compacted_base(&self) -> Result<Self> {
        if self.compacted_change_ids.is_empty() {
            return Ok(Self::default());
        }
        let version = Version {
            actor_max: actor_max_from_compacted_index(&self.compacted_actor_clock_index),
            heads: self.compacted_heads.clone(),
        };
        Self::from_snapshot_coverage_with_dependencies(
            version,
            self.compacted_actor_clock_index.clone(),
            self.compacted_dependencies.clone(),
            Vec::new(),
        )
    }

    pub fn canonical_dependencies_for_actor(&self, actor_id: ActorId) -> Vec<ChangeId> {
        let mut deps = BTreeSet::new();
        if let Some(previous) = self.previous_change_for_actor(actor_id) {
            deps.insert(previous);
        }
        for &head in &self.heads {
            if deps.len() >= collab_types::MAX_DIRECT_DEPENDENCIES_V1 {
                break;
            }
            deps.insert(head);
        }
        deps.into_iter().collect()
    }

    pub fn ingest_canonical_bytes(
        &mut self,
        bytes: &[u8],
        config: &RuntimeConfig,
    ) -> Result<IngestStatus> {
        let max_change_bytes = config.effective_max_change_bytes();
        if bytes.len() > max_change_bytes {
            return Err(CollabError::limit_exceeded(
                LimitKind::ChangeBytes,
                bytes.len(),
                max_change_bytes,
            ));
        }
        let record = ChangeRecord::decode_with_config(bytes, config)?;
        self.ingest_record(record, config)
    }

    pub fn ingest_local_body(
        &mut self,
        body: ChangeBody,
        config: &RuntimeConfig,
    ) -> Result<IngestStatus> {
        let record = ChangeRecord::from_body(body)?;
        self.ingest_record(record, config)
    }

    /// Ingests a locally built record without re-deriving it from its body.
    ///
    /// Equivalent to `ingest_local_body` except the caller has already run
    /// `ChangeRecord::from_body`, so the canonical CBOR encoding and change-id
    /// hash are not recomputed. `from_body` is the only step `ingest_local_body`
    /// performs before `ingest_record`, so the admission, ordering, and
    /// quarantine behavior is identical.
    pub fn ingest_local_record(
        &mut self,
        record: ChangeRecord,
        config: &RuntimeConfig,
    ) -> Result<IngestStatus> {
        self.ingest_record(record, config)
    }

    /// Ingests a record decoded and validated once at the ingress edge.
    ///
    /// Byte-path equivalence: `ingest_canonical_bytes` is exactly
    /// `ChangeRecord::decode_with_config` followed by this call. Admission
    /// re-checks the record limits under `config`, so a record decoded under
    /// a laxer configuration cannot bypass a stricter local profile.
    pub fn ingest_validated_record(
        &mut self,
        record: ChangeRecord,
        config: &RuntimeConfig,
    ) -> Result<IngestStatus> {
        self.ingest_record(record, config)
    }

    pub fn replay_order(&self) -> Vec<ChangeId> {
        // Compacted changes are proven history: accepted records replaying on
        // top of a snapshot depend on compacted ids and must still be emitted.
        // The strict free function (empty proven set) stays the conformance
        // batch oracle for causally-closed batches.
        replay_order_with_proven(
            self.accepted.values().map(|record| &**record),
            &self.compacted_change_ids,
        )
    }

    pub fn record(&self, id: &ChangeId) -> Option<&ChangeRecord> {
        // Storage read, counted as in `direct_dependencies` (RM4.2 item 9).
        #[cfg(test)]
        DEPENDENCY_LOOKUPS.with(|lookups| lookups.set(lookups.get() + 1));
        self.accepted.get(id).map(|record| &**record)
    }

    /// Whether `id` is part of this graph's proven history: live accepted or
    /// compacted snapshot coverage. Quarantined and pending identities are
    /// deliberately excluded.
    pub fn contains_change(&self, id: &ChangeId) -> bool {
        self.accepted.contains_key(id) || self.compacted_change_ids.contains(id)
    }

    /// Moves every accepted record into the compacted coverage (SPEC-011
    /// level-3 packing without semantic deletion): the identity, actor-clock
    /// key, and direct-dependency set are retained while the record bytes
    /// and decoded bodies are freed. Pending and quarantined records are
    /// untouched, and `actor_max` and `heads` are unchanged because they
    /// describe the same coverage. Accepted dependencies are always accepted
    /// or already compacted, so the compacted dependency graph stays
    /// causally closed by construction. The caller owns the SPEC-011
    /// preservation policy (durable snapshot coverage, undo/audit
    /// retention) before freeing bodies.
    pub fn compact_accepted_history(&mut self) -> usize {
        // A rare whole-graph mutation: while staging, one full copy covers it (RM4.6 P5).
        self.rare(|graph| {
            let accepted = std::mem::take(&mut graph.accepted);
            let compacted = accepted.len();
            for (id, record) in accepted {
                graph
                    .compacted_actor_clock_index
                    .insert((record.body().actor_id, record.body().actor_sequence), id);
                graph
                    .compacted_dependencies
                    .insert(id, record.body().dependencies.iter().copied().collect());
                graph.compacted_change_ids.insert(id);
            }
            graph.compacted_heads = graph.heads.clone();
            graph.actor_clock_index.clear();
            graph.accepted_dependents.clear();
            compacted
        })
    }

    pub fn compact_accepted_up_to(
        &mut self,
        covered_version: &Version,
        covered_actor_clock: &BTreeMap<(ActorId, u64), ChangeId>,
    ) -> Result<usize> {
        for (&(actor, seq), &id) in covered_actor_clock {
            if self.change_id_for_actor_clock(actor, seq) != Some(id) {
                return Ok(0);
            }
        }
        if self
            .compacted_actor_clock_index
            .keys()
            .any(|(actor, seq)| *seq > covered_version.actor_max.get(actor).copied().unwrap_or(0))
        {
            return Ok(0);
        }
        let covered_ids: BTreeSet<ChangeId> = covered_actor_clock.values().copied().collect();
        if covered_version
            .heads
            .iter()
            .any(|head| !covered_ids.contains(head) && !self.compacted_change_ids.contains(head))
        {
            return Err(CollabError::Structural(
                "covered version heads must belong to covered or compacted history".into(),
            ));
        }
        for id in &covered_ids {
            if let Some(record) = self.accepted.get(id) {
                if record.body().dependencies.iter().any(|dep| {
                    !self.compacted_change_ids.contains(dep) && !covered_ids.contains(dep)
                }) {
                    return Err(CollabError::Structural(
                        "covered history subset is not causally closed".into(),
                    ));
                }
            }
        }
        let to_compact = covered_ids
            .iter()
            .filter(|id| self.accepted.contains_key(id))
            .count();
        if to_compact == 0 {
            return Ok(0);
        }
        self.rare(|graph| -> Result<usize> {
            for id in covered_ids {
                if let Some(record) = graph.accepted.remove(&id) {
                    graph
                        .compacted_actor_clock_index
                        .insert((record.body().actor_id, record.body().actor_sequence), id);
                    graph
                        .compacted_dependencies
                        .insert(id, record.body().dependencies.iter().copied().collect());
                    graph.compacted_change_ids.insert(id);
                }
            }
            graph.compacted_heads = covered_version.heads.clone();
            graph.rebuild_indexes_from_accepted_unjournaled()?;
            Ok(to_compact)
        })
    }

    pub fn change_id_for_actor_clock(&self, actor_id: ActorId, sequence: u64) -> Option<ChangeId> {
        self.actor_clock_index
            .get(&(actor_id, sequence))
            .or_else(|| self.compacted_actor_clock_index.get(&(actor_id, sequence)))
            .copied()
    }

    pub fn quarantine_change_branch(&mut self, root: ChangeId) -> Result<()> {
        self.quarantine_branch(root).map(|_| ())
    }

    /// Quarantines `root` and every change that depends on it because `root` failed semantic
    /// validation after it was stored (it was promoted from pending). The branch leaves the
    /// accepted set like any quarantined branch, and it is recorded as a semantic quarantine, so
    /// `quarantined` lists it and `canonical_quarantined` does not.
    pub fn quarantine_semantic_failure(&mut self, root: ChangeId) -> Result<()> {
        // One rare scope for the quarantine and the semantic mark: a single full copy while staging.
        self.rare(|graph| {
            let doomed = graph.quarantine_branch(root)?;
            graph.semantic_quarantined.extend(doomed);
            Ok(())
        })
    }

    /// Whether `ancestor` happens before `descendant` (SPEC-002 section 5). The answer
    /// comes from the descendant's version vector: `ancestor` precedes it iff `ancestor`
    /// is not the descendant and the descendant's vector covers `ancestor`'s sequence on
    /// `ancestor`'s actor stream. No dependency set is read (RM4.2 item 5).
    pub fn happens_before(&self, ancestor: ChangeId, descendant: ChangeId) -> bool {
        if ancestor == descendant {
            return false;
        }
        let (Some(&(slot, sequence)), Some(version)) =
            (self.positions.get(&ancestor), self.vectors.get(&descendant))
        else {
            return false;
        };
        version.get(slot) >= sequence
    }

    /// Highest sequence of `actor_id` covered by `descendant`'s version vector, or `0` when
    /// `descendant` or `actor_id` is not present in the accepted/compacted vector index.
    pub fn ancestor_max_sequence(&self, descendant: ChangeId, actor_id: ActorId) -> u64 {
        let (Some(&slot), Some(version)) = (
            self.actor_slots.get(&actor_id),
            self.vectors.get(&descendant),
        ) else {
            return 0;
        };
        version.get(slot)
    }

    /// The causal depth of an accepted or compacted change: one more than the deepest change it
    /// depends on, so it grows strictly along happens-before and concurrent changes may share it.
    /// A pending, quarantined, or unknown identity has none. The placement reducer orders a batch
    /// build by it (RM4.6 P2); it is derived local state, never canonical.
    pub fn causal_depth(&self, id: ChangeId) -> Option<u64> {
        self.vectors.get(&id).map(version_vector::Vector::depth)
    }

    pub fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        let Some(candidate_change) =
            self.change_id_for_actor_clock(candidate.actor_id, candidate.actor_sequence)
        else {
            return false;
        };
        let Some(current_change) =
            self.change_id_for_actor_clock(current.actor_id, current.actor_sequence)
        else {
            return false;
        };
        if candidate.actor_id == current.actor_id {
            return candidate.actor_sequence < current.actor_sequence
                || (candidate.actor_sequence == current.actor_sequence
                    && candidate.operation_index < current.operation_index);
        }
        self.happens_before(candidate_change, current_change)
    }

    pub fn ingest_shared_record(
        &mut self,
        record: Arc<ChangeRecord>,
        config: &RuntimeConfig,
    ) -> Result<IngestStatus> {
        self.ingest_arc_record(record, config, false)
    }

    /// Ingests a record for `collab-runtime`, deferring quarantine of pending same-clock rivals
    /// until the runtime semantically validates promoted winners and fork losers.
    pub fn ingest_for_runtime(
        &mut self,
        record: Arc<ChangeRecord>,
        config: &RuntimeConfig,
    ) -> Result<IngestStatus> {
        self.ingest_arc_record(record, config, true)
    }

    pub fn promote_ready_for_runtime(&mut self, config: &RuntimeConfig) -> Result<Vec<ChangeId>> {
        if self.pending.is_empty() {
            return Ok(Vec::new());
        }
        self.promotion_candidates
            .extend(self.pending.keys().copied());
        let (promoted, _) = self.promote_ready(config, true)?;
        Ok(promoted)
    }

    pub fn next_pending_fork_action(&self) -> Option<PendingForkAction> {
        if self.pending.is_empty() {
            return None;
        }
        for (&id, record) in &self.pending {
            let body = record.body();
            let violates = body.actor_sequence > 1
                && self
                    .change_id_for_actor_clock(body.actor_id, body.actor_sequence - 1)
                    .is_some_and(|previous| !body.dependencies.contains(&previous));
            if violates {
                return Some(PendingForkAction::ViolatesPreviousActorDependency(id));
            }
            if let Some(existing_id) =
                self.change_id_for_actor_clock(body.actor_id, body.actor_sequence)
            {
                if self.causal_dependencies_ready(record) {
                    return Some(PendingForkAction::ConflictingReady {
                        pending_id: id,
                        existing_id,
                        existing_is_compacted: self
                            .is_compacted_actor_clock(body.actor_id, body.actor_sequence),
                    });
                }
            }
        }
        None
    }

    pub fn replace_accepted_with_pending_winner(
        &mut self,
        pending_id: ChangeId,
        existing_id: ChangeId,
        config: &RuntimeConfig,
    ) -> Result<Vec<ChangeId>> {
        self.rare(|graph| {
            let Some(record) = graph.pending.get(&pending_id).cloned() else {
                return Ok(Vec::new());
            };
            validate_record_limits(&record, config)?;
            graph.quarantine_branch_unjournaled(existing_id)?;
            let Some(record) = graph.remove_pending(&pending_id) else {
                return Ok(Vec::new());
            };
            graph.accept_ready(record)?;
            let mut out = vec![pending_id];
            let (promoted, _) = graph.promote_ready(config, true)?;
            out.extend(promoted);
            Ok(out)
        })
    }

    fn ingest_record(
        &mut self,
        record: ChangeRecord,
        config: &RuntimeConfig,
    ) -> Result<IngestStatus> {
        // Wrap once at admission: every downstream `record.clone()` is now an
        // `Arc` refcount bump, and the record shares storage with the sandbox
        // graph clone instead of deep-copying its bytes and operations.
        self.ingest_arc_record(Arc::new(record), config, false)
    }

    fn ingest_arc_record(
        &mut self,
        record: Arc<ChangeRecord>,
        config: &RuntimeConfig,
        defer_pending_forks: bool,
    ) -> Result<IngestStatus> {
        validate_record_limits(&record, config)?;
        if self.accepted.contains_key(&record.id()) {
            return Ok(IngestStatus::Duplicate);
        }
        if self.compacted_change_ids.contains(&record.id()) {
            return Ok(IngestStatus::Duplicate);
        }
        if self.pending.contains_key(&record.id()) {
            return Ok(IngestStatus::Duplicate);
        }
        if self.quarantined.contains(&record.id()) {
            return Ok(IngestStatus::Quarantined {
                canonical: record.id(),
                quarantined: record.id(),
            });
        }

        if let Some(existing_id) = self.actor_clock_conflict(&record) {
            if existing_id != record.id() {
                return self.ingest_fork(record, existing_id, config, defer_pending_forks);
            }
        }

        self.validate_known_previous_actor_dependency(&record)?;

        if self.is_ready(&record) {
            if self.pending.is_empty() {
                self.accept_ready(record.clone())?;
                return Ok(IngestStatus::Accepted {
                    promoted: vec![record.id()],
                    rebuild_required: false,
                });
            }
            // A ready record can promote an arbitrary pending chain. The chain is applied under a
            // savepoint, so a later admission-budget error cannot leave earlier promotions applied
            // (RM4.6 P5: a journal that costs one entry per mutation, where the graph used to be
            // copied).
            let savepoint = self.savepoint();
            let outcome = self.accept_ready(record.clone()).and_then(|()| {
                let mut promoted = vec![record.id()];
                let (more, rebuild_required) = self.promote_ready(config, defer_pending_forks)?;
                promoted.extend(more);
                Ok((promoted, rebuild_required))
            });
            match outcome {
                Ok((promoted, rebuild_required)) => {
                    self.release(savepoint);
                    Ok(IngestStatus::Accepted {
                        promoted,
                        rebuild_required,
                    })
                }
                Err(error) => {
                    self.rollback_to(savepoint);
                    Err(error)
                }
            }
        } else {
            self.insert_pending(record, config)?;
            Ok(IngestStatus::Pending)
        }
    }

    /// Ingests a record whose actor clock another change already holds (an actor fork,
    /// SPEC-002). The lower identity is canonical. Every outcome here is a rare whole-graph
    /// mutation: while staging, one full copy covers it (RM4.6 P5).
    fn ingest_fork(
        &mut self,
        record: Arc<ChangeRecord>,
        existing_id: ChangeId,
        config: &RuntimeConfig,
        defer_pending_forks: bool,
    ) -> Result<IngestStatus> {
        if self
            .compacted_actor_clock_index
            .get(&(record.body().actor_id, record.body().actor_sequence))
            .copied()
            == Some(existing_id)
        {
            self.rare(|graph| graph.quarantined.insert(record.id()));
            return Ok(IngestStatus::Quarantined {
                canonical: existing_id,
                quarantined: record.id(),
            });
        }
        if defer_pending_forks && !self.causal_dependencies_ready(&record) {
            let violates_prev = record.body().actor_sequence > 1
                && self
                    .change_id_for_actor_clock(
                        record.body().actor_id,
                        record.body().actor_sequence - 1,
                    )
                    .is_some_and(|prev_id| !record.body().dependencies.contains(&prev_id));
            if violates_prev {
                self.rare(|graph| graph.quarantined.insert(record.id()));
                return Ok(IngestStatus::Quarantined {
                    canonical: existing_id,
                    quarantined: record.id(),
                });
            }
            self.rare(|graph| graph.insert_pending(record, config))?;
            return Ok(IngestStatus::Pending);
        }
        let (canonical, quarantined) = if record.id() < existing_id {
            (record.id(), existing_id)
        } else {
            (existing_id, record.id())
        };
        if canonical == record.id() {
            // Replacing an already materialized fork winner is rare. Keep the whole branch
            // exception-safe so a resource limit encountered after quarantine cannot partially
            // mutate the graph or its derived pending-byte indexes: the savepoint opens first, so
            // the full copy of the rare scope is inside it and a rollback restores everything.
            let savepoint = self.savepoint();
            let result = self.rare(|graph| {
                graph.quarantine_branch(quarantined).and_then(|_| {
                    if graph.is_ready(&record) {
                        graph.accept_ready(record.clone()).and_then(|()| {
                            let mut promoted = vec![record.id()];
                            let (more, _) = graph.promote_ready(config, defer_pending_forks)?;
                            promoted.extend(more);
                            Ok(IngestStatus::Accepted {
                                promoted,
                                rebuild_required: true,
                            })
                        })
                    } else if defer_pending_forks {
                        Err(CollabError::Structural(
                            "fork candidate depends on conflicting or future same-actor change"
                                .into(),
                        ))
                    } else {
                        graph
                            .insert_pending(record, config)
                            .map(|()| IngestStatus::Pending)
                    }
                })
            });
            if result.is_ok() {
                self.release(savepoint);
            } else {
                self.rollback_to(savepoint);
            }
            return result;
        }
        self.rare(|graph| {
            graph.quarantine_branch(quarantined)?;
            graph.quarantined.insert(record.id());
            Ok::<(), CollabError>(())
        })?;
        Ok(IngestStatus::Quarantined {
            canonical,
            quarantined: record.id(),
        })
    }

    pub fn causal_dependencies_ready(&self, record: &ChangeRecord) -> bool {
        if record.body().actor_sequence > 1 {
            let max_seq = self
                .actor_max
                .get(&record.body().actor_id)
                .copied()
                .unwrap_or(0);
            if max_seq < record.body().actor_sequence - 1 {
                return false;
            }
            let Some(previous_id) = self.change_id_for_actor_clock(
                record.body().actor_id,
                record.body().actor_sequence - 1,
            ) else {
                return false;
            };
            if !record.body().dependencies.contains(&previous_id) {
                return false;
            }
        }
        record
            .body
            .dependencies
            .iter()
            .all(|dep| self.dependency_is_proven(*dep))
    }

    fn is_ready(&self, record: &ChangeRecord) -> bool {
        if record.body().actor_sequence > 1
            && self
                .actor_max
                .get(&record.body().actor_id)
                .copied()
                .unwrap_or(0)
                .checked_add(1)
                != Some(record.body().actor_sequence)
        {
            return false;
        }
        if record.body().actor_sequence > 1 {
            let Some(previous_id) = self.change_id_for_actor_clock(
                record.body().actor_id,
                record.body().actor_sequence - 1,
            ) else {
                return false;
            };
            if !record.body().dependencies.contains(&previous_id) {
                return false;
            }
        }
        record
            .body
            .dependencies
            .iter()
            .all(|dep| self.dependency_is_proven(*dep))
    }

    /// Dense local slot of `actor`, assigned on first sight. Slots are never reused and
    /// never leave this graph, so their order has no meaning across replicas.
    fn actor_slot(&mut self, actor: ActorId) -> Result<u32> {
        if let Some(slot) = self.actor_slots.get(&actor) {
            return Ok(*slot);
        }
        let slot = u32::try_from(self.actor_slots.len())
            .map_err(|_| CollabError::Structural("more actors than version-vector slots".into()))?;
        self.actor_slots.insert(actor, slot);
        Ok(slot)
    }

    /// Pointwise maximum of the version vectors of `dependencies`. The readiness rule
    /// accepts a change only after its dependencies are accepted or compacted, so each
    /// dependency has a vector. A missing vector is a broken invariant and is reported.
    fn version_over(
        &self,
        dependencies: impl IntoIterator<Item = ChangeId>,
    ) -> Result<version_vector::Vector> {
        let mut version = version_vector::Vector::default();
        for dependency in dependencies {
            let dependency_version = self.vectors.get(&dependency).ok_or_else(|| {
                CollabError::Structural("dependency without a version vector".into())
            })?;
            version = version.merged(dependency_version);
        }
        Ok(version)
    }

    /// Installs the version vectors of the compacted prefix from its exact dependency
    /// sets (SPEC-011 persists each included change with its direct dependencies). Two
    /// arbitrary compacted identities are never related unless the dependency sets say so.
    fn install_compacted_versions(&mut self) -> Result<()> {
        let clock: Vec<((ActorId, u64), ChangeId)> = self
            .compacted_actor_clock_index
            .iter()
            .map(|(&key, &id)| (key, id))
            .collect();
        let mut identity = BTreeMap::new();
        for ((actor, sequence), id) in clock {
            identity.insert(id, (actor, sequence));
            self.actor_slot(actor)?;
        }
        for id in
            compacted_dependency_order(&self.compacted_dependencies, &self.compacted_change_ids)?
        {
            let (actor, sequence) = *identity.get(&id).ok_or_else(|| {
                CollabError::Structural("compacted change without an actor clock entry".into())
            })?;
            let slot = self.actor_slot(actor)?;
            let version = self
                .version_over(
                    self.compacted_dependencies
                        .get(&id)
                        .into_iter()
                        .flatten()
                        .copied(),
                )?
                .with_entry(slot, sequence)
                .one_deeper();
            self.positions.insert(id, (slot, sequence));
            self.vectors.insert(id, version);
        }
        Ok(())
    }

    fn accept_ready(&mut self, record: Arc<ChangeRecord>) -> Result<()> {
        let record_id = record.id();
        let actor_id = record.body().actor_id;
        let actor_sequence = record.body().actor_sequence;
        // Same-actor chain (SPEC-002 section 5, 10.3): only ready records reach this point, and
        // readiness requires the previous identity in the dependency set. The vector below
        // relies on it, so the invariant is asserted where the vector is built (RM4.2 item 12).
        // A gap below the sequence is rejected at admission; a primitive call without the
        // previous identity known has nothing to check, so only a known previous identity is
        // asserted.
        if actor_sequence > 1 {
            if let Some(previous) = self.change_id_for_actor_clock(actor_id, actor_sequence - 1) {
                debug_assert!(
                    record.body().dependencies.contains(&previous),
                    "an accepted change depends on its same-actor previous identity"
                );
            }
        }
        let slots_before = self.actor_slots.len();
        let slot = self.actor_slot(actor_id)?;
        let new_actor_slot = self.actor_slots.len() != slots_before;
        let version = match self.version_over(record.body().dependencies.iter().copied()) {
            Ok(version) => version.with_entry(slot, actor_sequence).one_deeper(),
            Err(error) => {
                // The slot was assigned before the vector could be built; a failed accept leaves
                // nothing behind, so a rollback to before it is exact (RM4.6 P5).
                if new_actor_slot {
                    self.actor_slots.remove(&actor_id);
                }
                return Err(error);
            }
        };
        // The inverse of this accept, captured before anything is written (RM4.6 P5). Only while a
        // savepoint is open; otherwise one branch.
        let journal = self.journaling();
        let prior_actor_max = if journal {
            self.actor_max.get(&actor_id).copied()
        } else {
            None
        };
        let prior_clock_index = if journal {
            self.actor_clock_index
                .get(&(actor_id, actor_sequence))
                .copied()
        } else {
            None
        };
        let mut removed_heads = Vec::new();
        let mut dependents_added = Vec::new();
        self.positions.insert(record_id, (slot, actor_sequence));
        self.vectors.insert(record_id, version);
        self.actor_clock_index
            .insert((actor_id, actor_sequence), record_id);
        self.actor_max
            .entry(actor_id)
            .and_modify(|max| *max = (*max).max(actor_sequence))
            .or_insert(actor_sequence);
        for dep in &record.body().dependencies {
            let was_head = self.heads.remove(dep);
            let added = self
                .accepted_dependents
                .entry(*dep)
                .or_default()
                .insert(record_id);
            if journal {
                if was_head {
                    removed_heads.push(*dep);
                }
                if added {
                    dependents_added.push(*dep);
                }
            }
        }
        self.heads.insert(record_id);
        self.accepted.insert(record_id, record);
        if journal {
            self.record_undo(staging::GraphUndo::Accept {
                id: record_id,
                actor: actor_id,
                sequence: actor_sequence,
                prior_actor_max,
                prior_clock_index,
                new_actor_slot,
                removed_heads,
                dependents_added,
            });
        }
        // Seed promotion candidates: accepting this change can only unblock
        // (or newly incriminate) pending records that depend on it or sit at
        // its next actor clock.
        if let Some(waiters) = self.pending_dependents.get(&record_id) {
            self.promotion_candidates.extend(waiters.iter().copied());
        }
        if let Some(same_clock) = self.pending_by_actor_clock.get(&(actor_id, actor_sequence)) {
            self.promotion_candidates.extend(same_clock.iter().copied());
        }
        if let Some(next_sequence) = actor_sequence.checked_add(1) {
            if let Some(next_clock) = self.pending_by_actor_clock.get(&(actor_id, next_sequence)) {
                self.promotion_candidates.extend(next_clock.iter().copied());
            }
        }
        Ok(())
    }

    fn promote_ready(
        &mut self,
        config: &RuntimeConfig,
        defer_pending_forks: bool,
    ) -> Result<(Vec<ChangeId>, bool)> {
        let mut promoted = Vec::new();
        let mut rebuild_required = false;
        while let Some(id) = self.promotion_candidates.pop_first() {
            let Some(record) = self.pending.get(&id).cloned() else {
                continue;
            };
            // Same predicate as the retired full pending sweep; only
            // candidates whose previous actor clock just became known can
            // newly violate, and those are exactly the records accept_ready
            // seeds at (actor, sequence + 1).
            let body = record.body();
            let violates = body.actor_sequence > 1
                && self
                    .change_id_for_actor_clock(body.actor_id, body.actor_sequence - 1)
                    .is_some_and(|previous| !body.dependencies.contains(&previous));
            if violates {
                self.quarantine_branch(id)?;
                continue;
            }
            if let Some(existing_id) =
                self.change_id_for_actor_clock(body.actor_id, body.actor_sequence)
            {
                if defer_pending_forks {
                    continue;
                }
                if !self.causal_dependencies_ready(&record) {
                    continue;
                }
                validate_record_limits(&record, config)?;
                let compacted = self.is_compacted_actor_clock(body.actor_id, body.actor_sequence);
                if compacted || id > existing_id {
                    self.quarantine_branch(id)?;
                } else {
                    let doomed = self.quarantine_branch(existing_id)?;
                    promoted.retain(|prev| !doomed.contains(prev));
                    if let Some(record) = self.remove_pending(&id) {
                        self.accept_ready(record)?;
                        promoted.push(id);
                        rebuild_required = true;
                    }
                }
                continue;
            }
            if !self.is_ready(&record) {
                continue;
            }
            validate_record_limits(&record, config)?;
            let record = self.remove_pending(&id).ok_or(CollabError::UnknownChange)?;
            self.accept_ready(record)?;
            promoted.push(id);
        }
        Ok((promoted, rebuild_required))
    }

    /// Quarantines `root` with its reverse-dependency closure and returns the identities that
    /// moved into the quarantine. A rare whole-graph mutation: while staging, one full copy covers it
    /// (RM4.6 P5).
    fn quarantine_branch(&mut self, root: ChangeId) -> Result<BTreeSet<ChangeId>> {
        self.rare(|graph| graph.quarantine_branch_unjournaled(root))
    }

    fn quarantine_branch_unjournaled(&mut self, root: ChangeId) -> Result<BTreeSet<ChangeId>> {
        // Reverse-dependency closure: one BFS over the accepted and pending
        // reverse indexes replaces the historical whole-map fixpoint sweep.
        // The reachable set is the same transitive closure (the indexes hold
        // exactly the forward dependency edges, reversed), and compacted
        // history is proven coverage that can never be doomed.
        let mut doomed = BTreeSet::from([root]);
        let mut queue = VecDeque::from([root]);
        while let Some(id) = queue.pop_front() {
            if let Some(dependents) = self.accepted_dependents.get(&id) {
                for dependent in dependents {
                    if doomed.insert(*dependent) {
                        queue.push_back(*dependent);
                    }
                }
            }
            if let Some(dependents) = self.pending_dependents.get(&id) {
                for dependent in dependents {
                    if doomed.insert(*dependent) {
                        queue.push_back(*dependent);
                    }
                }
            }
        }

        let mut moved = BTreeSet::new();
        for id in doomed {
            if let Some(record) = self.accepted.remove(&id) {
                self.quarantined.insert(id);
                moved.insert(id);
                self.actor_clock_index
                    .remove(&(record.body().actor_id, record.body().actor_sequence));
                self.positions.remove(&id);
                self.vectors.remove(&id);
            }
            if self.remove_pending(&id).is_some() {
                self.quarantined.insert(id);
                moved.insert(id);
            }
        }
        self.rebuild_indexes_from_accepted()?;
        Ok(moved)
    }

    fn actor_clock_conflict(&self, record: &ChangeRecord) -> Option<ChangeId> {
        self.actor_clock_index
            .get(&(record.body().actor_id, record.body().actor_sequence))
            .or_else(|| {
                self.compacted_actor_clock_index
                    .get(&(record.body().actor_id, record.body().actor_sequence))
            })
            .copied()
    }

    fn validate_known_previous_actor_dependency(&self, record: &ChangeRecord) -> Result<()> {
        if record.body().actor_sequence <= 1 {
            return Ok(());
        }
        let Some(previous_id) = self
            .change_id_for_actor_clock(record.body().actor_id, record.body().actor_sequence - 1)
        else {
            return Ok(());
        };
        if record.body().dependencies.contains(&previous_id) {
            Ok(())
        } else {
            Err(CollabError::Structural(
                "actor change must depend on the previous actor sequence".into(),
            ))
        }
    }

    fn insert_pending(&mut self, record: Arc<ChangeRecord>, config: &RuntimeConfig) -> Result<()> {
        let id = record.id();
        let pending_count = self.pending.len().saturating_add(1);
        let max_pending_changes = config.effective_max_pending_changes();
        if pending_count > max_pending_changes {
            return Err(CollabError::limit_exceeded(
                LimitKind::PendingChanges,
                pending_count,
                max_pending_changes,
            ));
        }
        let pending_bytes = self
            .pending_bytes
            .saturating_add(record.canonical_bytes().len());
        let max_pending_bytes = config.effective_max_pending_bytes();
        if pending_bytes > max_pending_bytes {
            return Err(CollabError::limit_exceeded(
                LimitKind::PendingBytes,
                pending_bytes,
                max_pending_bytes,
            ));
        }
        for dependency in &record.body().dependencies {
            let current = self
                .pending_dependents
                .get(dependency)
                .map_or(0, BTreeSet::len);
            let actual = current.saturating_add(1);
            let max_dependency_fanout = config.effective_max_dependency_fanout();
            if actual > max_dependency_fanout {
                return Err(CollabError::limit_exceeded(
                    LimitKind::DependencyFanout,
                    actual,
                    max_dependency_fanout,
                ));
            }
        }
        let clock = (record.body().actor_id, record.body().actor_sequence);
        let undo = self
            .journaling()
            .then(|| staging::GraphUndo::PendingInsert {
                id,
                prior_pending_clock: self.pending_clock_index.get(&clock).copied(),
                prior_pending_bytes: self.pending_bytes,
            });
        let ids = self.pending_by_actor_clock.entry(clock).or_default();
        ids.insert(id);
        if let Some(&min_id) = ids.first() {
            self.pending_clock_index.insert(clock, min_id);
        }
        for dep in &record.body().dependencies {
            self.pending_dependents.entry(*dep).or_default().insert(id);
        }
        // The fork-ingest path inserts without the previous-actor-dependency
        // validation, so the record itself must be checked (and possibly
        // quarantined) on the next promotion pass.
        self.promotion_candidates.insert(id);
        self.pending.insert(id, record);
        self.pending_bytes = pending_bytes;
        if let Some(undo) = undo {
            self.record_undo(undo);
        }
        Ok(())
    }

    fn remove_pending(&mut self, id: &ChangeId) -> Option<Arc<ChangeRecord>> {
        let record = self.pending.remove(id)?;
        self.pending_bytes = self
            .pending_bytes
            .saturating_sub(record.canonical_bytes().len());
        let clock = (record.body().actor_id, record.body().actor_sequence);
        if self.journaling() {
            let prior_pending_clock = self.pending_clock_index.get(&clock).copied();
            self.record_undo(staging::GraphUndo::PendingRemove {
                record: Arc::clone(&record),
                prior_pending_clock,
            });
        }
        let next_min = if let Some(ids) = self.pending_by_actor_clock.get_mut(&clock) {
            ids.remove(id);
            let min_id = ids.first().copied();
            if ids.is_empty() {
                self.pending_by_actor_clock.remove(&clock);
            }
            min_id
        } else {
            None
        };
        match next_min {
            Some(min_id) => {
                self.pending_clock_index.insert(clock, min_id);
            }
            None => {
                self.pending_clock_index.remove(&clock);
            }
        }
        for dep in &record.body().dependencies {
            if let Some(waiters) = self.pending_dependents.get_mut(dep) {
                waiters.remove(id);
                if waiters.is_empty() {
                    self.pending_dependents.remove(dep);
                }
            }
        }
        self.promotion_candidates.remove(id);
        Some(record)
    }

    fn rebuild_indexes_from_accepted(&mut self) -> Result<()> {
        // A rare whole-graph mutation: while staging, one full copy covers it (RM4.6 P5).
        self.rare(|graph| graph.rebuild_indexes_from_accepted_unjournaled())
    }

    fn rebuild_indexes_from_accepted_unjournaled(&mut self) -> Result<()> {
        // The rebuild runs on a copy and replaces `self` only after every accepted record has
        // been replayed, so a failing replay leaves the graph as it was (RM4.2 item 10).
        let mut rebuilt = self.clone();
        {
            // Compacted versions are proven history and stay; live versions are
            // recomputed by the replay below.
            let compacted = &rebuilt.compacted_change_ids;
            rebuilt.positions.retain(|id, _| compacted.contains(id));
            rebuilt.vectors.retain(|id, _| compacted.contains(id));
        }
        rebuilt.actor_clock_index.clear();
        rebuilt.accepted_dependents.clear();
        rebuilt.actor_max = actor_max_from_compacted_index(&rebuilt.compacted_actor_clock_index);
        rebuilt.heads = rebuilt.compacted_heads.clone();
        let mut records = std::mem::take(&mut rebuilt.accepted);
        // Compacted changes are proven history: accepted records that depend
        // on them (the normal shape right after restoring from a snapshot)
        // must survive the rebuild instead of being silently dropped.
        let order = replay_order_with_proven(
            records.values().map(|record| &**record),
            &rebuilt.compacted_change_ids,
        );
        for id in order {
            let record = records
                .remove(&id)
                .expect("replay order references known accepted record");
            rebuilt.accept_ready(record)?;
        }
        // The journal slot stays with this graph: a whole-struct assignment would drop it.
        self.replace_state(rebuilt);
        Ok(())
    }

    fn dependency_is_proven(&self, dependency: ChangeId) -> bool {
        self.accepted.contains_key(&dependency) || self.compacted_change_id_is_known(dependency)
    }

    fn compacted_change_id_is_known(&self, id: ChangeId) -> bool {
        self.compacted_change_ids.contains(&id) || self.heads.contains(&id)
    }
}

/// Topological order of the compacted changes: each change follows its dependencies.
/// Iterative depth-first search. A cycle is rejected, because SPEC-011 requires the
/// included changes to form an acyclic graph.
fn compacted_dependency_order(
    dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    ids: &BTreeSet<ChangeId>,
) -> Result<Vec<ChangeId>> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mark {
        Open,
        Done,
    }
    let mut marks: BTreeMap<ChangeId, Mark> = BTreeMap::new();
    let mut order = Vec::with_capacity(ids.len());
    for &root in ids {
        let mut stack = vec![(root, false)];
        while let Some((id, exit)) = stack.pop() {
            if exit {
                marks.insert(id, Mark::Done);
                order.push(id);
                continue;
            }
            match marks.get(&id) {
                Some(Mark::Done) => continue,
                Some(Mark::Open) => {
                    return Err(CollabError::Structural(
                        "compacted dependency graph is cyclic".into(),
                    ))
                }
                None => {}
            }
            marks.insert(id, Mark::Open);
            stack.push((id, true));
            for dependency in dependencies.get(&id).into_iter().flatten() {
                if marks.get(dependency) != Some(&Mark::Done) {
                    stack.push((*dependency, false));
                }
            }
        }
    }
    Ok(order)
}

fn validate_snapshot_coverage(
    version: &Version,
    actor_clock_index: &BTreeMap<(ActorId, u64), ChangeId>,
) -> Result<()> {
    let actor_max = actor_max_from_compacted_index(actor_clock_index);
    if actor_max != version.actor_max {
        return Err(CollabError::Structural(
            "snapshot actor-clock identity does not match actor_max".into(),
        ));
    }
    for (actor_id, sequence) in actor_clock_index.keys() {
        if *sequence == 0 {
            return Err(CollabError::InvalidActorSequence);
        }
        let Some(max) = version.actor_max.get(actor_id) else {
            return Err(CollabError::Structural(
                "snapshot actor-clock identity references unknown actor".into(),
            ));
        };
        if sequence > max {
            return Err(CollabError::Structural(
                "snapshot actor-clock identity exceeds actor_max".into(),
            ));
        }
    }
    for (actor_id, max) in &version.actor_max {
        for sequence in 1..=*max {
            if !actor_clock_index.contains_key(&(*actor_id, sequence)) {
                return Err(CollabError::Structural(
                    "snapshot actor-clock identity is not contiguous".into(),
                ));
            }
        }
    }
    for head in &version.heads {
        if !actor_clock_index.values().any(|id| id == head) {
            return Err(CollabError::Structural(
                "snapshot head is not represented by actor-clock identity".into(),
            ));
        }
    }
    Ok(())
}

fn actor_max_from_compacted_index(
    actor_clock_index: &BTreeMap<(ActorId, u64), ChangeId>,
) -> BTreeMap<ActorId, u64> {
    let mut actor_max = BTreeMap::new();
    for (actor_id, sequence) in actor_clock_index.keys() {
        actor_max
            .entry(*actor_id)
            .and_modify(|max: &mut u64| *max = (*max).max(*sequence))
            .or_insert(*sequence);
    }
    actor_max
}

/// R0 producer profile: all actor bytes participate; historical IDs remain opaque.
pub fn transaction_id_for_actor(actor_id: ActorId, sequence: u64) -> TransactionId {
    let mut hash = Sha256::new();
    hash.update(TRANSACTION_ID_DOMAIN);
    hash.update([0]);
    hash.update(actor_id.as_bytes());
    hash.update(sequence.to_be_bytes());
    let digest = hash.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    TransactionId::from_bytes(bytes)
}

pub fn change_id_for_bytes(bytes: &[u8]) -> Result<ChangeId> {
    let mut hash = Sha256::new();
    hash.update(CHANGE_DOMAIN);
    hash.update([0]);
    hash.update(bytes);
    let digest = hash.finalize();
    ChangeId::try_from_slice(&digest)
}

pub fn change_set_hash_for_ids(ids: impl IntoIterator<Item = ChangeId>) -> Result<ChangeSetHash> {
    let mut ids: Vec<ChangeId> = ids.into_iter().collect();
    ids.sort();
    ids.dedup();
    let bytes = encode(&CborValue::Array(
        ids.iter().map(|id| id.to_cbor()).collect(),
    ))
    .map_err(codec_error)?;
    let mut hash = Sha256::new();
    hash.update(CHANGE_SET_DOMAIN);
    hash.update([0]);
    hash.update(bytes);
    let digest = hash.finalize();
    ChangeSetHash::try_from_slice(&digest)
}

/// Deterministic replay order over a set of change records.
///
/// Determinism contract: this is a Kahn topological sort where, among all
/// records whose satisfiable dependencies are already emitted, the smallest
/// `ChangeId` is always emitted first. A dependency is satisfiable when it is
/// inside the given record set or inside `proven` (changes known outside the
/// set, e.g. compacted history). Records with an unsatisfiable dependency are
/// never emitted, so the output can be shorter than the input; the conformance
/// batch oracle relies on that to reject non-causally-closed batches.
pub fn reference_replay_order<'a>(
    records: impl IntoIterator<Item = &'a ChangeRecord>,
) -> Vec<ChangeId> {
    replay_order_with_proven(records, &BTreeSet::new())
}

fn replay_order_with_proven<'a>(
    records: impl IntoIterator<Item = &'a ChangeRecord>,
    proven: &BTreeSet<ChangeId>,
) -> Vec<ChangeId> {
    let records: BTreeMap<ChangeId, &'a ChangeRecord> = records
        .into_iter()
        .map(|record| (record.id(), record))
        .collect();
    let mut dependents: BTreeMap<ChangeId, Vec<ChangeId>> = BTreeMap::new();
    let mut blocked_on: BTreeMap<ChangeId, usize> = BTreeMap::new();
    let mut ready: BTreeSet<ChangeId> = BTreeSet::new();
    for (id, record) in &records {
        let mut unsatisfiable = false;
        let mut in_set = 0usize;
        for dep in &record.body.dependencies {
            if records.contains_key(dep) {
                in_set += 1;
                dependents.entry(*dep).or_default().push(*id);
            } else if !proven.contains(dep) {
                unsatisfiable = true;
            }
        }
        if unsatisfiable {
            // Never emitted; its own dependents stay blocked on it forever.
            continue;
        }
        if in_set == 0 {
            ready.insert(*id);
        } else {
            blocked_on.insert(*id, in_set);
        }
    }
    let mut out = Vec::with_capacity(records.len());
    while let Some(next) = ready.pop_first() {
        out.push(next);
        let Some(children) = dependents.get(&next) else {
            continue;
        };
        for child in children {
            if let Some(remaining) = blocked_on.get_mut(child) {
                *remaining -= 1;
                if *remaining == 0 {
                    blocked_on.remove(child);
                    ready.insert(*child);
                }
            }
        }
    }
    out
}

fn validate_record_limits(record: &ChangeRecord, config: &RuntimeConfig) -> Result<()> {
    let max_change_bytes = config.effective_max_change_bytes();
    if record.canonical_bytes().len() > max_change_bytes {
        return Err(CollabError::limit_exceeded(
            LimitKind::ChangeBytes,
            record.canonical_bytes().len(),
            max_change_bytes,
        ));
    }
    let max_direct_dependencies = config.effective_max_direct_dependencies();
    if record.body().dependencies.len() > max_direct_dependencies {
        return Err(CollabError::limit_exceeded(
            LimitKind::DirectDependencies,
            record.body().dependencies.len(),
            max_direct_dependencies,
        ));
    }
    let max_operations_per_change = config.effective_max_operations_per_change();
    if record.body().operations.len() > max_operations_per_change {
        return Err(CollabError::limit_exceeded(
            LimitKind::OperationsPerChange,
            record.body().operations.len(),
            max_operations_per_change,
        ));
    }
    let metadata_bytes = encode(&metadata_to_cbor(record.body().metadata())?)
        .map_err(codec_error)?
        .len();
    let max_metadata_bytes = config.effective_max_metadata_bytes();
    if metadata_bytes > max_metadata_bytes {
        return Err(CollabError::limit_exceeded(
            LimitKind::MetadataBytes,
            metadata_bytes,
            max_metadata_bytes,
        ));
    }
    let max_insert_run_bytes = config.effective_max_insert_run_bytes();
    let max_delete_intervals = config.effective_max_delete_intervals();
    for operation in &record.body().operations {
        match operation {
            Operation::TextInsertRun(insert) if insert.utf8.len() > max_insert_run_bytes => {
                return Err(CollabError::limit_exceeded(
                    LimitKind::InsertRunBytes,
                    insert.utf8.len(),
                    max_insert_run_bytes,
                ));
            }
            Operation::TextDeleteAtoms(delete) if delete.intervals.len() > max_delete_intervals => {
                return Err(CollabError::limit_exceeded(
                    LimitKind::DeleteIntervals,
                    delete.intervals.len(),
                    max_delete_intervals,
                ));
            }
            Operation::ScopePolicySet(_) => {}
            _ => {}
        }
    }
    Ok(())
}

fn validate_operations(operations: &[Operation]) -> Result<()> {
    for operation in operations {
        match operation {
            Operation::MergeBarrier | Operation::RootTextCreate => {}
            Operation::TextInsertRun(insert) => {
                let text = insert.text()?;
                if text.is_empty() {
                    return Err(CollabError::EmptyInsertRun);
                }
            }
            // ADR-0024 decision 1, rule I5: the kind is a member of the closed set by its type, and
            // the value is checked against the schema of the kind. Like a mark, the verdict is a
            // property of the change alone, so every replica refuses an invalid inline, and the
            // whole change with it, in every delivery order.
            Operation::TextInsertInline(inline) => validate_inline(inline.kind, &inline.value)?,
            Operation::TextDeleteAtoms(delete) => validate_delete_intervals(&delete.intervals)?,
            Operation::TextMarkSpan(mark) => {
                // ADR-0024 decision 3, rules M1 and M2: the key and the value are checked against
                // the mark catalog. The verdict is a property of the change alone, so every replica
                // refuses an invalid mark, and the whole change with it, in every delivery order.
                validate_mark(&mark.key, &mark.value)?;
                if mark.start.text_id != mark.text_id || mark.end.text_id != mark.text_id {
                    return Err(CollabError::InvalidRange);
                }
            }
            Operation::CommentCreate(comment) => validate_comment_create(comment)?,
            Operation::CommentAppendMessage(append) => {
                if append.message.body.is_empty() {
                    return Err(CollabError::InvalidRange);
                }
            }
            Operation::CommentSetStatus(_) => {}
            Operation::ComponentPlacement(placement) => validate_component_placement(placement)?,
            Operation::ComponentCreate(create) => validate_component_create(create)?,
            Operation::ComponentSetField(set) => validate_component_set_field(set)?,
            Operation::RegistryAppend(append) => validate_registry_append(append)?,
            Operation::ScopePolicySet(policy) => validate_scope_policy_v1(policy)?,
        }
    }
    Ok(())
}

/// Operation 129 is structurally valid when its pinned key, its field names, and its reference
/// keys follow the wire grammar. Admission (rules C1 to C7) runs in the kernel.
fn validate_component_create(create: &ComponentCreate) -> Result<()> {
    validate_type_id(&create.definition.type_id)?;
    if create.definition.schema_version == 0 {
        return Err(CollabError::Structural(
            "component-schema-version must be 1 to 4294967295".into(),
        ));
    }
    for name in create.initial_fields.keys().chain(create.references.keys()) {
        validate_field_name(name)?;
    }
    Ok(())
}

fn validate_component_set_field(set: &ComponentSetField) -> Result<()> {
    validate_field_name(&set.field)
}

/// Validates that `policy` satisfies ADR-0027 SP1 and is already in canonical wire order.
fn validate_scope_policy_v1(policy: &ScopePolicyV1) -> Result<()> {
    policy.validate()?;
    if !policy.is_canonical_order() {
        return Err(CollabError::Structural(
            "scope-policy-v1 lists must be in strictly ascending canonical order".into(),
        ));
    }
    Ok(())
}

fn definition_key_to_cbor(key: &DefinitionKey) -> Result<CborValue> {
    canonical_map(vec![
        (
            CborValue::Text("type_id".into()),
            CborValue::Text(key.type_id.clone()),
        ),
        (
            CborValue::Text("schema_version".into()),
            CborValue::Int(i128::from(key.schema_version)),
        ),
    ])
    .map_err(codec_error)
}

fn definition_key_from_cbor(value: CborValue) -> Result<DefinitionKey> {
    let entries = text_keyed_map_from_cbor(value, "component-definition-key")?;
    let mut type_id = None;
    let mut schema_version = None;
    for (key, val) in entries {
        match key.as_str() {
            "type_id" => {
                type_id = Some(expect_text(val, "type-id").map_err(codec_error)?);
            }
            "schema_version" => {
                let raw = expect_u64(val, "component-schema-version").map_err(codec_error)?;
                let ver = u32::try_from(raw).map_err(|_| {
                    CollabError::Structural(
                        "component-schema-version must be 1 to 4294967295".into(),
                    )
                })?;
                if ver == 0 {
                    return Err(CollabError::Structural(
                        "component-schema-version must be 1 to 4294967295".into(),
                    ));
                }
                schema_version = Some(ver);
            }
            _ => {
                return Err(CollabError::Structural(
                    "component-definition-key contains unknown key".into(),
                ));
            }
        }
    }
    let Some(type_id) = type_id else {
        return Err(CollabError::Structural(
            "component-definition-key missing type_id".into(),
        ));
    };
    let Some(schema_version) = schema_version else {
        return Err(CollabError::Structural(
            "component-definition-key missing schema_version".into(),
        ));
    };
    Ok(DefinitionKey {
        type_id,
        schema_version,
    })
}

/// Encodes a validated, canonically ordered [`ScopePolicyV1`] as deterministic CBOR (`scope-policy-v1`, ADR-0027 SP1).
pub fn scope_policy_v1_to_cbor(policy: &ScopePolicyV1) -> Result<CborValue> {
    validate_scope_policy_v1(policy)?;
    let mut map_entries = Vec::new();
    if let Some(root) = &policy.scope_root {
        let mut root_entries = vec![(
            CborValue::Text("allowed_definitions".into()),
            CborValue::Array(
                root.allowed_definitions
                    .iter()
                    .map(definition_key_to_cbor)
                    .collect::<Result<Vec<_>>>()?,
            ),
        )];
        if !root.allowed_capabilities.is_empty() {
            root_entries.push((
                CborValue::Text("allowed_capabilities".into()),
                CborValue::Array(
                    root.allowed_capabilities
                        .iter()
                        .cloned()
                        .map(CborValue::Text)
                        .collect(),
                ),
            ));
        }
        if let Some(max) = root.max {
            root_entries.push((
                CborValue::Text("max".into()),
                CborValue::Int(i128::from(max)),
            ));
        }
        if let Some(leading) = &root.leading {
            let mut leading_entries = Vec::with_capacity(leading.entries.len());
            for entry in &leading.entries {
                let mut e_map = vec![(
                    CborValue::Text("definition".into()),
                    definition_key_to_cbor(&entry.definition)?,
                )];
                if !entry.field_equals.is_empty() {
                    let fe = entry
                        .field_equals
                        .iter()
                        .map(|(k, v)| Ok((CborValue::Text(k.clone()), canonical_value_to_cbor(v)?)))
                        .collect::<Result<Vec<_>>>()?;
                    e_map.push((
                        CborValue::Text("field_equals".into()),
                        canonical_map(fe).map_err(codec_error)?,
                    ));
                }
                if !entry.empty_texts.is_empty() {
                    e_map.push((
                        CborValue::Text("empty_texts".into()),
                        CborValue::Array(
                            entry
                                .empty_texts
                                .iter()
                                .cloned()
                                .map(CborValue::Text)
                                .collect(),
                        ),
                    ));
                }
                leading_entries.push(canonical_map(e_map).map_err(codec_error)?);
            }
            let leading_map = canonical_map(vec![
                (
                    CborValue::Text("entries".into()),
                    CborValue::Array(leading_entries),
                ),
                (
                    CborValue::Text("max".into()),
                    CborValue::Int(i128::from(leading.max)),
                ),
            ])
            .map_err(codec_error)?;
            root_entries.push((CborValue::Text("leading".into()), leading_map));
        }
        map_entries.push((
            CborValue::Text("scope_root".into()),
            canonical_map(root_entries).map_err(codec_error)?,
        ));
    }
    if !policy.protected_definitions.is_empty() {
        let mut rules = Vec::with_capacity(policy.protected_definitions.len());
        for rule in &policy.protected_definitions {
            // ADR-0027 SP1: protected_actions sorted strictly ascending by canonical wire string.
            let mut action_strs: Vec<&str> = rule
                .protected_actions
                .iter()
                .map(|action| action.as_str())
                .collect();
            action_strs.sort_unstable();
            let mut r_map = vec![
                (
                    CborValue::Text("definition".into()),
                    definition_key_to_cbor(&rule.definition)?,
                ),
                (
                    CborValue::Text("protected_actions".into()),
                    CborValue::Array(
                        action_strs
                            .into_iter()
                            .map(|s| CborValue::Text(s.to_owned()))
                            .collect(),
                    ),
                ),
            ];
            if !rule.protected_fields.is_empty() {
                r_map.push((
                    CborValue::Text("protected_fields".into()),
                    CborValue::Array(
                        rule.protected_fields
                            .iter()
                            .cloned()
                            .map(CborValue::Text)
                            .collect(),
                    ),
                ));
            }
            rules.push(canonical_map(r_map).map_err(codec_error)?);
        }
        map_entries.push((
            CborValue::Text("protected_definitions".into()),
            CborValue::Array(rules),
        ));
    }
    if !policy.text_policy_overrides.is_empty() {
        let mut overrides = Vec::with_capacity(policy.text_policy_overrides.len());
        for ov in &policy.text_policy_overrides {
            let mut o_map = vec![
                (
                    CborValue::Text("definition".into()),
                    definition_key_to_cbor(&ov.definition)?,
                ),
                (
                    CborValue::Text("field".into()),
                    CborValue::Text(ov.field.clone()),
                ),
            ];
            if let Some(marks) = &ov.allowed_marks {
                o_map.push((
                    CborValue::Text("allowed_marks".into()),
                    CborValue::Array(marks.iter().cloned().map(CborValue::Text).collect()),
                ));
            }
            if let Some(inlines) = &ov.allowed_inlines {
                o_map.push((
                    CborValue::Text("allowed_inlines".into()),
                    CborValue::Array(inlines.iter().cloned().map(CborValue::Text).collect()),
                ));
            }
            overrides.push(canonical_map(o_map).map_err(codec_error)?);
        }
        map_entries.push((
            CborValue::Text("text_policy_overrides".into()),
            CborValue::Array(overrides),
        ));
    }
    canonical_map(map_entries).map_err(codec_error)
}

fn decode_sorted_unique_strings(
    value: CborValue,
    what: &'static str,
    require_non_empty: bool,
) -> Result<Vec<String>> {
    let CborValue::Array(items) = value else {
        return Err(CollabError::Structural(format!("{what} must be an array")));
    };
    if require_non_empty && items.is_empty() {
        return Err(CollabError::Structural(format!("{what} must be non-empty")));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let s = expect_text(item, what).map_err(codec_error)?;
        if out
            .last()
            .is_some_and(|prev: &String| prev.as_str() >= s.as_str())
        {
            return Err(CollabError::Structural(format!(
                "{what} must be strictly ascending and unique"
            )));
        }
        out.push(s);
    }
    Ok(out)
}

/// Strictly decodes a canonical `scope-policy-v1` CBOR value (ADR-0027 SP1).
/// Rejects unknown keys, empty top-level maps, empty omitted-when-empty optional fields,
/// unsorted or duplicate lists, and any invalid identifier or catalog key.
pub fn scope_policy_v1_from_cbor(value: CborValue) -> Result<ScopePolicyV1> {
    let entries = text_keyed_map_from_cbor(value, "scope-policy-v1")?;
    if entries.is_empty() {
        return Err(CollabError::Structural(
            "scope-policy-v1 must not be empty".into(),
        ));
    }
    let mut scope_root = None;
    let mut protected_definitions = Vec::new();
    let mut text_policy_overrides = Vec::new();
    for (key, val) in entries {
        match key.as_str() {
            "scope_root" => {
                let root_map = text_keyed_map_from_cbor(val, "scope-root-policy")?;
                let mut allowed_definitions: Option<Vec<DefinitionKey>> = None;
                let mut allowed_capabilities = Vec::new();
                let mut max = None;
                let mut leading = None;
                for (rk, rv) in root_map {
                    match rk.as_str() {
                        "allowed_definitions" => {
                            let CborValue::Array(items) = rv else {
                                return Err(CollabError::Structural(
                                    "scope_root.allowed_definitions must be an array".into(),
                                ));
                            };
                            let mut defs = Vec::with_capacity(items.len());
                            for item in items {
                                let dk = definition_key_from_cbor(item)?;
                                if defs.last().is_some_and(|prev| prev >= &dk) {
                                    return Err(CollabError::Structural(
                                        "scope_root.allowed_definitions must be strictly ascending and unique".into(),
                                    ));
                                }
                                defs.push(dk);
                            }
                            allowed_definitions = Some(defs);
                        }
                        "allowed_capabilities" => {
                            allowed_capabilities = decode_sorted_unique_strings(
                                rv,
                                "scope_root.allowed_capabilities",
                                true,
                            )?;
                        }
                        "max" => {
                            max = Some(expect_u64(rv, "scope_root.max").map_err(codec_error)?);
                        }
                        "leading" => {
                            let lmap = text_keyed_map_from_cbor(rv, "scope-root-leading")?;
                            let mut l_entries = None;
                            let mut l_max = None;
                            for (lk, lv) in lmap {
                                match lk.as_str() {
                                    "entries" => {
                                        let items =
                                            expect_array_min(lv, 1, "scope_root.leading.entries")
                                                .map_err(codec_error)?;
                                        let mut parsed = Vec::with_capacity(items.len());
                                        for item in items {
                                            let emap = text_keyed_map_from_cbor(
                                                item,
                                                "scope-root-leading-entry",
                                            )?;
                                            let mut definition = None;
                                            let mut field_equals = BTreeMap::new();
                                            let mut empty_texts = BTreeSet::new();
                                            for (ek, ev) in emap {
                                                match ek.as_str() {
                                                    "definition" => {
                                                        definition =
                                                            Some(definition_key_from_cbor(ev)?);
                                                    }
                                                    "field_equals" => {
                                                        let fe_map = text_keyed_map_from_cbor(
                                                            ev,
                                                            "scope_root.leading.field_equals",
                                                        )?;
                                                        if fe_map.is_empty() {
                                                            return Err(CollabError::Structural(
                                                                "scope_root.leading.field_equals must be omitted when empty".into(),
                                                            ));
                                                        }
                                                        for (fk, fv) in fe_map {
                                                            field_equals.insert(
                                                                fk,
                                                                canonical_value_from_cbor(fv)?,
                                                            );
                                                        }
                                                    }
                                                    "empty_texts" => {
                                                        let names = decode_sorted_unique_strings(
                                                            ev,
                                                            "scope_root.leading.empty_texts",
                                                            true,
                                                        )?;
                                                        empty_texts = names.into_iter().collect();
                                                    }
                                                    _ => {
                                                        return Err(CollabError::Structural(
                                                            "scope-root-leading-entry contains unknown key".into(),
                                                        ));
                                                    }
                                                }
                                            }
                                            let Some(definition) = definition else {
                                                return Err(CollabError::Structural(
                                                    "scope-root-leading-entry missing definition"
                                                        .into(),
                                                ));
                                            };
                                            parsed.push(ScopeRootLeadingEntry {
                                                definition,
                                                field_equals,
                                                empty_texts,
                                            });
                                        }
                                        l_entries = Some(parsed);
                                    }
                                    "max" => {
                                        l_max = Some(
                                            expect_u64(lv, "scope_root.leading.max")
                                                .map_err(codec_error)?,
                                        );
                                    }
                                    _ => {
                                        return Err(CollabError::Structural(
                                            "scope-root-leading contains unknown key".into(),
                                        ));
                                    }
                                }
                            }
                            let Some(entries) = l_entries else {
                                return Err(CollabError::Structural(
                                    "scope-root-leading missing entries".into(),
                                ));
                            };
                            let Some(max) = l_max else {
                                return Err(CollabError::Structural(
                                    "scope-root-leading missing max".into(),
                                ));
                            };
                            leading = Some(ScopeRootLeading { entries, max });
                        }
                        _ => {
                            return Err(CollabError::Structural(
                                "scope-root-policy contains unknown key".into(),
                            ));
                        }
                    }
                }
                let Some(allowed_definitions) = allowed_definitions else {
                    return Err(CollabError::Structural(
                        "scope-root-policy missing allowed_definitions".into(),
                    ));
                };
                scope_root = Some(ScopeRootPolicy {
                    allowed_definitions,
                    allowed_capabilities,
                    max,
                    leading,
                });
            }
            "protected_definitions" => {
                let items =
                    expect_array_min(val, 1, "protected_definitions").map_err(codec_error)?;
                for item in items {
                    let rmap = text_keyed_map_from_cbor(item, "protected-definition-rule")?;
                    let mut definition = None;
                    let mut protected_actions: Option<BTreeSet<ProtectedAction>> = None;
                    let mut protected_fields = BTreeSet::new();
                    for (rk, rv) in rmap {
                        match rk.as_str() {
                            "definition" => {
                                definition = Some(definition_key_from_cbor(rv)?);
                            }
                            "protected_actions" => {
                                let raw_actions =
                                    decode_sorted_unique_strings(rv, "protected_actions", false)?;
                                let mut parsed = BTreeSet::new();
                                for action_str in raw_actions {
                                    let action = ProtectedAction::from_str(&action_str)
                                        .ok_or_else(|| {
                                            CollabError::Structural(format!(
                                                "unknown protected action: {action_str}"
                                            ))
                                        })?;
                                    parsed.insert(action);
                                }
                                protected_actions = Some(parsed);
                            }
                            "protected_fields" => {
                                let fields =
                                    decode_sorted_unique_strings(rv, "protected_fields", true)?;
                                protected_fields = fields.into_iter().collect();
                            }
                            _ => {
                                return Err(CollabError::Structural(
                                    "protected-definition-rule contains unknown key".into(),
                                ));
                            }
                        }
                    }
                    let Some(definition) = definition else {
                        return Err(CollabError::Structural(
                            "protected-definition-rule missing definition".into(),
                        ));
                    };
                    let Some(protected_actions) = protected_actions else {
                        return Err(CollabError::Structural(
                            "protected-definition-rule missing protected_actions".into(),
                        ));
                    };
                    if protected_definitions
                        .last()
                        .is_some_and(|prev: &ProtectedDefinitionRule| prev.definition >= definition)
                    {
                        return Err(CollabError::Structural(
                            "protected_definitions must be strictly ascending and unique by definition".into(),
                        ));
                    }
                    protected_definitions.push(ProtectedDefinitionRule {
                        definition,
                        protected_actions,
                        protected_fields,
                    });
                }
            }
            "text_policy_overrides" => {
                let items =
                    expect_array_min(val, 1, "text_policy_overrides").map_err(codec_error)?;
                for item in items {
                    let omap = text_keyed_map_from_cbor(item, "text-policy-override")?;
                    let mut definition = None;
                    let mut field = None;
                    let mut allowed_marks = None;
                    let mut allowed_inlines = None;
                    for (ok, ov) in omap {
                        match ok.as_str() {
                            "definition" => {
                                definition = Some(definition_key_from_cbor(ov)?);
                            }
                            "field" => {
                                field = Some(expect_text(ov, "field").map_err(codec_error)?);
                            }
                            "allowed_marks" => {
                                let marks =
                                    decode_sorted_unique_strings(ov, "allowed_marks", false)?;
                                for key in &marks {
                                    if MarkMask::bit_for_mark_key(key).is_none() {
                                        return Err(CollabError::Structural(
                                            "invalid mark key in text_policy_overrides".into(),
                                        ));
                                    }
                                }
                                allowed_marks = Some(marks.into_iter().collect());
                            }
                            "allowed_inlines" => {
                                let inlines =
                                    decode_sorted_unique_strings(ov, "allowed_inlines", false)?;
                                for kind in &inlines {
                                    if InlineKind::from_id(kind).is_none() {
                                        return Err(CollabError::Structural(
                                            "invalid inline kind in text_policy_overrides".into(),
                                        ));
                                    }
                                }
                                allowed_inlines = Some(inlines.into_iter().collect());
                            }
                            _ => {
                                return Err(CollabError::Structural(
                                    "text-policy-override contains unknown key".into(),
                                ));
                            }
                        }
                    }
                    let Some(definition) = definition else {
                        return Err(CollabError::Structural(
                            "text-policy-override missing definition".into(),
                        ));
                    };
                    let Some(field) = field else {
                        return Err(CollabError::Structural(
                            "text-policy-override missing field".into(),
                        ));
                    };
                    if text_policy_overrides
                        .last()
                        .is_some_and(|prev: &TextPolicyOverride| {
                            (&prev.definition, &prev.field) >= (&definition, &field)
                        })
                    {
                        return Err(CollabError::Structural(
                            "text_policy_overrides must be strictly ascending and unique".into(),
                        ));
                    }
                    text_policy_overrides.push(TextPolicyOverride {
                        definition,
                        field,
                        allowed_marks,
                        allowed_inlines,
                    });
                }
            }
            _ => {
                return Err(CollabError::Structural(
                    "scope-policy-v1 contains unknown key".into(),
                ));
            }
        }
    }
    let policy = ScopePolicyV1 {
        scope_root,
        protected_definitions,
        text_policy_overrides,
    };
    validate_scope_policy_v1(&policy)?;
    Ok(policy)
}

/// Encodes a non-empty [`ScopePolicyState`] as canonical CBOR (`scope-policy-state = [entries: [+ [operation-id, scope-policy-v1]]]`).
pub fn scope_policy_state_to_cbor(state: &ScopePolicyState) -> Result<CborValue> {
    if state.entries.is_empty() {
        return Err(CollabError::Structural(
            "scope-policy-state must be omitted when empty".into(),
        ));
    }
    if state
        .entries
        .windows(2)
        .any(|pair| pair[0].operation_id >= pair[1].operation_id)
    {
        return Err(CollabError::Structural(
            "scope-policy-state entries must be strictly ascending by OperationId".into(),
        ));
    }
    let mut encoded = Vec::with_capacity(state.entries.len());
    for entry in &state.entries {
        encoded.push(CborValue::Array(vec![
            operation_id_to_cbor(&entry.operation_id),
            scope_policy_v1_to_cbor(&entry.policy)?,
        ]));
    }
    Ok(CborValue::Array(vec![CborValue::Array(encoded)]))
}

/// Strictly decodes a canonical `scope-policy-state` CBOR value (`[entries: [+ [operation-id, scope-policy-v1]]]`).
pub fn scope_policy_state_from_cbor(value: CborValue) -> Result<ScopePolicyState> {
    let mut outer = expect_array(value, 1, "scope-policy-state").map_err(codec_error)?;
    let raw_entries =
        expect_array_min(pop(&mut outer), 1, "scope-policy-entries").map_err(codec_error)?;
    let mut entries = Vec::with_capacity(raw_entries.len());
    for raw in raw_entries {
        let mut pair = expect_array(raw, 2, "scope-policy-entry")
            .map_err(codec_error)?
            .into_iter();
        let operation_id = operation_id_from_cbor(take(&mut pair))?;
        let policy = scope_policy_v1_from_cbor(take(&mut pair))?;
        entries.push(ScopePolicyEntry {
            operation_id,
            policy,
        });
    }
    ScopePolicyState::from_sorted_entries(entries)
}

/// The structural part of operation 131: `[+ component-definition-v1]`, each a map. The
/// manifest rules of ADR-0022 rule R-f belong to the kernel that owns the definitions.
fn validate_registry_append(append: &RegistryAppend) -> Result<()> {
    if append.definitions.is_empty() {
        return Err(CollabError::Structural(
            "registry-append requires at least one definition".into(),
        ));
    }
    if append
        .definitions
        .iter()
        .any(|definition| !matches!(definition, CanonicalValue::Map(_)))
    {
        return Err(CollabError::Structural(
            "registry-append definitions must be maps".into(),
        ));
    }
    Ok(())
}

fn validate_component_placement(placement: &ComponentPlacementOp) -> Result<()> {
    match &placement.action {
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
        } => {
            if let PlacementTarget::ComponentSlot { slot, .. } = target {
                if slot.is_empty() {
                    return Err(CollabError::InvalidRange);
                }
            }
            if before == after {
                return Err(CollabError::InvalidRange);
            }
            Ok(())
        }
        PlacementAction::Detach | PlacementAction::Tombstone => Ok(()),
    }
}

fn validate_comment_create(comment: &CommentCreate) -> Result<()> {
    if comment.anchor.start.text_id != comment.anchor.end.text_id || comment.message.body.is_empty()
    {
        return Err(CollabError::InvalidRange);
    }
    Ok(())
}

fn validate_delete_intervals(intervals: &[AtomInterval]) -> Result<()> {
    if intervals.is_empty() {
        return Err(CollabError::InvalidRange);
    }
    for interval in intervals {
        if interval.scalar_count == 0 {
            return Err(CollabError::InvalidRange);
        }
        interval
            .start_scalar
            .checked_add(interval.scalar_count)
            .ok_or(CollabError::InvalidRange)?;
    }
    for pair in intervals.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let a_end = a
            .start_scalar
            .checked_add(a.scalar_count)
            .ok_or(CollabError::InvalidRange)?;
        if a.run_id > b.run_id || (a.run_id == b.run_id && a_end > b.start_scalar) {
            return Err(CollabError::InvalidRange);
        }
    }
    Ok(())
}

fn metadata_to_cbor(metadata: &ChangeMetadata) -> Result<CborValue> {
    let mut entries = Vec::new();
    if let Some(value) = &metadata.principal_id {
        entries.push((CborValue::Int(0), metadata_value_to_cbor(value)));
    }
    if let Some(origin) = &metadata.origin {
        entries.push((CborValue::Int(1), CborValue::Text(origin.clone())));
    }
    if let Some(value) = &metadata.agent_run_id {
        entries.push((CborValue::Int(2), metadata_value_to_cbor(value)));
    }
    if let Some(value) = &metadata.undo_group {
        entries.push((CborValue::Int(3), metadata_value_to_cbor(value)));
    }
    if let Some(intent_label) = &metadata.intent_label {
        entries.push((CborValue::Int(4), CborValue::Text(intent_label.clone())));
    }
    if let Some(timestamp_hint_ms) = metadata.timestamp_hint_ms {
        entries.push((CborValue::Int(5), CborValue::Int(timestamp_hint_ms as i128)));
    }
    if let Some(extension) = &metadata.extension {
        entries.push((CborValue::Int(255), canonical_value_to_cbor(extension)?));
    }
    canonical_map(entries).map_err(codec_error)
}

fn metadata_from_cbor(value: CborValue) -> Result<ChangeMetadata> {
    let CborValue::Map(entries) = value else {
        return Err(CollabError::Structural("metadata must be a map".into()));
    };
    let mut metadata = ChangeMetadata::default();
    for (key, value) in entries {
        let key = expect_u64(key, "metadata-key").map_err(codec_error)?;
        match key {
            0 => metadata.principal_id = Some(metadata_value_from_cbor(value)?),
            1 => metadata.origin = Some(expect_text(value, "origin").map_err(codec_error)?),
            2 => metadata.agent_run_id = Some(metadata_value_from_cbor(value)?),
            3 => metadata.undo_group = Some(metadata_value_from_cbor(value)?),
            4 => {
                metadata.intent_label =
                    Some(expect_text(value, "intent-label").map_err(codec_error)?)
            }
            5 => {
                metadata.timestamp_hint_ms =
                    Some(expect_i64(value, "timestamp-hint").map_err(codec_error)?)
            }
            255 => metadata.extension = Some(canonical_value_from_cbor(value)?),
            _ => return Err(CollabError::Structural("unknown metadata key".into())),
        }
    }
    Ok(metadata)
}

fn metadata_value_to_cbor(value: &MetadataValue) -> CborValue {
    match value {
        MetadataValue::Bytes(bytes) => CborValue::Bytes(bytes.clone()),
        MetadataValue::Text(text) => CborValue::Text(text.clone()),
    }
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

pub fn canonical_value_to_cbor(value: &CanonicalValue) -> Result<CborValue> {
    Ok(match value {
        CanonicalValue::Null => CborValue::Null,
        CanonicalValue::Bool(value) => CborValue::Bool(*value),
        CanonicalValue::Int(value) => CborValue::Int(*value),
        CanonicalValue::Bytes(bytes) => CborValue::Bytes(bytes.clone()),
        CanonicalValue::Text(text) => CborValue::Text(text.clone()),
        CanonicalValue::Array(items) => CborValue::Array(
            items
                .iter()
                .map(canonical_value_to_cbor)
                .collect::<Result<Vec<_>>>()?,
        ),
        CanonicalValue::Map(items) => canonical_map(
            items
                .iter()
                .map(|(key, value)| {
                    Ok((
                        canonical_value_to_cbor(key)?,
                        canonical_value_to_cbor(value)?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        )
        .map_err(codec_error)?,
    })
}

pub fn canonical_value_from_cbor(value: CborValue) -> Result<CanonicalValue> {
    Ok(match value {
        CborValue::Null => CanonicalValue::Null,
        CborValue::Bool(value) => CanonicalValue::Bool(value),
        CborValue::Int(value) => CanonicalValue::Int(value),
        CborValue::Bytes(bytes) => CanonicalValue::Bytes(bytes),
        // Same payload as `Bytes`; identical on re-encode.
        CborValue::BytesInline { buf, len } => CanonicalValue::Bytes(
            buf.get(..len)
                .ok_or_else(|| CollabError::Structural("invalid inline byte length".into()))?
                .to_vec(),
        ),
        CborValue::Text(text) => CanonicalValue::Text(text),
        CborValue::Array(items) => CanonicalValue::Array(
            items
                .into_iter()
                .map(canonical_value_from_cbor)
                .collect::<Result<Vec<_>>>()?,
        ),
        CborValue::Map(items) => CanonicalValue::Map(
            items
                .into_iter()
                .map(|(key, value)| {
                    Ok((
                        canonical_value_from_cbor(key)?,
                        canonical_value_from_cbor(value)?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        // Decode never produces the encode-side splice variants.
        CborValue::Preencoded(_) | CborValue::BytesShared(_) => {
            return Err(CollabError::Structural(
                "pre-encoded CBOR is not a decodable canonical value".into(),
            ));
        }
    })
}

fn operation_to_cbor(operation: &Operation) -> Result<CborValue> {
    Ok(match operation {
        Operation::MergeBarrier => CborValue::Array(vec![CborValue::Int(0), CborValue::Null]),
        // ADR-0022 decision 2.3: [36, []], an empty payload array and no identity.
        Operation::RootTextCreate => {
            CborValue::Array(vec![CborValue::Int(36), CborValue::Array(Vec::new())])
        }
        Operation::TextInsertRun(insert) => CborValue::Array(vec![
            CborValue::Int(32),
            CborValue::Array(vec![
                insert.text_id.to_cbor(),
                atom_ref_to_cbor(&insert.left_origin),
                atom_ref_to_cbor(&insert.right_origin),
                CborValue::Bytes(insert.utf8.clone()),
            ]),
        ]),
        // ADR-0024 decision 1: [35, [text-id, left-origin, right-origin, inline-kind, value]].
        Operation::TextInsertInline(inline) => CborValue::Array(vec![
            CborValue::Int(35),
            CborValue::Array(vec![
                inline.text_id.to_cbor(),
                atom_ref_to_cbor(&inline.left_origin),
                atom_ref_to_cbor(&inline.right_origin),
                CborValue::Text(inline.kind.id().to_owned()),
                canonical_value_to_cbor(&inline.value)?,
            ]),
        ]),
        Operation::TextDeleteAtoms(delete) => CborValue::Array(vec![
            CborValue::Int(33),
            CborValue::Array(vec![
                delete.text_id.to_cbor(),
                CborValue::Array(delete.intervals.iter().map(atom_interval_to_cbor).collect()),
            ]),
        ]),
        Operation::TextMarkSpan(mark) => CborValue::Array(vec![
            CborValue::Int(34),
            CborValue::Array(vec![
                mark.text_id.to_cbor(),
                text_anchor_to_cbor(&mark.start),
                text_anchor_to_cbor(&mark.end),
                CborValue::Text(mark.key.clone()),
                mark_value_to_cbor(&mark.value)?,
                CborValue::Int(mark_boundary_mode_to_u64(mark.boundary_mode) as i128),
                optional_anchor_association_to_cbor(mark.explicit_start_association),
                optional_anchor_association_to_cbor(mark.explicit_end_association),
            ]),
        ]),
        Operation::CommentCreate(comment) => {
            CborValue::Array(vec![CborValue::Int(80), comment_create_to_cbor(comment)])
        }
        Operation::CommentAppendMessage(append) => CborValue::Array(vec![
            CborValue::Int(81),
            CborValue::Array(vec![
                append.comment_id.to_cbor(),
                comment_message_to_cbor(&append.message),
            ]),
        ]),
        Operation::CommentSetStatus(set) => CborValue::Array(vec![
            CborValue::Int(82),
            CborValue::Array(vec![
                set.comment_id.to_cbor(),
                CborValue::Int(comment_status_to_u64(set.status) as i128),
            ]),
        ]),
        Operation::ComponentPlacement(placement) => CborValue::Array(vec![
            CborValue::Int(128),
            CborValue::Array(vec![
                placement.component_id.to_cbor(),
                placement_action_to_cbor(&placement.action),
            ]),
        ]),
        Operation::ComponentCreate(create) => CborValue::Array(vec![
            CborValue::Int(129),
            CborValue::Array(vec![
                pinned_definition_key_to_cbor(&create.definition),
                text_keyed_map_to_cbor(
                    create
                        .initial_fields
                        .iter()
                        .map(|(name, value)| Ok((name, canonical_value_to_cbor(value)?)))
                        .collect::<Result<Vec<_>>>()?,
                )?,
                text_keyed_map_to_cbor(
                    create
                        .references
                        .iter()
                        .map(|(name, reference)| {
                            Ok((
                                name,
                                CborValue::Array(vec![
                                    reference.target_scope.to_cbor(),
                                    reference.target_component.to_cbor(),
                                ]),
                            ))
                        })
                        .collect::<Result<Vec<_>>>()?,
                )?,
            ]),
        ]),
        Operation::ComponentSetField(set) => CborValue::Array(vec![
            CborValue::Int(130),
            CborValue::Array(vec![
                set.component_id.to_cbor(),
                CborValue::Text(set.field.clone()),
                set.key
                    .as_ref()
                    .map_or(CborValue::Null, |key| CborValue::Text(key.clone())),
                mark_value_to_cbor(&set.value)?,
            ]),
        ]),
        Operation::RegistryAppend(append) => CborValue::Array(vec![
            CborValue::Int(131),
            CborValue::Array(vec![CborValue::Array(
                append
                    .definitions
                    .iter()
                    .map(canonical_value_to_cbor)
                    .collect::<Result<Vec<_>>>()?,
            )]),
        ]),
        Operation::ScopePolicySet(policy) => {
            CborValue::Array(vec![CborValue::Int(132), scope_policy_v1_to_cbor(policy)?])
        }
    })
}

fn operation_from_cbor(value: CborValue) -> Result<Operation> {
    // Decodes by value: every payload element is moved out of its decoded
    // array in forward field order instead of cloned per field, preserving
    // the original per-field error precedence.
    let mut items = expect_array(value, 2, "operation").map_err(codec_error)?;
    let payload = pop(&mut items);
    let opcode = expect_u64(pop(&mut items), "operation-opcode").map_err(codec_error)?;
    match opcode {
        0 => Ok(Operation::MergeBarrier),
        36 => {
            expect_array(payload, 0, "root-text-create").map_err(codec_error)?;
            Ok(Operation::RootTextCreate)
        }
        32 => {
            let mut payload = expect_array(payload, 4, "text-insert-run")
                .map_err(codec_error)?
                .into_iter();
            Ok(Operation::TextInsertRun(TextInsertRun {
                text_id: TextId::from_cbor_as(take(&mut payload), "text-id")?,
                left_origin: atom_ref_from_cbor(take(&mut payload))?,
                right_origin: atom_ref_from_cbor(take(&mut payload))?,
                utf8: expect_bytes(take(&mut payload), "insert-utf8").map_err(codec_error)?,
            }))
        }
        35 => {
            let mut payload = expect_array(payload, 5, "text-insert-inline")
                .map_err(codec_error)?
                .into_iter();
            let text_id = TextId::from_cbor_as(take(&mut payload), "text-id")?;
            let left_origin = atom_ref_from_cbor(take(&mut payload))?;
            let right_origin = atom_ref_from_cbor(take(&mut payload))?;
            let kind_id = expect_text(take(&mut payload), "inline-kind").map_err(codec_error)?;
            // The kind is a member of a closed set (rule I5): an identifier outside it is refused
            // with the one class of the text catalogs, as an invalid mark key is.
            let kind = InlineKind::from_id(&kind_id).ok_or(CollabError::InvalidRange)?;
            Ok(Operation::TextInsertInline(TextInsertInline {
                text_id,
                left_origin,
                right_origin,
                kind,
                value: canonical_value_from_cbor(take(&mut payload))?,
            }))
        }
        33 => {
            let mut payload = expect_array(payload, 2, "text-delete-atoms")
                .map_err(codec_error)?
                .into_iter();
            let text_id = TextId::from_cbor_as(take(&mut payload), "text-id")?;
            let intervals = match take(&mut payload) {
                CborValue::Array(items) if !items.is_empty() => items
                    .into_iter()
                    .map(atom_interval_from_cbor)
                    .collect::<Result<Vec<_>>>()?,
                _ => {
                    return Err(CollabError::Structural(
                        "delete intervals must be non-empty".into(),
                    ))
                }
            };
            Ok(Operation::TextDeleteAtoms(TextDeleteAtoms {
                text_id,
                intervals,
            }))
        }
        34 => {
            let mut payload = expect_array(payload, 8, "text-mark-span")
                .map_err(codec_error)?
                .into_iter();
            Ok(Operation::TextMarkSpan(TextMarkSpan {
                text_id: TextId::from_cbor_as(take(&mut payload), "text-id")?,
                start: text_anchor_from_cbor(take(&mut payload))?,
                end: text_anchor_from_cbor(take(&mut payload))?,
                key: expect_text(take(&mut payload), "mark-key").map_err(codec_error)?,
                value: mark_value_from_cbor(take(&mut payload))?,
                boundary_mode: mark_boundary_mode_from_u64(
                    expect_u64(take(&mut payload), "mark-boundary-mode").map_err(codec_error)?,
                )?,
                explicit_start_association: optional_anchor_association_from_cbor(take(
                    &mut payload,
                ))?,
                explicit_end_association: optional_anchor_association_from_cbor(take(
                    &mut payload,
                ))?,
            }))
        }
        80 => Ok(Operation::CommentCreate(comment_create_from_cbor(payload)?)),
        81 => {
            let items = expect_array(payload, 2, "comment-append-message").map_err(codec_error)?;
            Ok(Operation::CommentAppendMessage(CommentAppendMessage {
                comment_id: CommentId::from_cbor_as(items[0].clone(), "comment-id")?,
                message: comment_message_from_cbor(items[1].clone())?,
            }))
        }
        82 => {
            let items = expect_array(payload, 2, "comment-set-status").map_err(codec_error)?;
            Ok(Operation::CommentSetStatus(CommentSetStatus {
                comment_id: CommentId::from_cbor_as(items[0].clone(), "comment-id")?,
                status: comment_status_from_u64(
                    expect_u64(items[1].clone(), "comment-status").map_err(codec_error)?,
                )?,
            }))
        }
        128 => {
            let mut payload = expect_array(payload, 2, "component-placement")
                .map_err(codec_error)?
                .into_iter();
            Ok(Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: ComponentId::from_cbor_as(take(&mut payload), "component-id")?,
                action: placement_action_from_cbor(take(&mut payload))?,
            }))
        }
        129 => {
            let mut payload = expect_array(payload, 3, "component-create")
                .map_err(codec_error)?
                .into_iter();
            let definition = pinned_definition_key_from_cbor(take(&mut payload))?;
            let initial_fields = text_keyed_map_from_cbor(take(&mut payload), "initial-fields")?
                .into_iter()
                .map(|(name, value)| Ok((name, canonical_value_from_cbor(value)?)))
                .collect::<Result<BTreeMap<_, _>>>()?;
            let references = text_keyed_map_from_cbor(take(&mut payload), "references")?
                .into_iter()
                .map(|(name, value)| {
                    let mut target = expect_array(value, 2, "component-reference")
                        .map_err(codec_error)?
                        .into_iter();
                    Ok((
                        name,
                        ComponentReference {
                            target_scope: ScopeId::from_cbor_as(take(&mut target), "target-scope")?,
                            target_component: ComponentId::from_cbor_as(
                                take(&mut target),
                                "target-component",
                            )?,
                        },
                    ))
                })
                .collect::<Result<BTreeMap<_, _>>>()?;
            Ok(Operation::ComponentCreate(ComponentCreate {
                definition,
                initial_fields,
                references,
            }))
        }
        130 => {
            let mut payload = expect_array(payload, 4, "component-set-field")
                .map_err(codec_error)?
                .into_iter();
            let component_id = ComponentId::from_cbor_as(take(&mut payload), "component-id")?;
            let field = field_name_from_cbor(take(&mut payload))?;
            let key = match take(&mut payload) {
                CborValue::Null => None,
                value => Some(expect_text(value, "field-key").map_err(codec_error)?),
            };
            let value = mark_value_from_cbor(take(&mut payload))?;
            Ok(Operation::ComponentSetField(ComponentSetField {
                component_id,
                field,
                key,
                value,
            }))
        }
        131 => {
            let mut payload = expect_array(payload, 1, "registry-append")
                .map_err(codec_error)?
                .into_iter();
            let definitions = expect_array_min(take(&mut payload), 1, "registry-definitions")
                .map_err(codec_error)?
                .into_iter()
                .map(canonical_value_from_cbor)
                .collect::<Result<Vec<_>>>()?;
            Ok(Operation::RegistryAppend(RegistryAppend { definitions }))
        }
        132 => Ok(Operation::ScopePolicySet(scope_policy_v1_from_cbor(
            payload,
        )?)),
        _ => Err(CollabError::Structural("unknown operation opcode".into())),
    }
}

pub fn placement_action_to_cbor(action: &PlacementAction) -> CborValue {
    match action {
        PlacementAction::Attach {
            target,
            before,
            after,
        } => CborValue::Array(vec![
            CborValue::Int(0),
            placement_target_to_cbor(target),
            block_ref_to_cbor(*before),
            block_ref_to_cbor(*after),
        ]),
        PlacementAction::Move {
            target,
            before,
            after,
        } => CborValue::Array(vec![
            CborValue::Int(1),
            placement_target_to_cbor(target),
            block_ref_to_cbor(*before),
            block_ref_to_cbor(*after),
        ]),
        PlacementAction::Detach => CborValue::Array(vec![CborValue::Int(2)]),
        PlacementAction::Tombstone => CborValue::Array(vec![CborValue::Int(3)]),
        PlacementAction::Restore {
            target,
            before,
            after,
        } => CborValue::Array(vec![
            CborValue::Int(4),
            placement_target_to_cbor(target),
            block_ref_to_cbor(*before),
            block_ref_to_cbor(*after),
        ]),
    }
}

pub fn placement_action_from_cbor(value: CborValue) -> Result<PlacementAction> {
    let items = expect_array_min(value, 1, "placement-action").map_err(codec_error)?;
    let tag = expect_u64(items[0].clone(), "placement-action-tag").map_err(codec_error)?;
    match (tag, items.len()) {
        (0, 4) => {
            let target = placement_target_from_cbor(items[1].clone())?;
            let before = block_ref_from_cbor(items[2].clone())?;
            let after = block_ref_from_cbor(items[3].clone())?;
            if before == after {
                return Err(CollabError::InvalidRange);
            }
            Ok(PlacementAction::Attach {
                target,
                before,
                after,
            })
        }
        (1, 4) => {
            let target = placement_target_from_cbor(items[1].clone())?;
            let before = block_ref_from_cbor(items[2].clone())?;
            let after = block_ref_from_cbor(items[3].clone())?;
            if before == after {
                return Err(CollabError::InvalidRange);
            }
            Ok(PlacementAction::Move {
                target,
                before,
                after,
            })
        }
        (2, 1) => Ok(PlacementAction::Detach),
        (3, 1) => Ok(PlacementAction::Tombstone),
        (4, 4) => {
            let target = placement_target_from_cbor(items[1].clone())?;
            let before = block_ref_from_cbor(items[2].clone())?;
            let after = block_ref_from_cbor(items[3].clone())?;
            if before == after {
                return Err(CollabError::InvalidRange);
            }
            Ok(PlacementAction::Restore {
                target,
                before,
                after,
            })
        }
        _ => Err(CollabError::Structural("invalid placement action".into())),
    }
}

fn atom_interval_to_cbor(interval: &AtomInterval) -> CborValue {
    CborValue::Array(vec![
        operation_id_to_cbor(&interval.run_id),
        CborValue::Int(interval.start_scalar as i128),
        CborValue::Int(interval.scalar_count as i128),
    ])
}

fn atom_interval_from_cbor(value: CborValue) -> Result<AtomInterval> {
    let items = expect_array(value, 3, "atom-interval").map_err(codec_error)?;
    let start_scalar = expect_u64(items[1].clone(), "start-scalar").map_err(codec_error)?;
    let scalar_count = expect_u64(items[2].clone(), "scalar-count").map_err(codec_error)?;
    if scalar_count == 0 {
        return Err(CollabError::InvalidRange);
    }
    Ok(AtomInterval {
        run_id: operation_id_from_cbor(items[0].clone())?,
        start_scalar: u32::try_from(start_scalar).map_err(|_| CollabError::InvalidRange)?,
        scalar_count: u32::try_from(scalar_count).map_err(|_| CollabError::InvalidRange)?,
    })
}

fn text_range_to_cbor(range: &TextRange) -> CborValue {
    CborValue::Array(vec![
        text_anchor_to_cbor(&range.start),
        text_anchor_to_cbor(&range.end),
    ])
}

fn text_range_from_cbor(value: CborValue) -> Result<TextRange> {
    let items = expect_array(value, 2, "text-range").map_err(codec_error)?;
    Ok(TextRange {
        start: text_anchor_from_cbor(items[0].clone())?,
        end: text_anchor_from_cbor(items[1].clone())?,
    })
}

/// The payload of operation 80: `[anchor, status, message, quoted-context, created-by]`. It
/// carries no identity (ADR-0022 rule I1); the CommentId is derived from the OperationId.
fn comment_create_to_cbor(comment: &CommentCreate) -> CborValue {
    CborValue::Array(vec![
        text_range_to_cbor(&comment.anchor),
        CborValue::Int(comment_status_to_u64(comment.status) as i128),
        comment_message_to_cbor(&comment.message),
        match &comment.quoted_context {
            Some(value) => CborValue::Text(value.clone()),
            None => CborValue::Null,
        },
        metadata_value_to_cbor(&comment.created_by),
    ])
}

fn comment_create_from_cbor(value: CborValue) -> Result<CommentCreate> {
    let items = expect_array(value, 5, "comment-create").map_err(codec_error)?;
    let message = comment_message_from_cbor(items[2].clone())?;
    let anchor = text_range_from_cbor(items[0].clone())?;
    let status = comment_status_from_u64(
        expect_u64(items[1].clone(), "comment-status").map_err(codec_error)?,
    )?;
    let quoted_context = match items[3].clone() {
        CborValue::Null => None,
        value => Some(expect_text(value, "quoted-context").map_err(codec_error)?),
    };
    let created_by = metadata_value_from_cbor(items[4].clone())?;
    if anchor.start.text_id != anchor.end.text_id {
        return Err(CollabError::InvalidRange);
    }
    Ok(CommentCreate {
        anchor,
        status,
        message,
        quoted_context,
        created_by,
    })
}

fn comment_message_to_cbor(message: &CommentMessage) -> CborValue {
    CborValue::Array(vec![
        metadata_value_to_cbor(&message.author),
        CborValue::Text(message.body.clone()),
    ])
}

fn comment_message_from_cbor(value: CborValue) -> Result<CommentMessage> {
    let items = expect_array(value, 2, "comment-message").map_err(codec_error)?;
    let body = expect_text(items[1].clone(), "comment-body").map_err(codec_error)?;
    if body.is_empty() {
        return Err(CollabError::InvalidRange);
    }
    Ok(CommentMessage {
        author: metadata_value_from_cbor(items[0].clone())?,
        body,
    })
}

fn comment_status_to_u64(status: CommentStatus) -> u64 {
    match status {
        CommentStatus::Open => 0,
        CommentStatus::Resolved => 1,
    }
}

fn comment_status_from_u64(value: u64) -> Result<CommentStatus> {
    match value {
        0 => Ok(CommentStatus::Open),
        1 => Ok(CommentStatus::Resolved),
        _ => Err(CollabError::Structural("invalid comment status".into())),
    }
}

const COMPONENT_ID_DOMAIN: &[u8] = b"collab-runtime/component-id/v1";
const OWNED_TEXT_ID_DOMAIN: &[u8] = b"collab-runtime/owned-text-id/v1";
const COMMENT_ID_DOMAIN: &[u8] = b"collab-runtime/comment-id/v1";
const ROOT_TEXT_ID_DOMAIN: &[u8] = b"collab-runtime/root-text-id/v1";

/// SHA-256 over `domain || 0x00 || bytes`, the domain-separated form of ADR-0022 decision 2.1.
fn domain_separated_digest(domain: &[u8], bytes: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(domain);
    hash.update([0]);
    hash.update(bytes);
    hash.finalize().into()
}

/// The ComponentId of the creating operation 129 (ADR-0022 rule I1): the first 16 bytes of
/// SHA-256 over the domain and the canonical CBOR of its OperationId.
pub fn component_id_for_create(creating: OperationId) -> Result<ComponentId> {
    let bytes = encode(&operation_id_to_cbor(&creating)).map_err(codec_error)?;
    let digest = domain_separated_digest(COMPONENT_ID_DOMAIN, &bytes);
    ComponentId::try_from_slice(&digest[..16])
}

/// The CommentId of the creating operation 80 (ADR-0022 decision 2.1): the first 16 bytes of
/// SHA-256 over the domain and the canonical CBOR of its OperationId.
pub fn comment_id_for_create(creating: OperationId) -> Result<CommentId> {
    let bytes = encode(&operation_id_to_cbor(&creating)).map_err(codec_error)?;
    let digest = domain_separated_digest(COMMENT_ID_DOMAIN, &bytes);
    CommentId::try_from_slice(&digest[..16])
}

/// The TextId of the root text that the operation 36 `creating` creates (ADR-0022 decision 2.3,
/// RT1): the first 16 bytes of SHA-256 over the domain and the canonical CBOR of its OperationId.
pub fn root_text_id_for_create(creating: OperationId) -> Result<TextId> {
    let bytes = encode(&operation_id_to_cbor(&creating)).map_err(codec_error)?;
    let digest = domain_separated_digest(ROOT_TEXT_ID_DOMAIN, &bytes);
    TextId::try_from_slice(&digest[..16])
}

/// The OwnedTextId of one owned field of the creating operation 129 (ADR-0022 rule I3): the first
/// 16 bytes of SHA-256 over the domain and the canonical CBOR of `[operation-id, field-name]`.
pub fn owned_text_id_for_create(creating: OperationId, field: &str) -> Result<TextId> {
    let bytes = encode(&CborValue::Array(vec![
        operation_id_to_cbor(&creating),
        CborValue::Text(field.to_owned()),
    ]))
    .map_err(codec_error)?;
    let digest = domain_separated_digest(OWNED_TEXT_ID_DOMAIN, &bytes);
    TextId::try_from_slice(&digest[..16])
}

/// The grammar of `type-id` (wire-protocol.cddl): one to 128 bytes. The identifier grammar of
/// ADR-0022 rule R-f step 3 is enforced at definition admission, not here.
fn validate_type_id(type_id: &str) -> Result<()> {
    if type_id.is_empty() || type_id.len() > 128 {
        return Err(CollabError::Structural(
            "type-id must be 1 to 128 bytes".into(),
        ));
    }
    Ok(())
}

/// The grammar of `field-name` (wire-protocol.cddl): one to 64 bytes.
fn validate_field_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 64 {
        return Err(CollabError::Structural(
            "field-name must be 1 to 64 bytes".into(),
        ));
    }
    Ok(())
}

fn field_name_from_cbor(value: CborValue) -> Result<String> {
    let name = expect_text(value, "field-name").map_err(codec_error)?;
    validate_field_name(&name)?;
    Ok(name)
}

/// `[type-id, component-schema-version, definition-hash]` (ADR-0022 rule R-c). The hash is
/// exactly 32 bytes and the schema version is 1 to 4294967295.
fn pinned_definition_key_to_cbor(key: &PinnedDefinitionKey) -> CborValue {
    CborValue::Array(vec![
        CborValue::Text(key.type_id.clone()),
        CborValue::Int(i128::from(key.schema_version)),
        CborValue::Bytes(key.definition_hash.to_vec()),
    ])
}

fn pinned_definition_key_from_cbor(value: CborValue) -> Result<PinnedDefinitionKey> {
    let mut items = expect_array(value, 3, "pinned-definition-key")
        .map_err(codec_error)?
        .into_iter();
    let type_id = expect_text(take(&mut items), "type-id").map_err(codec_error)?;
    validate_type_id(&type_id)?;
    let schema_version =
        expect_u64(take(&mut items), "component-schema-version").map_err(codec_error)?;
    if !(1..=u64::from(u32::MAX)).contains(&schema_version) {
        return Err(CollabError::Structural(
            "component-schema-version must be 1 to 4294967295".into(),
        ));
    }
    let hash = expect_bytes(take(&mut items), "definition-hash").map_err(codec_error)?;
    let definition_hash: [u8; 32] = hash
        .as_slice()
        .try_into()
        .map_err(|_| CollabError::Structural("definition-hash must be 32 bytes".into()))?;
    Ok(PinnedDefinitionKey {
        type_id,
        schema_version: schema_version as u32,
        definition_hash,
    })
}

/// A CBOR map whose keys are field names. Duplicate keys are refused.
fn text_keyed_map_to_cbor<'a>(
    entries: impl IntoIterator<Item = (&'a String, CborValue)>,
) -> Result<CborValue> {
    let mut pairs = Vec::new();
    for (name, value) in entries {
        validate_field_name(name)?;
        pairs.push((CborValue::Text(name.clone()), value));
    }
    canonical_map(pairs).map_err(codec_error)
}

fn text_keyed_map_from_cbor(
    value: CborValue,
    what: &'static str,
) -> Result<BTreeMap<String, CborValue>> {
    let CborValue::Map(items) = value else {
        return Err(CollabError::Structural(format!("{what} must be a map")));
    };
    let mut map = BTreeMap::new();
    for (key, value) in items {
        let name = field_name_from_cbor(key)?;
        if map.insert(name, value).is_some() {
            return Err(CollabError::Structural(format!(
                "{what} has a duplicate key"
            )));
        }
    }
    Ok(map)
}

fn mark_value_to_cbor(value: &MarkValue) -> Result<CborValue> {
    Ok(match value {
        MarkValue::Clear => CborValue::Array(vec![CborValue::Int(0)]),
        MarkValue::Set(value) => {
            CborValue::Array(vec![CborValue::Int(1), canonical_value_to_cbor(value)?])
        }
    })
}

fn mark_value_from_cbor(value: CborValue) -> Result<MarkValue> {
    let items = expect_array_min(value, 1, "mark-value").map_err(codec_error)?;
    let tag = expect_u64(items[0].clone(), "mark-value-tag").map_err(codec_error)?;
    match (tag, items.len()) {
        (0, 1) => Ok(MarkValue::Clear),
        (1, 2) => Ok(MarkValue::Set(canonical_value_from_cbor(items[1].clone())?)),
        _ => Err(CollabError::Structural("invalid mark value".into())),
    }
}

fn optional_anchor_association_to_cbor(value: Option<AnchorAssociation>) -> CborValue {
    match value {
        Some(value) => CborValue::Int(anchor_association_to_u64(value) as i128),
        None => CborValue::Null,
    }
}

fn optional_anchor_association_from_cbor(value: CborValue) -> Result<Option<AnchorAssociation>> {
    match value {
        CborValue::Null => Ok(None),
        value => Ok(Some(anchor_association_from_u64(
            expect_u64(value, "anchor-association").map_err(codec_error)?,
        )?)),
    }
}

fn mark_boundary_mode_to_u64(value: MarkBoundaryMode) -> u64 {
    match value {
        MarkBoundaryMode::Fixed => 0,
        MarkBoundaryMode::Expanding => 1,
        MarkBoundaryMode::Explicit => 2,
    }
}

fn mark_boundary_mode_from_u64(value: u64) -> Result<MarkBoundaryMode> {
    match value {
        0 => Ok(MarkBoundaryMode::Fixed),
        1 => Ok(MarkBoundaryMode::Expanding),
        2 => Ok(MarkBoundaryMode::Explicit),
        _ => Err(CollabError::InvalidRange),
    }
}

fn pop(items: &mut Vec<CborValue>) -> CborValue {
    items.pop().expect("caller checked array length")
}

fn take(items: &mut std::vec::IntoIter<CborValue>) -> CborValue {
    items.next().expect("caller checked array length")
}

fn codec_error(error: collab_codec::CodecError) -> CollabError {
    error.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_types::{AtomRef, BlockRef};

    fn record_with(
        actor_id: ActorId,
        actor_sequence: u64,
        dependencies: Vec<ChangeId>,
        tag: u8,
    ) -> ChangeRecord {
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id,
            actor_sequence,
            dependencies,
            transaction_id: TransactionId::from_bytes([tag; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        ChangeRecord::from_body(body).unwrap()
    }

    #[test]
    fn change_body_hash_round_trips() {
        let actor = ActorId::from_hex("00000000000000000000000000000001").unwrap();
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let bytes = body.canonical_bytes().unwrap();
        let decoded = ChangeBody::decode_canonical(&bytes).unwrap();
        assert_eq!(decoded, body);
        assert_eq!(decoded.change_id().unwrap(), body.change_id().unwrap());
    }

    #[test]
    fn change_body_rejects_unsupported_version_structurally() {
        let mut body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: ActorId::from_bytes([1; 16]),
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let bytes = encode(&body.to_cbor().unwrap()).unwrap();
        assert_eq!(ChangeBody::decode_canonical(&bytes).unwrap(), body);

        body.format_version = 1;
        let bytes = encode(&body.to_cbor().unwrap()).unwrap();
        assert!(matches!(
            ChangeBody::decode_canonical(&bytes),
            Err(CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::ChangeBody,
                requested: 1,
                supported: &[2],
            })
        ));

        body.format_version = 3;
        let bytes = encode(&body.to_cbor().unwrap()).unwrap();
        assert!(matches!(
            ChangeBody::decode_canonical(&bytes),
            Err(CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::ChangeBody,
                requested: 3,
                supported: &[2],
            })
        ));

        let mut value = body.to_cbor().unwrap();
        let CborValue::Array(items) = &mut value else {
            panic!("change body must be an array");
        };
        items[0] = CborValue::Int(u64::MAX as i128);
        let bytes = encode(&value).unwrap();
        assert!(matches!(
            ChangeBody::decode_canonical(&bytes),
            Err(CollabError::UnsupportedArtifactVersion {
                artifact: ArtifactKind::ChangeBody,
                requested: u64::MAX,
                supported: &[2],
            })
        ));
    }

    #[test]
    fn change_body_round_trips_placement() {
        let actor = ActorId::from_bytes([1; 16]);
        let comp = ComponentId::from_bytes([2; 16]);
        let op = Operation::ComponentPlacement(ComponentPlacementOp {
            component_id: comp,
            action: PlacementAction::Move {
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        });
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![op],
        })
        .unwrap();
        let bytes = body.canonical_bytes().unwrap();
        let decoded = ChangeBody::decode_canonical(&bytes).unwrap();
        assert_eq!(decoded, body);
        assert_eq!(decoded.change_id().unwrap(), body.change_id().unwrap());
        assert_eq!(
            change_id_for_bytes(&bytes).unwrap(),
            body.change_id().unwrap()
        );
    }

    fn registry_append_body(
        definitions: Vec<CanonicalValue>,
        operations: Vec<Operation>,
    ) -> Result<ChangeBody> {
        let mut operations = operations;
        operations.push(Operation::RegistryAppend(RegistryAppend { definitions }));
        ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: ActorId::from_bytes([1; 16]),
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations,
        })
    }

    #[test]
    fn operation_131_round_trips_with_its_literal_tag_and_shape() {
        // Operation 131 is [131, [definitions: [+ component-definition-v1]]]. The payload
        // array holds one element, the definitions array, and each definition is a map.
        let manifest = CanonicalValue::Map(vec![(
            CanonicalValue::Text("manifest_format".into()),
            CanonicalValue::Int(1),
        )]);
        let body = registry_append_body(vec![manifest.clone()], Vec::new()).unwrap();
        let bytes = body.canonical_bytes().unwrap();
        let decoded = ChangeBody::decode_canonical(&bytes).unwrap();
        assert_eq!(decoded, body);
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
        let Operation::RegistryAppend(append) = &decoded.operations()[0] else {
            panic!("operation 131 decodes to RegistryAppend")
        };
        assert_eq!(append.definitions, vec![manifest]);
        assert_eq!(decoded.operations()[0].opcode(), 131);

        // The operation tag is the first element of the operation: 0x82 0x18 0x83 is
        // [131, ...] and follows the operation array header.
        let tag = encode(&CborValue::Array(vec![
            CborValue::Int(131),
            CborValue::Array(Vec::new()),
        ]))
        .unwrap();
        assert_eq!(&tag[..3], &[0x82, 0x18, 0x83]);
        assert!(bytes.windows(3).any(|window| window == [0x82, 0x18, 0x83]));
    }

    #[test]
    fn operation_131_refuses_an_empty_list_and_a_non_map_definition() {
        // The CDDL requires at least one definition, and each definition is a map.
        assert_eq!(
            registry_append_body(Vec::new(), Vec::new()).unwrap_err(),
            CollabError::Structural("registry-append requires at least one definition".into())
        );
        assert_eq!(
            registry_append_body(vec![CanonicalValue::Int(1)], Vec::new()).unwrap_err(),
            CollabError::Structural("registry-append definitions must be maps".into())
        );
        // A non-map definition inside an otherwise valid change is refused at decode.
        let valid =
            registry_append_body(vec![CanonicalValue::Map(Vec::new())], Vec::new()).unwrap();
        let mut value = collab_codec::decode_canonical(&valid.canonical_bytes().unwrap()).unwrap();
        let CborValue::Array(items) = &mut value else {
            panic!()
        };
        let CborValue::Array(operations) = &mut items[8] else {
            panic!()
        };
        let CborValue::Array(operation) = &mut operations[0] else {
            panic!()
        };
        let CborValue::Array(payload) = &mut operation[1] else {
            panic!()
        };
        let CborValue::Array(definitions) = &mut payload[0] else {
            panic!()
        };
        definitions[0] = CborValue::Array(vec![CborValue::Int(1)]);
        assert!(ChangeBody::decode_canonical(&encode(&value).unwrap()).is_err());
    }

    #[test]
    fn change_set_hash_has_separate_domain() {
        assert_eq!(
            change_set_hash_for_ids(Vec::<ChangeId>::new())
                .unwrap()
                .to_hex(),
            "4843403b28d9110afe596704a17969fae15dad2a30e4ce31f8ee30b0b8c07d56"
        );
    }

    #[test]
    fn change_body_rejects_invalid_operation_payloads() {
        let actor = ActorId::from_hex("00000000000000000000000000000001").unwrap();
        let text_id = TextId::default();
        let invalid_utf8 = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::TextInsertRun(TextInsertRun {
                text_id,
                left_origin: AtomRef::Start,
                right_origin: AtomRef::End,
                utf8: vec![0xff],
            })],
        });
        assert!(matches!(invalid_utf8, Err(CollabError::InvalidUtf8)));

        let empty_mark_key = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::TextMarkSpan(TextMarkSpan {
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
                key: String::new(),
                value: MarkValue::Clear,
                boundary_mode: MarkBoundaryMode::Fixed,
                explicit_start_association: None,
                explicit_end_association: None,
            })],
        });
        assert!(matches!(empty_mark_key, Err(CollabError::InvalidRange)));
    }

    fn record_for(
        actor_hex: &str,
        actor_sequence: u64,
        dependencies: Vec<ChangeId>,
    ) -> ChangeRecord {
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: ActorId::from_hex(actor_hex).unwrap(),
                actor_sequence,
                dependencies,
                transaction_id: TransactionId::default(),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap()
    }

    /// The pre-Kahn reference algorithm, kept verbatim as the equivalence
    /// oracle: repeatedly emit the smallest not-yet-replayed id whose
    /// dependencies are all replayed.
    fn naive_replay_order(records: &[ChangeRecord]) -> Vec<ChangeId> {
        let records: BTreeMap<ChangeId, ChangeRecord> = records
            .iter()
            .map(|record| (record.id(), record.clone()))
            .collect();
        let mut replayed = BTreeSet::new();
        let mut out = Vec::with_capacity(records.len());
        while out.len() < records.len() {
            let next = records
                .iter()
                .filter(|(id, _)| !replayed.contains(*id))
                .filter(|(_, record)| {
                    record
                        .body
                        .dependencies
                        .iter()
                        .all(|dep| replayed.contains(dep))
                })
                .map(|(id, _)| *id)
                .next();
            let Some(next) = next else {
                break;
            };
            replayed.insert(next);
            out.push(next);
        }
        out
    }

    #[test]
    fn kahn_replay_order_matches_naive_reference_on_diamond_and_fork() {
        // Diamond: root -> {mid_a, mid_b} -> top, plus a second actor fork off
        // the root and a chain depending on an id outside the set.
        let root = record_for("000000000000000000000000000000aa", 1, Vec::new());
        let mid_a = record_for("000000000000000000000000000000aa", 2, vec![root.id()]);
        let mid_b = record_for("000000000000000000000000000000bb", 1, vec![root.id()]);
        let top = record_for(
            "000000000000000000000000000000cc",
            1,
            vec![mid_a.id(), mid_b.id()],
        );
        let fork = record_for("000000000000000000000000000000dd", 1, vec![root.id()]);
        let outside = record_for(
            "000000000000000000000000000000ee",
            1,
            vec![ChangeId::try_from_slice(&[0x5a; 32]).unwrap()],
        );
        let orphan_child = record_for("000000000000000000000000000000ee", 2, vec![outside.id()]);

        let records = vec![root, mid_a, mid_b, top, fork, outside, orphan_child];
        let kahn = reference_replay_order(&records);
        let naive = naive_replay_order(&records);
        assert_eq!(kahn, naive);
        // The unsatisfiable record and its dependent are excluded by both.
        assert_eq!(kahn.len(), 5);
        // The Kahn output is a valid topological order.
        let positions: BTreeMap<ChangeId, usize> = kahn
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, index))
            .collect();
        for record in &records {
            let Some(position) = positions.get(&record.id()) else {
                continue;
            };
            for dep in &record.body().dependencies {
                if let Some(dep_position) = positions.get(dep) {
                    assert!(dep_position < position);
                }
            }
        }
    }

    #[test]
    fn quarantine_rebuild_keeps_accepted_records_with_compacted_dependencies() {
        // Snapshot coverage: actor A seq 1 is compacted history with a known id.
        let compacted_id = ChangeId::try_from_slice(&[0x11; 32]).unwrap();
        let compacted_actor = ActorId::from_hex("000000000000000000000000000000aa").unwrap();
        let mut graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
            Version {
                actor_max: BTreeMap::from([(compacted_actor, 1)]),
                heads: BTreeSet::from([compacted_id]),
            },
            BTreeMap::from([((compacted_actor, 1), compacted_id)]),
            BTreeMap::from([(compacted_id, BTreeSet::new())]),
            Vec::new(),
        )
        .unwrap();
        let config = RuntimeConfig::default();

        // Two post-snapshot actors build on the compacted head.
        let survivor = record_for("000000000000000000000000000000bb", 1, vec![compacted_id]);
        let survivor_child = record_for("000000000000000000000000000000bb", 2, vec![survivor.id()]);
        let doomed = record_for("000000000000000000000000000000cc", 1, vec![compacted_id]);
        for record in [&survivor, &survivor_child, &doomed] {
            assert!(matches!(
                graph
                    .ingest_local_body(record.body().clone(), &config)
                    .unwrap(),
                IngestStatus::Accepted { .. }
            ));
        }

        // Quarantining an unrelated branch triggers rebuild_indexes_from_accepted.
        graph.quarantine_change_branch(doomed.id()).unwrap();

        // The surviving chain depends on compacted history and must survive
        // the rebuild instead of being silently dropped.
        assert!(graph.quarantined().contains(&doomed.id()));
        assert!(graph.accepted().contains_key(&survivor.id()));
        assert!(graph.accepted().contains_key(&survivor_child.id()));
        // replay_order treats compacted ids as proven, so the chain replays
        // in dependency order on top of the snapshot.
        let order = graph.replay_order();
        let survivor_index = order.iter().position(|id| *id == survivor.id()).unwrap();
        let child_index = order
            .iter()
            .position(|id| *id == survivor_child.id())
            .unwrap();
        assert!(survivor_index < child_index);
        assert!(graph.version().heads.contains(&survivor_child.id()));
    }

    #[test]
    fn actor_clock_entries_match_the_materialized_merged_index() {
        // Mixed graph: compacted coverage from a snapshot plus live accepted
        // records from two actors. The borrow-based merged iterator (used by
        // every state hash) must yield exactly the entries and order of the
        // cloning actor_clock_index() it replaces.
        let compacted_id = ChangeId::try_from_slice(&[0x22; 32]).unwrap();
        let compacted_actor = ActorId::from_hex("000000000000000000000000000000aa").unwrap();
        let mut graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
            Version {
                actor_max: BTreeMap::from([(compacted_actor, 1)]),
                heads: BTreeSet::from([compacted_id]),
            },
            BTreeMap::from([((compacted_actor, 1), compacted_id)]),
            BTreeMap::from([(compacted_id, BTreeSet::new())]),
            Vec::new(),
        )
        .unwrap();
        let config = RuntimeConfig::default();
        let first = record_for("000000000000000000000000000000bb", 1, vec![compacted_id]);
        let second = record_for("000000000000000000000000000000bb", 2, vec![first.id()]);
        let other = record_for("000000000000000000000000000000cc", 1, vec![compacted_id]);
        for record in [&first, &second, &other] {
            graph
                .ingest_local_body(record.body().clone(), &config)
                .unwrap();
        }

        let merged: Vec<_> = graph.actor_clock_entries().collect();
        let materialized: Vec<_> = graph.actor_clock_index().into_iter().collect();
        assert_eq!(merged, materialized);
        assert_eq!(merged.len(), 4);

        // The empty and compacted-only shapes must agree as well.
        let empty = ChangeGraph::default();
        assert_eq!(empty.actor_clock_entries().count(), 0);
    }

    #[test]
    fn child_before_parent_stays_pending() {
        let actor = ActorId::from_hex("00000000000000000000000000000001").unwrap();
        let parent = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: actor,
                actor_sequence: 1,
                dependencies: Vec::new(),
                transaction_id: TransactionId::default(),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        let child = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 2,
            dependencies: vec![parent.id()],
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let mut graph = ChangeGraph::default();
        let config = RuntimeConfig::default();
        assert_eq!(
            graph.ingest_local_body(child, &config).unwrap(),
            IngestStatus::Pending
        );
        assert!(matches!(
            graph
                .ingest_local_body(parent.body().clone(), &config)
                .unwrap(),
            IngestStatus::Accepted { .. }
        ));
        assert!(graph.pending().is_empty());
        assert_eq!(graph.pending_bytes, 0);
    }

    #[test]
    fn structured_change_limits_report_actual_and_maximum_before_mutation() {
        let record = record_for("00000000000000000000000000000071", 1, Vec::new());
        let bytes = record.canonical_bytes().to_vec();
        let config = RuntimeConfig {
            max_change_bytes: bytes.len() - 1,
            ..RuntimeConfig::default()
        };
        let mut graph = ChangeGraph::default();
        assert_eq!(
            graph.ingest_canonical_bytes(&bytes, &config),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::ChangeBytes,
                actual: bytes.len() as u64,
                maximum: config.max_change_bytes as u64,
            })
        );
        assert!(graph.accepted().is_empty());
        assert!(graph.pending().is_empty());

        let operation_config = RuntimeConfig {
            max_operations_per_change: 0,
            ..RuntimeConfig::default()
        };
        assert_eq!(
            graph.ingest_local_body(record.body().clone(), &operation_config),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::OperationsPerChange,
                actual: 1,
                maximum: 0,
            })
        );
        assert!(graph.accepted().is_empty());
    }

    #[test]
    fn change_record_decode_enforces_every_v1_semantic_ceiling() {
        fn body_with(
            metadata: ChangeMetadata,
            dependencies: Vec<ChangeId>,
            operations: Vec<Operation>,
        ) -> ChangeBody {
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: ActorId::default(),
                actor_sequence: 1,
                dependencies,
                transaction_id: TransactionId::default(),
                metadata,
                operations,
            })
            .unwrap()
        }

        fn assert_limit(body: ChangeBody, expected: LimitKind, maximum: u64) {
            let bytes = body.canonical_bytes().unwrap();
            assert!(bytes.len() <= RuntimeConfig::default().max_change_bytes);
            assert!(matches!(
                ChangeRecord::decode(&bytes),
                Err(CollabError::LimitExceeded {
                    limit,
                    maximum: actual_maximum,
                    ..
                }) if limit == expected && actual_maximum == maximum
            ));
        }

        assert_limit(
            body_with(
                ChangeMetadata::default(),
                Vec::new(),
                vec![Operation::MergeBarrier; 4097],
            ),
            LimitKind::OperationsPerChange,
            4096,
        );

        let dependencies = (0..257_u16)
            .map(|index| {
                let mut bytes = [0_u8; 32];
                bytes[..2].copy_from_slice(&index.to_be_bytes());
                ChangeId::try_from_slice(&bytes).unwrap()
            })
            .collect();
        assert_limit(
            body_with(
                ChangeMetadata::default(),
                dependencies,
                vec![Operation::MergeBarrier],
            ),
            LimitKind::DirectDependencies,
            256,
        );

        assert_limit(
            body_with(
                ChangeMetadata {
                    intent_label: Some("m".repeat(16 * 1024)),
                    ..ChangeMetadata::default()
                },
                Vec::new(),
                vec![Operation::MergeBarrier],
            ),
            LimitKind::MetadataBytes,
            16 * 1024,
        );

        assert_limit(
            body_with(
                ChangeMetadata::default(),
                Vec::new(),
                vec![Operation::TextInsertRun(TextInsertRun {
                    text_id: TextId::default(),
                    left_origin: AtomRef::Start,
                    right_origin: AtomRef::End,
                    utf8: vec![b'x'; 256 * 1024 + 1],
                })],
            ),
            LimitKind::InsertRunBytes,
            256 * 1024,
        );

        let intervals = (0..4097_u32)
            .map(|start_scalar| AtomInterval {
                run_id: OperationId::new(ActorId::default(), 1, 0).unwrap(),
                start_scalar,
                scalar_count: 1,
            })
            .collect();
        assert_limit(
            body_with(
                ChangeMetadata::default(),
                Vec::new(),
                vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
                    text_id: TextId::default(),
                    intervals,
                })],
            ),
            LimitKind::DeleteIntervals,
            4096,
        );
    }

    #[test]
    fn raised_runtime_config_cannot_raise_v1_change_ceilings() {
        let config = RuntimeConfig {
            max_change_bytes: usize::MAX,
            max_operations_per_change: usize::MAX,
            max_direct_dependencies: usize::MAX,
            max_metadata_bytes: usize::MAX,
            max_insert_run_bytes: usize::MAX,
            max_delete_intervals: usize::MAX,
            ..RuntimeConfig::default()
        };
        assert_eq!(config.effective_max_change_bytes(), 1024 * 1024);
        assert_eq!(config.effective_max_operations_per_change(), 4096);
        assert_eq!(config.effective_max_direct_dependencies(), 256);
        assert_eq!(config.effective_max_metadata_bytes(), 16 * 1024);
        assert_eq!(config.effective_max_insert_run_bytes(), 256 * 1024);
        assert_eq!(config.effective_max_delete_intervals(), 4096);

        let body = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: ActorId::default(),
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier; 4097],
        })
        .unwrap();
        assert!(matches!(
            ChangeRecord::decode_with_config(&body.canonical_bytes().unwrap(), &config),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::OperationsPerChange,
                maximum: 4096,
                ..
            })
        ));
    }

    #[test]
    fn change_and_anchor_decoders_enforce_artifact_depth_profiles() {
        let mut deep_change = vec![0x81; 65];
        deep_change.push(0xf6);
        assert_eq!(
            ChangeBody::decode_canonical(&deep_change),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::CborNestingDepth,
                actual: 65,
                maximum: 64,
            })
        );

        let mut deep_anchor = vec![0x81; 9];
        deep_anchor.push(0xf6);
        assert_eq!(
            decode_text_anchor(TEXT_ANCHOR_FORMAT_VERSION as u64, &deep_anchor),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::CborNestingDepth,
                actual: 9,
                maximum: 8,
            })
        );
        let raised = DecodeLimits {
            max_input_bytes: usize::MAX,
            max_depth: usize::MAX,
            max_total_values: usize::MAX,
            max_array_entries: usize::MAX,
            max_map_entries: usize::MAX,
            max_byte_string_bytes: usize::MAX,
            max_text_string_bytes: usize::MAX,
            max_total_payload_bytes: usize::MAX,
        };
        assert_eq!(
            decode_text_anchor_with_limits(TEXT_ANCHOR_FORMAT_VERSION as u64, &deep_anchor, raised,),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::CborNestingDepth,
                actual: 9,
                maximum: 8,
            })
        );
    }

    #[test]
    fn pending_count_bytes_and_dependency_fanout_budgets_are_atomic() {
        let missing = ChangeId::try_from_slice(&[0x77; 32]).unwrap();
        let first = record_for("00000000000000000000000000000072", 1, vec![missing]);
        let second = record_for("00000000000000000000000000000073", 1, vec![missing]);

        let count_config = RuntimeConfig {
            max_pending_changes: 1,
            ..RuntimeConfig::default()
        };
        let mut count_graph = ChangeGraph::default();
        assert_eq!(
            count_graph
                .ingest_local_body(first.body().clone(), &count_config)
                .unwrap(),
            IngestStatus::Pending
        );
        assert_eq!(
            count_graph.ingest_local_body(second.body().clone(), &count_config),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::PendingChanges,
                actual: 2,
                maximum: 1,
            })
        );
        assert_eq!(count_graph.pending().len(), 1);

        let bytes_config = RuntimeConfig {
            max_pending_bytes: first.canonical_bytes().len(),
            ..RuntimeConfig::default()
        };
        let mut bytes_graph = ChangeGraph::default();
        bytes_graph
            .ingest_local_body(first.body().clone(), &bytes_config)
            .unwrap();
        let expected_bytes = first
            .canonical_bytes()
            .len()
            .saturating_add(second.canonical_bytes().len());
        assert_eq!(
            bytes_graph.ingest_local_body(second.body().clone(), &bytes_config),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::PendingBytes,
                actual: expected_bytes as u64,
                maximum: bytes_config.max_pending_bytes as u64,
            })
        );
        assert_eq!(bytes_graph.pending_bytes, first.canonical_bytes().len());

        let fanout_config = RuntimeConfig {
            max_dependency_fanout: 1,
            ..RuntimeConfig::default()
        };
        let mut fanout_graph = ChangeGraph::default();
        fanout_graph
            .ingest_local_body(first.body().clone(), &fanout_config)
            .unwrap();
        assert_eq!(
            fanout_graph.ingest_local_body(second.body().clone(), &fanout_config),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::DependencyFanout,
                actual: 2,
                maximum: 1,
            })
        );
        assert_eq!(fanout_graph.pending().len(), 1);
    }

    #[test]
    fn frontier_above_256_heads_converges_in_every_delivery_order_and_collapses_on_merge_barrier() {
        let count = collab_types::MAX_DIRECT_DEPENDENCIES_V1 + 2; // 258 > 256
        let concurrent: Vec<ChangeRecord> = (1..=count)
            .map(|idx| {
                let mut actor_bytes = [0u8; 16];
                actor_bytes[..8].copy_from_slice(&(idx as u64).to_be_bytes());
                ChangeRecord::from_body(
                    ChangeBody::new(ChangeBodyInit {
                        document_id: DocumentId::default(),
                        scope_id: ScopeId::default(),
                        actor_id: ActorId::from_bytes(actor_bytes),
                        actor_sequence: 1,
                        dependencies: Vec::new(),
                        transaction_id: TransactionId::default(),
                        metadata: ChangeMetadata::default(),
                        operations: vec![Operation::MergeBarrier],
                    })
                    .unwrap(),
                )
                .unwrap()
            })
            .collect();

        let config = RuntimeConfig::default();
        let mut baseline = ChangeGraph::default();
        for record in &concurrent {
            baseline
                .ingest_validated_record(record.clone(), &config)
                .unwrap();
        }
        assert_eq!(baseline.accepted().len(), count);
        assert_eq!(baseline.version().heads.len(), count);

        // Find the actor whose accepted change sits at the very end of `heads` (index 257),
        // and verify `canonical_dependencies_for_actor` caps at 256 while retaining `previous`.
        let max_head = *baseline.version().heads.iter().next_back().unwrap();
        let max_head_actor = baseline.record(&max_head).unwrap().body().actor_id();
        let deps_for_max_actor = baseline.canonical_dependencies_for_actor(max_head_actor);
        assert_eq!(
            deps_for_max_actor.len(),
            collab_types::MAX_DIRECT_DEPENDENCIES_V1
        );
        assert!(deps_for_max_actor.contains(&max_head));

        let merger_actor = ActorId::from_bytes([0xff; 16]);
        let barrier_1_deps = baseline.canonical_dependencies_for_actor(merger_actor);
        assert_eq!(
            barrier_1_deps.len(),
            collab_types::MAX_DIRECT_DEPENDENCIES_V1
        );
        let barrier_1 = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: merger_actor,
                actor_sequence: 1,
                dependencies: barrier_1_deps,
                transaction_id: TransactionId::default(),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        baseline
            .ingest_validated_record(barrier_1.clone(), &config)
            .unwrap();
        assert_eq!(baseline.version().heads.len(), 3);

        let barrier_2_deps = baseline.canonical_dependencies_for_actor(merger_actor);
        assert_eq!(barrier_2_deps.len(), 3);
        assert!(barrier_2_deps.contains(&barrier_1.id()));
        let barrier_2 = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: merger_actor,
                actor_sequence: 2,
                dependencies: barrier_2_deps,
                transaction_id: TransactionId::default(),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        baseline
            .ingest_validated_record(barrier_2.clone(), &config)
            .unwrap();
        assert_eq!(baseline.version().heads, BTreeSet::from([barrier_2.id()]));

        let mut all_records = concurrent;
        all_records.push(barrier_1);
        all_records.push(barrier_2);

        let mut reverse = all_records.clone();
        reverse.reverse();
        let mut interleaved = Vec::with_capacity(all_records.len());
        let mid = all_records.len() / 2;
        for idx in 0..mid {
            interleaved.push(all_records[mid + idx].clone());
            interleaved.push(all_records[idx].clone());
        }
        if all_records.len() % 2 == 1 {
            interleaved.push(all_records.last().unwrap().clone());
        }

        let strict_frontier = RuntimeConfig {
            max_frontier_heads: 4,
            ..RuntimeConfig::default()
        };
        let expected_accepted: Vec<ChangeId> = baseline.accepted().keys().copied().collect();
        let expected_version = baseline.version();
        for order in [&all_records, &reverse, &interleaved] {
            let mut replica = ChangeGraph::default();
            for record in order {
                replica
                    .ingest_validated_record(record.clone(), &strict_frontier)
                    .unwrap();
            }
            assert_eq!(
                replica.accepted().keys().copied().collect::<Vec<_>>(),
                expected_accepted
            );
            assert_eq!(replica.version(), expected_version);
        }
    }

    #[test]
    fn late_pending_promotion_limit_failure_restores_the_entire_graph() {
        let parent = record_for("00000000000000000000000000000076", 1, Vec::new());
        let first_child = record_for("00000000000000000000000000000077", 1, vec![parent.id()]);
        let second_child = (0u32..1024)
            .map(|nonce| {
                ChangeRecord::from_body(
                    ChangeBody::new(ChangeBodyInit {
                        document_id: DocumentId::default(),
                        scope_id: ScopeId::default(),
                        actor_id: ActorId::from_hex("00000000000000000000000000000078").unwrap(),
                        actor_sequence: 1,
                        dependencies: vec![parent.id()],
                        transaction_id: TransactionId::from_bytes([nonce as u8; 16]),
                        metadata: ChangeMetadata {
                            intent_label: Some(format!("two-ops-{nonce}")),
                            ..ChangeMetadata::default()
                        },
                        operations: vec![Operation::MergeBarrier, Operation::MergeBarrier],
                    })
                    .unwrap(),
                )
                .unwrap()
            })
            .find(|candidate| candidate.id() > first_child.id())
            .unwrap();
        let mut graph = ChangeGraph::default();
        assert_eq!(
            graph
                .ingest_validated_record(first_child, &RuntimeConfig::default())
                .unwrap(),
            IngestStatus::Pending
        );
        assert_eq!(
            graph
                .ingest_validated_record(second_child, &RuntimeConfig::default())
                .unwrap(),
            IngestStatus::Pending
        );
        let before = format!("{graph:#?}");
        let strict = RuntimeConfig {
            max_operations_per_change: 1,
            ..RuntimeConfig::default()
        };

        assert_eq!(
            graph.ingest_local_body(parent.body().clone(), &strict),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::OperationsPerChange,
                actual: 2,
                maximum: 1,
            })
        );
        assert_eq!(format!("{graph:#?}"), before);
    }

    #[test]
    fn lower_fork_winner_limit_failure_restores_the_entire_graph() {
        fn fork(origin: &str) -> ChangeRecord {
            ChangeRecord::from_body(
                ChangeBody::new(ChangeBodyInit {
                    document_id: DocumentId::default(),
                    scope_id: ScopeId::default(),
                    actor_id: ActorId::from_hex("00000000000000000000000000000079").unwrap(),
                    actor_sequence: 1,
                    dependencies: Vec::new(),
                    transaction_id: TransactionId::default(),
                    metadata: ChangeMetadata {
                        origin: Some(origin.into()),
                        ..ChangeMetadata::default()
                    },
                    operations: vec![Operation::MergeBarrier],
                })
                .unwrap(),
            )
            .unwrap()
        }

        let mut forks = [fork("fork-a"), fork("fork-b")];
        forks.sort_by_key(ChangeRecord::id);
        let [lower, higher] = forks;
        let child_of_lower = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: ActorId::from_hex("0000000000000000000000000000007a").unwrap(),
                actor_sequence: 1,
                dependencies: vec![lower.id()],
                transaction_id: TransactionId::default(),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier, Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        let mut graph = ChangeGraph::default();
        graph
            .ingest_local_body(higher.body().clone(), &RuntimeConfig::default())
            .unwrap();
        assert_eq!(
            graph
                .ingest_validated_record(child_of_lower, &RuntimeConfig::default())
                .unwrap(),
            IngestStatus::Pending
        );
        let before = format!("{graph:#?}");
        let strict = RuntimeConfig {
            max_operations_per_change: 1,
            ..RuntimeConfig::default()
        };

        assert_eq!(
            graph.ingest_local_body(lower.body().clone(), &strict),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::OperationsPerChange,
                actual: 2,
                maximum: 1,
            })
        );
        assert_eq!(format!("{graph:#?}"), before);
    }

    #[test]
    fn actor_sequence_must_depend_on_previous_known_change() {
        let actor = ActorId::from_hex("00000000000000000000000000000001").unwrap();
        let first = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let second_without_previous_dep = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 2,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();

        let mut graph = ChangeGraph::default();
        let config = RuntimeConfig::default();
        graph.ingest_local_body(first, &config).unwrap();
        assert!(matches!(
            graph.ingest_local_body(second_without_previous_dep, &config),
            Err(CollabError::Structural(_))
        ));
    }

    #[test]
    fn pending_actor_sequence_without_previous_dependency_is_quarantined_after_previous_arrives() {
        let actor = ActorId::from_hex("00000000000000000000000000000001").unwrap();
        let first_record = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: actor,
                actor_sequence: 1,
                dependencies: Vec::new(),
                transaction_id: TransactionId::default(),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        let second = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 2,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let second_id = second.change_id().unwrap();

        let mut graph = ChangeGraph::default();
        let config = RuntimeConfig::default();
        assert_eq!(
            graph.ingest_local_body(second, &config).unwrap(),
            IngestStatus::Pending
        );
        assert!(matches!(
            graph
                .ingest_local_body(first_record.body().clone(), &config)
                .unwrap(),
            IngestStatus::Accepted { .. }
        ));
        assert!(graph.pending().is_empty());
        assert!(graph.quarantined().contains(&second_id));
        assert!(graph.accepted().contains_key(&first_record.id()));
    }

    #[test]
    fn lower_pending_fork_restores_the_compacted_frontier() {
        let base_actor = ActorId::from_hex("00000000000000000000000000000001").unwrap();
        let fork_actor = ActorId::from_hex("0000000000000000000000000000004a").unwrap();
        let missing_actor = ActorId::from_hex("0000000000000000000000000000004b").unwrap();
        let body = |actor_id, dependencies, nonce: u8| {
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id,
                actor_sequence: 1,
                dependencies,
                transaction_id: TransactionId::from_bytes([nonce; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap()
        };
        let base = body(base_actor, Vec::new(), 0);
        let base_id = base.change_id().unwrap();
        let missing_id = body(missing_actor, vec![base_id], 0).change_id().unwrap();
        let high = (1u8..=64)
            .map(|nonce| body(fork_actor, vec![base_id], nonce))
            .max_by_key(|candidate| candidate.change_id().unwrap())
            .unwrap();
        let low = (65u8..=128)
            .map(|nonce| body(fork_actor, vec![base_id, missing_id], nonce))
            .min_by_key(|candidate| candidate.change_id().unwrap())
            .unwrap();
        let high_id = high.change_id().unwrap();
        assert!(low.change_id().unwrap() < high_id);
        let config = RuntimeConfig::default();

        let mut compacted = ChangeGraph::from_snapshot_coverage_with_dependencies(
            Version {
                actor_max: BTreeMap::from([(base_actor, 1)]),
                heads: BTreeSet::from([base_id]),
            },
            BTreeMap::from([((base_actor, 1), base_id)]),
            BTreeMap::from([(base_id, BTreeSet::new())]),
            Vec::new(),
        )
        .unwrap();
        let mut accepted = ChangeGraph::default();
        accepted.ingest_local_body(base, &config).unwrap();
        for graph in [&mut compacted, &mut accepted] {
            graph.ingest_local_body(high.clone(), &config).unwrap();
            assert_eq!(graph.version().heads, BTreeSet::from([high_id]));
            assert_eq!(
                graph.ingest_local_body(low.clone(), &config).unwrap(),
                IngestStatus::Pending
            );
            assert!(graph.quarantined().contains(&high_id));
            assert_eq!(graph.version().heads, BTreeSet::from([base_id]));
            assert_eq!(graph.version().actor_max, BTreeMap::from([(base_actor, 1)]));
        }
    }

    #[test]
    fn pending_actor_fork_quarantines_losing_branch() {
        let actor_a = ActorId::from_hex("0000000000000000000000000000000a").unwrap();
        let actor_b = ActorId::from_hex("0000000000000000000000000000000b").unwrap();
        let dependency = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: actor_b,
                actor_sequence: 1,
                dependencies: Vec::new(),
                transaction_id: TransactionId::default(),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        let first = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor_a,
            actor_sequence: 1,
            dependencies: vec![dependency.id()],
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata {
                intent_label: Some("first".into()),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let second = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor_a,
            actor_sequence: 1,
            dependencies: vec![dependency.id()],
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata {
                intent_label: Some("second".into()),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let first_id = first.change_id().unwrap();
        let second_id = second.change_id().unwrap();
        let low = first_id.min(second_id);
        let high = first_id.max(second_id);

        let mut graph = ChangeGraph::default();
        let config = RuntimeConfig::default();
        assert_eq!(
            graph.ingest_local_body(first, &config).unwrap(),
            IngestStatus::Pending
        );
        assert_eq!(
            graph.ingest_local_body(second, &config).unwrap(),
            IngestStatus::Pending
        );
        assert_eq!(graph.pending().len(), 2);
        graph
            .ingest_local_body(dependency.body().clone(), &config)
            .unwrap();
        assert!(graph.quarantined().contains(&high));
        assert!(graph.accepted().contains_key(&low));
        assert!(!graph.accepted().contains_key(&high));
    }

    #[test]
    fn actor_fork_lower_incoming_winner_is_counted_as_promoted() {
        let actor = ActorId::from_hex("0000000000000000000000000000000a").unwrap();
        let first = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata {
                intent_label: Some("first".into()),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let second = ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata {
                intent_label: Some("second".into()),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap();
        let (high, low) = if first.change_id().unwrap() > second.change_id().unwrap() {
            (first, second)
        } else {
            (second, first)
        };

        let mut graph = ChangeGraph::default();
        let config = RuntimeConfig::default();
        let _ = graph.ingest_local_body(high, &config).unwrap();
        assert_eq!(
            graph.ingest_local_body(low, &config).unwrap(),
            IngestStatus::Accepted {
                promoted: vec![graph.version().heads.iter().next().copied().unwrap()],
                rebuild_required: true,
            }
        );
    }

    #[test]
    fn operation_causality_requires_both_actor_clock_identities() {
        let actor = ActorId::from_bytes([9; 16]);
        let first_change = ChangeId::from_bytes([1; 32]);
        let graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
            Version {
                actor_max: BTreeMap::from([(actor, 1)]),
                heads: BTreeSet::from([first_change]),
            },
            BTreeMap::from([((actor, 1), first_change)]),
            BTreeMap::from([(first_change, BTreeSet::new())]),
            [],
        )
        .unwrap();

        let known = OperationId::new(actor, 1, 0).unwrap();
        let unknown = OperationId::new(actor, 2, 0).unwrap();
        assert!(!graph.operation_happens_before(known, unknown));
        assert!(!graph.operation_happens_before(unknown, known));
    }

    #[test]
    fn compact_accepted_history_moves_coverage_and_stays_causally_closed() {
        let actor_a = ActorId::from_bytes([1; 16]);
        let mut graph = ChangeGraph::default();
        let config = RuntimeConfig::default();
        let first = record_with(actor_a, 1, vec![], 1);
        let second = record_with(actor_a, 2, vec![first.id()], 2);
        graph
            .ingest_validated_record(first.clone(), &config)
            .unwrap();
        graph
            .ingest_validated_record(second.clone(), &config)
            .unwrap();
        let version_before = graph.version();

        let compacted = graph.compact_accepted_history();
        assert_eq!(compacted, 2);
        assert!(graph.accepted().is_empty());
        assert!(graph.contains_change(&first.id()));
        assert!(graph.contains_change(&second.id()));
        assert_eq!(graph.version(), version_before);
        assert_eq!(
            graph.change_id_for_actor_clock(actor_a, 2),
            Some(second.id())
        );
        assert!(graph.replay_order().is_empty());

        // Redelivery of compacted history is an idempotent duplicate.
        assert_eq!(
            graph
                .ingest_validated_record(first.clone(), &config)
                .unwrap(),
            IngestStatus::Duplicate
        );
        // The compacted coverage round-trips through the strict constructor,
        // proving causal closure of the moved dependency sets.
        let rebuilt = ChangeGraph::from_snapshot_coverage_with_dependencies(
            graph.version(),
            graph.actor_clock_index(),
            graph
                .actor_clock_entries()
                .map(|((_, _), id)| {
                    (
                        id,
                        graph
                            .direct_dependencies(id)
                            .copied()
                            .collect::<BTreeSet<_>>(),
                    )
                })
                .collect(),
            BTreeSet::new(),
        )
        .unwrap();
        assert!(rebuilt.contains_change(&second.id()));

        // A tail change depending on compacted coverage is accepted without
        // replaying compacted ancestors (the causal seam).
        let mut tail_graph = graph.clone();
        let tail = record_with(actor_a, 3, vec![second.id()], 3);
        assert!(matches!(
            tail_graph.ingest_validated_record(tail, &config).unwrap(),
            IngestStatus::Accepted { .. }
        ));
    }

    #[test]
    fn compact_accepted_up_to_compacts_subset_preserves_tail_and_guards_stale_or_non_closed_coverage(
    ) {
        let actor_a = ActorId::from_bytes([1; 16]);
        let actor_b = ActorId::from_bytes([2; 16]);
        let mut graph = ChangeGraph::default();
        let config = RuntimeConfig::default();

        let t1 = record_with(actor_a, 1, vec![], 1);
        let t2 = record_with(actor_a, 2, vec![t1.id()], 2);
        let b1 = record_with(actor_b, 1, vec![t1.id()], 3);

        graph.ingest_validated_record(t1.clone(), &config).unwrap();
        let v1_version = graph.version();
        let v1_clock = graph.actor_clock_index();

        graph.ingest_validated_record(t2.clone(), &config).unwrap();
        graph.ingest_validated_record(b1.clone(), &config).unwrap();
        let full_version_before = graph.version();

        // Stale/mismatched actor-clock entry returns Ok(0) without mutating.
        let mut stale_clock = v1_clock.clone();
        stale_clock.insert((actor_a, 1), ChangeId::from_bytes([0xee; 32]));
        assert_eq!(
            graph
                .compact_accepted_up_to(&v1_version, &stale_clock)
                .unwrap(),
            0
        );
        assert_eq!(graph.accepted().len(), 3);

        // Non-causally-closed coverage (t2 without t1) returns Structural error.
        let non_closed_version = Version {
            actor_max: BTreeMap::from([(actor_a, 2)]),
            heads: BTreeSet::from([t2.id()]),
        };
        let non_closed_clock = BTreeMap::from([((actor_a, 2), t2.id())]);
        assert!(matches!(
            graph.compact_accepted_up_to(&non_closed_version, &non_closed_clock),
            Err(CollabError::Structural(_))
        ));
        assert_eq!(graph.accepted().len(), 3);

        // Partial compaction up to v1 compacts ONLY t1 while keeping t2 and b1 in accepted.
        let compacted = graph
            .compact_accepted_up_to(&v1_version, &v1_clock)
            .unwrap();
        assert_eq!(compacted, 1);
        assert_eq!(graph.accepted().len(), 2);
        assert!(!graph.accepted().contains_key(&t1.id()));
        assert!(graph.accepted().contains_key(&t2.id()));
        assert!(graph.accepted().contains_key(&b1.id()));
        assert!(graph.contains_change(&t1.id()));
        assert!(graph.is_compacted_actor_clock(actor_a, 1));
        assert!(!graph.is_compacted_actor_clock(actor_a, 2));
        assert_eq!(graph.version(), full_version_before);
        assert!(graph.happens_before(t1.id(), t2.id()));
        assert!(graph.happens_before(t1.id(), b1.id()));
        assert!(!graph.happens_before(t2.id(), b1.id()));

        // Re-running on already-compacted coverage is a clean no-op.
        assert_eq!(
            graph
                .compact_accepted_up_to(&v1_version, &v1_clock)
                .unwrap(),
            0
        );
    }

    #[test]
    fn reverse_dependency_quarantine_closure_matches_the_transitive_closure() {
        let actor_a = ActorId::from_bytes([11; 16]);
        let actor_b = ActorId::from_bytes([12; 16]);
        let config = RuntimeConfig::default();
        let mut graph = ChangeGraph::default();
        // Diamond over a doomed root plus an unrelated survivor chain and a
        // pending descendant: root -> {left, right} -> join; survivor chain
        // from another actor; a pending record depending on join.
        let root = record_with(actor_a, 1, vec![], 10);
        let left = record_with(actor_a, 2, vec![root.id()], 11);
        let right = record_with(actor_b, 1, vec![root.id()], 12);
        let join = record_with(actor_b, 2, vec![left.id(), right.id()], 13);
        let survivor = record_with(ActorId::from_bytes([13; 16]), 1, vec![], 14);
        for record in [&root, &left, &right, &join, &survivor] {
            graph
                .ingest_validated_record((*record).clone(), &config)
                .unwrap();
        }
        let pending_child = record_with(
            actor_b,
            4,
            vec![join.id(), record_with(actor_b, 3, vec![], 99).id()],
            15,
        );
        assert_eq!(
            graph
                .ingest_validated_record(pending_child.clone(), &config)
                .unwrap(),
            IngestStatus::Pending
        );

        graph.quarantine_change_branch(root.id()).unwrap();
        for doomed in [&root, &left, &right, &join] {
            assert!(!graph.contains_change(&doomed.id()));
            assert!(graph.quarantined().contains(&doomed.id()));
        }
        assert!(graph.quarantined().contains(&pending_child.id()));
        assert!(graph.contains_change(&survivor.id()));
        assert!(graph.pending().is_empty());
    }
    #[test]
    fn final_actor_clock_does_not_schedule_a_wrapped_successor() {
        // Accepting a change requires its dependencies to be accepted first: the
        // version vector of the change is built from theirs. The test therefore
        // accepts a parent and makes the final-clock change depend on it, instead of
        // accepting an absent dependency directly.
        let actor = ActorId::from_bytes([1; 16]);
        let parent_actor = ActorId::from_bytes([4; 16]);
        let parent = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: parent_actor,
                actor_sequence: 1,
                dependencies: Vec::new(),
                transaction_id: transaction_id_for_actor(parent_actor, 1),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        let record = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: actor,
                actor_sequence: u64::MAX,
                dependencies: vec![parent.id()],
                transaction_id: transaction_id_for_actor(actor, u64::MAX),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        let mut graph = ChangeGraph::default();
        graph
            .pending_by_actor_clock
            .insert((actor, 0), BTreeSet::from([ChangeId::from_bytes([3; 32])]));
        graph.accept_ready(Arc::new(parent)).unwrap();
        // Exercise the accepted-clock bookkeeping primitive directly; no
        // synthetic sparse snapshot is admitted or claimed to prove recovery.
        graph.accept_ready(Arc::new(record.clone())).unwrap();
        assert_eq!(graph.version().actor_max[&actor], u64::MAX);
        assert!(graph.promotion_candidates.is_empty());
        assert!(graph.accepted().contains_key(&record.id()));
    }

    /// Failure detected (RM4.2 item 5, CO4): a happens-before query walks the dependency
    /// graph instead of answering from the per-change version vectors, so its cost grows
    /// with the history. The dependency-lookup counter must stay at zero across every pair
    /// of a 60-change, two-actor history with merges.
    #[test]
    fn happens_before_queries_do_not_traverse_dependencies() {
        let config = RuntimeConfig::default();
        let alpha = ActorId::from_hex("000000000000000000000000000000a1").unwrap();
        let beta = ActorId::from_hex("000000000000000000000000000000b2").unwrap();
        let mut graph = ChangeGraph::default();
        let mut ids = Vec::new();
        let mut last_by_actor: BTreeMap<ActorId, ChangeId> = BTreeMap::new();
        for step in 0..60u64 {
            let actor = if step % 2 == 0 { alpha } else { beta };
            let sequence = step / 2 + 1;
            // The current heads (the other actor's latest change, or this actor's own
            // predecessor) form the dependency set, as SPEC-002 section 5 requires.
            let mut deps: Vec<ChangeId> = last_by_actor.values().copied().collect();
            deps.sort();
            deps.dedup();
            let record = record_with_nonce(actor, sequence, deps, step as u8);
            let id = record.id();
            graph.ingest_validated_record(record, &config).unwrap();
            last_by_actor.insert(actor, id);
            ids.push(id);
        }
        DEPENDENCY_LOOKUPS.with(|lookups| lookups.set(0));
        let mut answered = 0usize;
        for &ancestor in &ids {
            for &descendant in &ids {
                let _ = graph.happens_before(ancestor, descendant);
                answered += 1;
            }
        }
        let lookups = DEPENDENCY_LOOKUPS.with(|lookups| lookups.get());
        assert_eq!(answered, 3600);
        assert_eq!(
            lookups, 0,
            "{answered} happens-before queries read {lookups} dependency sets"
        );
    }

    fn record_with_nonce(
        actor: ActorId,
        actor_sequence: u64,
        dependencies: Vec<ChangeId>,
        nonce: u8,
    ) -> ChangeRecord {
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: actor,
                actor_sequence,
                dependencies,
                transaction_id: TransactionId::from_bytes([nonce; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap()
    }

    /// Failure detected (RM4.2 item 5): the version vectors allocate more trie nodes than
    /// the measured regression bounds. A linear single-actor history must allocate exactly
    /// one leaf per change (the single-actor bound: one 88-byte node per change, with no
    /// dependence on the actor count). Round-robin and fan-in families are measured guards,
    /// not proofs: a merge allocates one node per changed subtree, and round-robin with all
    /// actors as dependencies changes about three subtrees per change, while fan-in on eight
    /// actors changes one. The counts are printed for the evidence record.
    #[test]
    fn version_vector_nodes_per_family_stay_within_the_bound() {
        let config = RuntimeConfig::default();
        let run = |actors: u8, changes: u64, merge_all_heads: bool| -> (usize, usize) {
            let actor_ids: Vec<ActorId> = (0..actors)
                .map(|index| ActorId::from_bytes([index + 1; 16]))
                .collect();
            let mut graph = ChangeGraph::default();
            let mut next_sequence = vec![1u64; actors as usize];
            let mut last: Vec<Option<ChangeId>> = vec![None; actors as usize];
            let mut heads: Vec<ChangeId> = Vec::new();
            super::version_vector::reset_node_allocations();
            for step in 0..changes {
                let slot = (step % u64::from(actors)) as usize;
                let mut deps: Vec<ChangeId> = if merge_all_heads {
                    heads.clone()
                } else {
                    last.iter().flatten().copied().collect()
                };
                if let Some(own) = last[slot] {
                    deps.push(own);
                }
                deps.sort();
                deps.dedup();
                let record =
                    record_with_nonce(actor_ids[slot], next_sequence[slot], deps, step as u8);
                let id = record.id();
                graph.ingest_validated_record(record, &config).unwrap();
                next_sequence[slot] += 1;
                last[slot] = Some(id);
                if merge_all_heads {
                    heads = vec![id];
                }
            }
            (super::version_vector::node_allocations(), changes as usize)
        };
        let (linear_nodes, linear_changes) = run(1, 200, false);
        let (robin_nodes, robin_changes) = run(40, 200, false);
        let (fan_in_nodes, fan_in_changes) = run(8, 200, true);
        println!(
            "version vector nodes: linear {linear_nodes}/{linear_changes}, \
             round-robin-40 {robin_nodes}/{robin_changes}, fan-in-8 {fan_in_nodes}/{fan_in_changes}"
        );
        assert_eq!(
            linear_nodes, linear_changes,
            "one leaf per change on a single actor"
        );
        assert!(
            robin_nodes <= 4 * robin_changes,
            "round-robin-40: {robin_nodes} nodes"
        );
        assert!(
            fan_in_nodes <= 2 * fan_in_changes,
            "fan-in-8: {fan_in_nodes} nodes"
        );
    }
}

/// RM4.6 P2: the causal depth that orders a batch build of the placement reducer.
#[cfg(test)]
mod causal_depth_tests {
    use super::*;

    fn record(actor: u8, sequence: u64, dependencies: Vec<ChangeId>, nonce: u8) -> ChangeRecord {
        ValidatedChange::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: ActorId::from_bytes([actor; 16]),
                actor_sequence: sequence,
                dependencies,
                transaction_id: TransactionId::from_bytes([nonce; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn causal_depth_grows_strictly_along_causality() {
        // A diamond over three actors and a long tail: every change is deeper than every change it
        // depends on, concurrent changes may share a depth, and unknown identities have none.
        let config = RuntimeConfig::default();
        let mut graph = ChangeGraph::default();
        let root = record(1, 1, vec![], 1);
        let left = record(2, 1, vec![root.id()], 2);
        let right = record(3, 1, vec![root.id()], 3);
        let join = record(1, 2, vec![root.id(), left.id(), right.id()], 4);
        let tail = record(2, 2, vec![left.id(), join.id()], 5);
        let ids = [root.id(), left.id(), right.id(), join.id(), tail.id()];
        for change in [root, left, right, join, tail] {
            graph.ingest_validated_record(change, &config).unwrap();
        }
        let depth = |index: usize| graph.causal_depth(ids[index]).expect("an accepted change");
        assert_eq!(depth(0), 1);
        assert_eq!(depth(1), 2);
        assert_eq!(depth(2), 2);
        assert_eq!(depth(3), 3);
        assert_eq!(depth(4), 4);
        for (later, earlier) in [(1, 0), (2, 0), (3, 1), (3, 2), (4, 1), (4, 3)] {
            assert!(graph.happens_before(ids[earlier], ids[later]));
            assert!(depth(later) > depth(earlier));
        }
        assert_eq!(graph.causal_depth(ChangeId::from_bytes([0xee; 32])), None);
        // The compacted prefix keeps its depths: they come from the same exact dependency sets.
        let mut compacted = graph.clone();
        compacted.compact_accepted_history();
        for (index, id) in ids.iter().enumerate() {
            assert_eq!(compacted.causal_depth(*id), Some(depth(index)));
        }
    }
}

#[cfg(test)]
mod review_rm42 {
    use super::*;
    use std::collections::BTreeSet;

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn record(
        actor_id: ActorId,
        sequence: u64,
        dependencies: Vec<ChangeId>,
        nonce: u8,
    ) -> ChangeRecord {
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id,
                actor_sequence: sequence,
                dependencies,
                transaction_id: TransactionId::from_bytes([nonce; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap()
    }

    fn lookups() -> usize {
        DEPENDENCY_LOOKUPS.with(|lookups| lookups.get())
    }

    /// Failure detected (RM4.2 item 9): a dependency set or record read through a public
    /// storage accessor is not counted, so a breadth-first fallback that reads storage
    /// through `record` or `accepted` passes the no-traversal test. Fails if either
    /// accessor stops incrementing the counter.
    #[test]
    fn storage_reads_are_counted_at_every_accessor() {
        let config = RuntimeConfig::default();
        let a = record(actor(1), 1, vec![], 1);
        let b = record(actor(2), 1, vec![a.id()], 2);
        let (a_id, b_id) = (a.id(), b.id());
        let mut graph = ChangeGraph::default();
        graph.ingest_validated_record(a, &config).unwrap();
        graph.ingest_validated_record(b, &config).unwrap();

        DEPENDENCY_LOOKUPS.with(|lookups| lookups.set(0));
        assert_eq!(graph.direct_dependencies(b_id).count(), 1);
        assert_eq!(lookups(), 1, "direct_dependencies must count one read");
        assert!(graph.record(&a_id).is_some());
        assert_eq!(lookups(), 2, "record must count one read");
        assert_eq!(graph.accepted().len(), 2);
        assert_eq!(lookups(), 3, "accepted must count one read");
    }

    /// Failure detected (RM4.2 item 10): a compacted dependency set for a later change of an
    /// actor that omits the change at the actor's previous sequence is not a chain, and the
    /// constructor accepted it, so the happens-before vectors answered from a history that is
    /// not that actor's stream. Fails if the constructor accepts such a set.
    #[test]
    fn constructor_rejects_compacted_set_without_predecessor_edge() {
        let a = actor(3);
        let b = actor(4);
        let a1 = record(a, 1, vec![], 3).id();
        let a2_record = record(a, 2, vec![a1], 4);
        let a2 = a2_record.id();
        let b1 = record(b, 1, vec![], 5).id();
        let clock: BTreeMap<(ActorId, u64), ChangeId> = [((a, 1), a1), ((a, 2), a2), ((b, 1), b1)]
            .into_iter()
            .collect();
        // The compacted set for a2 omits a1: the record body has the edge, the set does not.
        let deps: BTreeMap<ChangeId, BTreeSet<ChangeId>> = [
            (a1, BTreeSet::new()),
            (a2, BTreeSet::new()),
            (b1, BTreeSet::new()),
        ]
        .into_iter()
        .collect();
        let version = Version {
            actor_max: [(a, 2), (b, 1)].into_iter().collect(),
            heads: [a2, b1].into_iter().collect(),
        };
        let result = ChangeGraph::from_snapshot_coverage_with_dependencies(
            version,
            clock,
            deps,
            std::iter::empty(),
        );
        assert!(
            result.is_err(),
            "a compacted set without the same-actor predecessor edge must be rejected"
        );
    }
}

#[cfg(test)]
mod component_operation_tests {
    //! Operations 129 and 130 (ADR-0022 decisions 1 to 3, rules I1, I3, P3, and the mark-value
    //! grammar). Each refusal names the rule it enforces.
    use super::*;
    use collab_types::{ActorId, TextId};
    use collab_types::{
        ComponentCreate, ComponentReference, ComponentSetField, PinnedDefinitionKey,
    };

    fn key_cbor(type_id: &str, version: i128, hash: Vec<u8>) -> CborValue {
        CborValue::Array(vec![
            CborValue::Text(type_id.into()),
            CborValue::Int(version),
            CborValue::Bytes(hash),
        ])
    }

    fn create_cbor(elements: Vec<CborValue>) -> CborValue {
        CborValue::Array(vec![CborValue::Int(129), CborValue::Array(elements)])
    }

    fn set_field_cbor(
        component: Vec<u8>,
        field: &str,
        key: CborValue,
        value: CborValue,
    ) -> CborValue {
        CborValue::Array(vec![
            CborValue::Int(130),
            CborValue::Array(vec![
                CborValue::Bytes(component),
                CborValue::Text(field.into()),
                key,
                value,
            ]),
        ])
    }

    #[test]
    fn component_create_round_trips_with_tag_129() {
        let operation = Operation::ComponentCreate(ComponentCreate {
            definition: PinnedDefinitionKey {
                type_id: "com.example.card".into(),
                schema_version: 1,
                definition_hash: [7; 32],
            },
            initial_fields: BTreeMap::from([(
                "title".to_owned(),
                CanonicalValue::Text("Hello".into()),
            )]),
            references: BTreeMap::from([(
                "source".to_owned(),
                ComponentReference {
                    target_scope: ScopeId::from_bytes([3; 16]),
                    target_component: ComponentId::from_bytes([4; 16]),
                },
            )]),
        });
        assert_eq!(operation.opcode(), 129);
        let cbor = operation_to_cbor(&operation).unwrap();
        assert_eq!(operation_from_cbor(cbor).unwrap(), operation);
    }

    #[test]
    fn component_create_refuses_identity_and_adoption_elements() {
        // The payload is exactly [pinned-key, initial-fields, references] (ADR-0022 decision 2).
        // A 129 never carries an identity (rule I1) or an owned-resources element that would
        // adopt a TextId (rule I3).
        let key = key_cbor("com.example.card", 1, vec![7; 32]);
        let fields = CborValue::Map(Vec::new());
        let references = CborValue::Map(Vec::new());
        assert!(operation_from_cbor(create_cbor(vec![
            key.clone(),
            fields.clone(),
            references.clone(),
        ]))
        .is_ok());
        assert!(operation_from_cbor(create_cbor(vec![
            key.clone(),
            fields.clone(),
            references.clone(),
            CborValue::Map(Vec::new()),
        ]))
        .is_err());
        assert!(operation_from_cbor(create_cbor(vec![key.clone(), fields.clone()])).is_err());
        assert!(operation_from_cbor(create_cbor(vec![
            CborValue::Bytes(vec![9; 16]),
            fields,
            references,
        ]))
        .is_err());
    }

    #[test]
    fn component_create_pinned_key_grammar() {
        let fields = CborValue::Map(Vec::new());
        let references = CborValue::Map(Vec::new());
        let bad_keys = [
            key_cbor("com.example.card", 1, vec![7; 31]),
            key_cbor("com.example.card", 1, vec![7; 33]),
            key_cbor("", 1, vec![7; 32]),
            key_cbor("com.example.card", 0, vec![7; 32]),
            key_cbor("com.example.card", 4_294_967_296, vec![7; 32]),
            CborValue::Array(vec![
                CborValue::Text("com.example.card".into()),
                CborValue::Int(1),
            ]),
        ];
        for key in bad_keys {
            assert!(
                operation_from_cbor(create_cbor(vec![key, fields.clone(), references.clone()]))
                    .is_err(),
                "the pinned key grammar refuses a malformed key"
            );
        }
    }

    #[test]
    fn component_set_field_round_trips_and_follows_the_mark_value_grammar() {
        let component = vec![1; 16];
        let clear = set_field_cbor(
            component.clone(),
            "title",
            CborValue::Null,
            CborValue::Array(vec![CborValue::Int(0)]),
        );
        let decoded = operation_from_cbor(clear).unwrap();
        assert_eq!(
            decoded,
            Operation::ComponentSetField(ComponentSetField {
                component_id: ComponentId::from_bytes([1; 16]),
                field: "title".into(),
                key: None,
                value: MarkValue::Clear,
            })
        );
        let expected_bytes = encode(&set_field_cbor(
            component.clone(),
            "title",
            CborValue::Null,
            CborValue::Array(vec![CborValue::Int(0)]),
        ))
        .unwrap();
        assert_eq!(
            encode(&operation_to_cbor(&decoded).unwrap()).unwrap(),
            expected_bytes
        );

        let keyed = set_field_cbor(
            component.clone(),
            "cells",
            CborValue::Text("row-1".into()),
            CborValue::Array(vec![CborValue::Int(1), CborValue::Text("x".into())]),
        );
        assert!(operation_from_cbor(keyed).is_ok());

        for value in [
            CborValue::Array(vec![CborValue::Int(2)]),
            CborValue::Array(vec![CborValue::Int(1)]),
            CborValue::Array(vec![CborValue::Int(0), CborValue::Int(1)]),
            CborValue::Null,
        ] {
            assert!(
                operation_from_cbor(set_field_cbor(
                    component.clone(),
                    "title",
                    CborValue::Null,
                    value
                ))
                .is_err(),
                "a malformed mark-value is refused"
            );
        }
    }

    fn hex16(text: &str) -> [u8; 16] {
        let mut bytes = [0u8; 16];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap();
        }
        bytes
    }

    #[test]
    fn derived_identities_match_adr_preimages() {
        // ADR-0022 decision 2.1. The literals were computed by an independent SHA-256 over the
        // preimages `domain || 0x00 || canonical CBOR`, outside this crate.
        let creating = OperationId {
            actor_id: ActorId::from_bytes([1; 16]),
            actor_sequence: 1,
            operation_index: 0,
        };
        assert_eq!(
            component_id_for_create(creating).unwrap(),
            ComponentId::from_bytes(hex16("96bb0a3914b832a50ad01c46452eff19"))
        );
        assert_eq!(
            owned_text_id_for_create(creating, "body").unwrap(),
            TextId::from_bytes(hex16("e14ef98ff9ed917f5e47b522f70543d6"))
        );
        let later = OperationId {
            actor_id: ActorId::from_bytes([2; 16]),
            actor_sequence: 7,
            operation_index: 300,
        };
        assert_eq!(
            component_id_for_create(later).unwrap(),
            ComponentId::from_bytes(hex16("0eab093b92a641804e78e7e4736dcf56"))
        );
        // The field name is part of the owned TextId preimage, so two fields never share one.
        assert_ne!(
            owned_text_id_for_create(creating, "body").unwrap(),
            owned_text_id_for_create(creating, "notes").unwrap()
        );
    }

    #[test]
    fn root_text_id_derivation_uses_its_own_domain_and_the_operation_id() {
        // ADR-0022 decision 2.3 (RT1). The literals were computed by an independent SHA-256 over
        // the preimage `collab-runtime/root-text-id/v1 || 0x00 || canonical CBOR of the
        // OperationId`, outside this crate.
        let creating = OperationId {
            actor_id: ActorId::from_bytes([1; 16]),
            actor_sequence: 1,
            operation_index: 0,
        };
        assert_eq!(
            root_text_id_for_create(creating).unwrap(),
            TextId::from_bytes(hex16("3e764ff095c7896bc3993eb0e8611354"))
        );
        let later = OperationId {
            actor_id: ActorId::from_bytes([2; 16]),
            actor_sequence: 7,
            operation_index: 300,
        };
        assert_eq!(
            root_text_id_for_create(later).unwrap(),
            TextId::from_bytes(hex16("8e7388453849af387b70ec765cec9fed"))
        );
        // The domain is its own: the same OperationId derives a different identity in every other
        // domain, so a root text never collides with an owned text, a component, or a comment.
        let root = root_text_id_for_create(creating).unwrap();
        assert_ne!(
            root.as_bytes(),
            component_id_for_create(creating).unwrap().as_bytes()
        );
        assert_ne!(
            root.as_bytes(),
            comment_id_for_create(creating).unwrap().as_bytes()
        );
        assert_ne!(
            root,
            owned_text_id_for_create(creating, "body").unwrap(),
            "an owned text is derived in another domain"
        );
        // The OperationId is the whole preimage: two operations never derive one identity.
        assert_ne!(
            root_text_id_for_create(creating).unwrap(),
            root_text_id_for_create(later).unwrap()
        );
    }

    fn root_text_body(operations: Vec<Operation>) -> Result<ChangeBody> {
        ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: ActorId::from_bytes([1; 16]),
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::default(),
            metadata: ChangeMetadata::default(),
            operations,
        })
    }

    /// The payload of the first operation of the change that `value` encodes, for a forgery that
    /// replaces it.
    fn first_operation_mut(value: &mut CborValue) -> &mut Vec<CborValue> {
        let CborValue::Array(items) = value else {
            panic!("a change body is an array")
        };
        let CborValue::Array(operations) = &mut items[8] else {
            panic!("the operations are the ninth element")
        };
        let CborValue::Array(operation) = &mut operations[0] else {
            panic!("an operation is an array")
        };
        operation
    }

    #[test]
    fn root_text_create_encodes_as_36_with_an_empty_payload() {
        // ADR-0022 decision 2.3: root-text-create = [36, []]. The operation carries no identity.
        let body =
            root_text_body(vec![Operation::RootTextCreate, Operation::MergeBarrier]).unwrap();
        let bytes = body.canonical_bytes().unwrap();
        let decoded = ChangeBody::decode_canonical(&bytes).unwrap();
        assert_eq!(decoded, body);
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
        assert_eq!(decoded.operations()[0], Operation::RootTextCreate);
        assert_eq!(decoded.operations()[0].opcode(), 36);
        // 0x82 (array of two) 0x18 0x24 (36) 0x80 (empty array).
        let operation = encode(&CborValue::Array(vec![
            CborValue::Int(36),
            CborValue::Array(Vec::new()),
        ]))
        .unwrap();
        assert_eq!(operation, vec![0x82, 0x18, 0x24, 0x80]);
        assert!(bytes
            .windows(4)
            .any(|window| window == operation.as_slice()));
        // The operation index is part of the identity that the operation derives.
        assert_eq!(
            decoded.operation_id(0).unwrap(),
            OperationId {
                actor_id: ActorId::from_bytes([1; 16]),
                actor_sequence: 1,
                operation_index: 0,
            }
        );
    }

    #[test]
    fn root_text_create_with_a_payload_is_refused() {
        // The payload is the empty array and nothing else: a payload with an element, null (the
        // merge-barrier form), a map, and a bare integer are all refused at decode.
        let valid = root_text_body(vec![Operation::RootTextCreate]).unwrap();
        let canonical = collab_codec::decode_canonical(&valid.canonical_bytes().unwrap()).unwrap();
        for forged in [
            CborValue::Array(vec![CborValue::Int(1)]),
            CborValue::Null,
            CborValue::Map(Vec::new()),
            CborValue::Int(0),
        ] {
            let mut value = canonical.clone();
            first_operation_mut(&mut value)[1] = forged.clone();
            assert!(
                ChangeBody::decode_canonical(&encode(&value).unwrap()).is_err(),
                "payload {forged:?} is refused"
            );
        }
        // The operation itself is accepted as written.
        assert!(ChangeBody::decode_canonical(&encode(&canonical).unwrap()).is_ok());
    }

    fn sample_comment_create() -> collab_types::CommentCreate {
        let anchor =
            |left: collab_types::AtomRef, right: collab_types::AtomRef| collab_types::TextAnchor {
                text_id: TextId::from_bytes([5; 16]),
                left,
                right,
                association: collab_types::AnchorAssociation::BeforeConcurrent,
            };
        collab_types::CommentCreate {
            anchor: collab_types::TextRange {
                start: anchor(collab_types::AtomRef::Start, collab_types::AtomRef::End),
                end: anchor(collab_types::AtomRef::Start, collab_types::AtomRef::End),
            },
            status: CommentStatus::Open,
            message: CommentMessage {
                author: MetadataValue::Text("ana".into()),
                body: "look".into(),
            },
            quoted_context: Some("quoted".into()),
            created_by: MetadataValue::Text("ana".into()),
        }
    }

    #[test]
    fn comment_id_is_the_pinned_derivation() {
        // ADR-0022 decision 2.1. The literals were computed by an independent SHA-256 over
        // `"collab-runtime/comment-id/v1" || 0x00 || canonical CBOR of the OperationId` (Python
        // hashlib), outside this crate.
        let creating = OperationId {
            actor_id: ActorId::from_bytes([1; 16]),
            actor_sequence: 1,
            operation_index: 0,
        };
        assert_eq!(
            comment_id_for_create(creating).unwrap(),
            CommentId::from_bytes(hex16("aced4c261a47f7030d0def59088197e3"))
        );
        let later = OperationId {
            actor_id: ActorId::from_bytes([2; 16]),
            actor_sequence: 7,
            operation_index: 300,
        };
        assert_eq!(
            comment_id_for_create(later).unwrap(),
            CommentId::from_bytes(hex16("ec847a271e4e90ad23095e8dd9074aa1"))
        );
    }

    #[test]
    fn comment_id_derivation_is_domain_separated() {
        let creating = OperationId {
            actor_id: ActorId::from_bytes([1; 16]),
            actor_sequence: 1,
            operation_index: 0,
        };
        assert_ne!(
            comment_id_for_create(creating).unwrap().as_bytes(),
            component_id_for_create(creating).unwrap().as_bytes(),
            "the same OperationId gives a different CommentId and ComponentId"
        );
        let next = OperationId {
            operation_index: 1,
            ..creating
        };
        assert_ne!(
            comment_id_for_create(creating).unwrap(),
            comment_id_for_create(next).unwrap()
        );
    }

    #[test]
    fn comment_create_payload_has_no_identity() {
        // ADR-0022 rule I1: the 80 payload is [anchor, status, message, quoted-context,
        // created-by]. The retired six-element payload with a leading comment-id is a shape error.
        let operation = Operation::CommentCreate(sample_comment_create());
        assert_eq!(operation.opcode(), 80);
        let cbor = operation_to_cbor(&operation).unwrap();
        let CborValue::Array(parts) = &cbor else {
            panic!("an operation is an array")
        };
        let CborValue::Array(payload) = &parts[1] else {
            panic!("the payload is an array")
        };
        assert_eq!(payload.len(), 5);
        assert_eq!(operation_from_cbor(cbor.clone()).unwrap(), operation);
        let mut with_identity = payload.clone();
        with_identity.insert(0, CborValue::Bytes(vec![9; 16]));
        assert!(operation_from_cbor(CborValue::Array(vec![
            CborValue::Int(80),
            CborValue::Array(with_identity)
        ]))
        .is_err());
        let mut short = payload.clone();
        short.pop();
        assert!(operation_from_cbor(CborValue::Array(vec![
            CborValue::Int(80),
            CborValue::Array(short)
        ]))
        .is_err());
    }

    #[test]
    fn comment_create_carries_exactly_one_message() {
        // ADR-0024 decision 5, rule K1: the third payload element is one comment-message
        // [metadata-value, body], not a list of messages.
        let operation = Operation::CommentCreate(sample_comment_create());
        let cbor = operation_to_cbor(&operation).unwrap();
        let CborValue::Array(parts) = &cbor else {
            panic!("an operation is an array")
        };
        let CborValue::Array(payload) = &parts[1] else {
            panic!("the payload is an array")
        };
        assert_eq!(
            payload[2],
            CborValue::Array(vec![
                CborValue::Text("ana".into()),
                CborValue::Text("look".into())
            ])
        );
        // The retired list form, with one message or with two, is refused.
        for retired in [
            vec![payload[2].clone()],
            vec![payload[2].clone(), payload[2].clone()],
        ] {
            let mut list_form = payload.clone();
            list_form[2] = CborValue::Array(retired);
            assert!(operation_from_cbor(CborValue::Array(vec![
                CborValue::Int(80),
                CborValue::Array(list_form)
            ]))
            .is_err());
        }
        // An empty body is an invalid range.
        let mut empty_body = payload.clone();
        empty_body[2] = CborValue::Array(vec![
            CborValue::Text("ana".into()),
            CborValue::Text(String::new()),
        ]);
        assert_eq!(
            operation_from_cbor(CborValue::Array(vec![
                CborValue::Int(80),
                CborValue::Array(empty_body)
            ])),
            Err(CollabError::InvalidRange)
        );
    }

    #[test]
    fn comment_reply_and_status_operations_round_trip() {
        // ADR-0024 decision 5: [81, [comment-id, comment-message]] and [82, [comment-id, status]].
        let comment_id = collab_types::CommentId::from_bytes([7; 16]);
        let reply = Operation::CommentAppendMessage(collab_types::CommentAppendMessage {
            comment_id,
            message: CommentMessage {
                author: MetadataValue::Text("ana".into()),
                body: "reply".into(),
            },
        });
        assert_eq!(reply.opcode(), 81);
        let reply_cbor = operation_to_cbor(&reply).unwrap();
        // The comparison is of canonical bytes: `BytesInline` and `Bytes` are two in-memory forms
        // of the same CBOR byte string.
        assert_eq!(
            encode(&reply_cbor).unwrap(),
            encode(&CborValue::Array(vec![
                CborValue::Int(81),
                CborValue::Array(vec![
                    CborValue::Bytes(vec![7; 16]),
                    CborValue::Array(vec![
                        CborValue::Text("ana".into()),
                        CborValue::Text("reply".into())
                    ]),
                ]),
            ]))
            .unwrap()
        );
        assert_eq!(operation_from_cbor(reply_cbor).unwrap(), reply);

        let status = Operation::CommentSetStatus(collab_types::CommentSetStatus {
            comment_id,
            status: CommentStatus::Resolved,
        });
        assert_eq!(status.opcode(), 82);
        let status_cbor = operation_to_cbor(&status).unwrap();
        assert_eq!(
            encode(&status_cbor).unwrap(),
            encode(&CborValue::Array(vec![
                CborValue::Int(82),
                CborValue::Array(vec![CborValue::Bytes(vec![7; 16]), CborValue::Int(1)]),
            ]))
            .unwrap()
        );
        assert_eq!(operation_from_cbor(status_cbor).unwrap(), status);

        let refused = |tag: i128, payload: Vec<CborValue>| {
            operation_from_cbor(CborValue::Array(vec![
                CborValue::Int(tag),
                CborValue::Array(payload),
            ]))
        };
        let id = || CborValue::Bytes(vec![7; 16]);
        let message = |body: &str| {
            CborValue::Array(vec![
                CborValue::Text("ana".into()),
                CborValue::Text(body.into()),
            ])
        };
        // Wrong arity, a short identity, an empty body, and a status outside 0 and 1.
        assert!(refused(81, vec![id()]).is_err());
        assert!(refused(81, vec![id(), message("x"), CborValue::Null]).is_err());
        assert!(refused(81, vec![CborValue::Bytes(vec![7; 15]), message("x")]).is_err());
        assert_eq!(
            refused(81, vec![id(), message("")]),
            Err(CollabError::InvalidRange)
        );
        assert!(refused(82, vec![id()]).is_err());
        assert!(refused(82, vec![id(), CborValue::Int(2)]).is_err());
        assert!(refused(82, vec![id(), CborValue::Text("open".into())]).is_err());
    }

    #[test]
    fn operations_129_and_130_are_in_the_change_body_tag_set() {
        assert!(collab_types::CHANGE_BODY_OPERATION_TAGS.contains(&129));
        assert!(collab_types::CHANGE_BODY_OPERATION_TAGS.contains(&130));
    }

    #[test]
    fn wave3_m5b_decode_successor_id_map_enforces_ascending_non_overlapping_positive_spans() {
        let tid = TextId::from_bytes([0x11; 16]);
        let actor = ActorId::from_bytes([0x22; 16]);
        let op0 = OperationId::new(actor, 1, 0).unwrap();
        let op1 = OperationId::new(actor, 1, 1).unwrap();

        let make_map = |spans: Vec<SeedTextRunSpan>| {
            let mut seed_text_runs = BTreeMap::new();
            seed_text_runs.insert(tid, spans);
            SuccessorIdMap {
                components: BTreeMap::new(),
                texts: BTreeMap::new(),
                comments: BTreeMap::new(),
                seed_text_runs,
            }
        };

        // Valid contiguous ascending spans succeed.
        let valid = make_map(vec![
            SeedTextRunSpan {
                start_scalar: 0,
                scalar_len: 5,
                operation_id: op0,
            },
            SeedTextRunSpan {
                start_scalar: 5,
                scalar_len: 3,
                operation_id: op1,
            },
        ]);
        let valid_bytes = encode_successor_id_map(&valid).unwrap();
        assert_eq!(decode_successor_id_map(&valid_bytes).unwrap(), valid);

        // Zero scalar_len must be rejected.
        let zero_len = make_map(vec![SeedTextRunSpan {
            start_scalar: 0,
            scalar_len: 0,
            operation_id: op0,
        }]);
        let zero_bytes = encode_successor_id_map(&zero_len).unwrap();
        assert!(matches!(
            decode_successor_id_map(&zero_bytes),
            Err(CollabError::Structural(_))
        ));

        // Overlapping spans (start_scalar < prev_end) must be rejected.
        let overlapping = make_map(vec![
            SeedTextRunSpan {
                start_scalar: 0,
                scalar_len: 5,
                operation_id: op0,
            },
            SeedTextRunSpan {
                start_scalar: 4,
                scalar_len: 3,
                operation_id: op1,
            },
        ]);
        let overlap_bytes = encode_successor_id_map(&overlapping).unwrap();
        assert!(matches!(
            decode_successor_id_map(&overlap_bytes),
            Err(CollabError::Structural(_))
        ));

        // Out-of-order spans must be rejected.
        let unordered = make_map(vec![
            SeedTextRunSpan {
                start_scalar: 5,
                scalar_len: 2,
                operation_id: op0,
            },
            SeedTextRunSpan {
                start_scalar: 0,
                scalar_len: 3,
                operation_id: op1,
            },
        ]);
        let unordered_bytes = encode_successor_id_map(&unordered).unwrap();
        assert!(matches!(
            decode_successor_id_map(&unordered_bytes),
            Err(CollabError::Structural(_))
        ));
    }
}
