//! Clean-genesis successor seeding, refused-work re-application compiler, and plan executor
//! (`ADR-0026`, `RM10a`).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::sync::Arc;

use collab_codec::{encode, encoded_size};
use collab_history::{
    comment_id_for_create, component_id_for_create, decode_host_command, decode_text_anchor,
    encode_lineage_extension_with_checkpoint_restore, encode_text_anchor_v1,
    owned_text_id_for_create, root_text_id_for_create, ChangeBody, ChangeBodyInit, ChangeRecord,
    HostCommand, ReapplyBlockRef, ReapplyFieldKey, ReapplyIdRef, ReapplyPlacementTarget,
    ReapplyReference, ReapplySkipReason, ReapplySkippedItem, ReapplyStep, ReapplyTextPos,
    ReapplyTextSpan, SuccessorReapplyPlan, SUCCESSOR_REAPPLY_PLAN_VERSION,
};
use collab_snapshot::kernel::{
    ComponentDefinition, ComponentDefinitionKey, ComponentFieldKind, ComponentRegistry,
    GenericFieldState, ReferenceIntegrity, SLOT_FAMILY_PREFIX,
};
use collab_text::ProductionTextState;
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    ActorId, AnchorAssociation, AtomId, AtomRef, BlockRef, CanonicalValue, ChangeId,
    ChangeMetadata, CollabError, Command, CommentAppendMessage, CommentCreate, CommentId,
    CommentStatus, ComponentCreate, ComponentId, ComponentKernelError, ComponentLifecycleState,
    ComponentPlacementOp, ComponentReference, ComponentSetField, CreatedIdentity, DocumentId,
    KernelStateHash, MarkBoundaryMode, MarkValue, Operation, OperationId, PinnedDefinitionKey,
    PlacementAction, PlacementTarget, PredecessorLink, RegistryAppend, Result, RuntimeConfig,
    ScopeId, TextId, TextInsertInline, TextInsertRun, TextMarkSpan, TextRange, TransactionHandle,
    TransactionId, TransactionMetadata, MAX_CHANGE_BYTES_V1, MAX_INSERT_RUN_BYTES_V1,
    MAX_OPERATIONS_PER_CHANGE_V1,
};

use crate::budget::BudgetLimit;
use crate::causal::GraphCausalContext;
use crate::command::StagedCommitError;
use crate::{CommitResult, DeferredCommitResult, DocumentRuntime, Snapshot};

pub use collab_history::{
    derive_successor_seed_actor, CheckpointRestoreExtension, CHECKPOINT_RESTORE_EXTENSION_KIND,
};
pub use collab_types::{SeedTextRunSpan, SuccessorIdMap};

/// Alias matching `ADR-0026` / `RM10a` prose for each committed transaction of an applied plan.
pub type CommitOutcome = CommitResult;

const MAX_CREATE_INITIAL_FIELD_SOFT_BYTES: usize = 200 * 1024;
const MAX_PLAN_STEPS_PER_CHUNK: usize = 512;
const PLAN_STEP_SOFT_BYTES: usize = 450 * 1024;

/// Options controlling clean-genesis successor seeding (`ADR-0026`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SeedSuccessorOptions {
    /// When `false` (default), carries forward every custom (`op 131`) definition in the
    /// predecessor's effective registry in deterministic Tarjan SCC topological order.
    /// When `true`, prunes unreferenced custom definitions outside the transitive closure of
    /// seeded components' pinned hashes and carried `scope_policy` keys across
    /// `slot.allowed_definitions U slot.family.key_definition`, still ordered via Tarjan SCC.
    pub prune_unused_definitions: bool,
}

/// Output of `seed_successor` / `seed_successor_from_snapshot`.
#[derive(Debug, Clone)]
pub struct SeededSuccessor {
    pub predecessor: PredecessorLink,
    pub seed_actor_id: ActorId,
    pub seed_changes: Vec<ChangeRecord>,
    pub runtime: DocumentRuntime,
    pub id_map: SuccessorIdMap,
}

/// Deterministic packer turning an `Operation` stream into `ChangeRecord`s under `seed_actor_id`,
/// flushing whenever adding the next operation would exceed `512` operations or `524,288` bytes.
struct SeedPacker {
    document_id: DocumentId,
    scope_id: ScopeId,
    seed_actor_id: ActorId,
    predecessor: PredecessorLink,
    checkpoint_restore: Option<CheckpointRestoreExtension>,
    next_sequence: u64,
    last_change_id: Option<ChangeId>,
    pending_ops: Vec<Operation>,
    pending_approx_bytes: usize,
    changes: Vec<ChangeRecord>,
}

impl SeedPacker {
    fn new(
        document_id: DocumentId,
        scope_id: ScopeId,
        seed_actor_id: ActorId,
        predecessor: PredecessorLink,
        checkpoint_restore: Option<CheckpointRestoreExtension>,
    ) -> Self {
        Self {
            document_id,
            scope_id,
            seed_actor_id,
            predecessor,
            checkpoint_restore,
            next_sequence: 1,
            last_change_id: None,
            pending_ops: Vec::new(),
            pending_approx_bytes: 0,
            changes: Vec::new(),
        }
    }

    fn metadata_for(&self, sequence: u64) -> ChangeMetadata {
        if sequence == 1 {
            let intent_label = if self.checkpoint_restore.is_some() {
                "seed-from-checkpoint-restore"
            } else {
                "seed-from-sealed-predecessor"
            };
            ChangeMetadata {
                origin: Some("successor-seed".into()),
                intent_label: Some(intent_label.into()),
                extension: Some(encode_lineage_extension_with_checkpoint_restore(
                    &self.predecessor,
                    self.checkpoint_restore.as_ref(),
                )),
                ..ChangeMetadata::default()
            }
        } else {
            ChangeMetadata {
                origin: Some("successor-seed".into()),
                ..ChangeMetadata::default()
            }
        }
    }

    fn build_candidate(&self, ops: Vec<Operation>) -> Result<ChangeRecord> {
        let sequence = self.next_sequence;
        let dependencies = self.last_change_id.into_iter().collect();
        let transaction_id = crate::materialize::transaction_id_for(self.seed_actor_id, sequence);
        let body = ChangeBody::new(ChangeBodyInit {
            document_id: self.document_id,
            scope_id: self.scope_id,
            actor_id: self.seed_actor_id,
            actor_sequence: sequence,
            dependencies,
            transaction_id,
            metadata: self.metadata_for(sequence),
            operations: ops,
        })?;
        ChangeRecord::from_body(body)
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending_ops.is_empty() {
            return Ok(());
        }
        let ops = std::mem::take(&mut self.pending_ops);
        self.pending_approx_bytes = 0;
        let record = self.build_candidate(ops)?;
        if record.canonical_bytes().len() > MAX_CHANGE_BYTES_V1 {
            return Err(CollabError::Structural(
                "single seed operation exceeded MAX_CHANGE_BYTES_V1".into(),
            ));
        }
        self.last_change_id = Some(record.id());
        self.next_sequence += 1;
        self.changes.push(record);
        Ok(())
    }

    fn push(&mut self, op: Operation) -> Result<OperationId> {
        let op_est = estimate_op_bytes(&op);
        if !self.pending_ops.is_empty()
            && (self.pending_ops.len() >= MAX_OPERATIONS_PER_CHANGE_V1
                || self.pending_approx_bytes + op_est + 2048 > MAX_CHANGE_BYTES_V1)
        {
            self.flush()?;
        }
        if !self.pending_ops.is_empty() && self.pending_approx_bytes + op_est > 480 * 1024 {
            let mut probe = self.pending_ops.clone();
            probe.push(op.clone());
            if self.build_candidate(probe).map_or(true, |rec| {
                rec.canonical_bytes().len() > MAX_CHANGE_BYTES_V1
            }) {
                self.flush()?;
            }
        }
        let index = u32::try_from(self.pending_ops.len())
            .map_err(|_| CollabError::InvalidOperationIndex)?;
        let op_id = OperationId::new(self.seed_actor_id, self.next_sequence, index)?;
        self.pending_approx_bytes += op_est;
        self.pending_ops.push(op);
        Ok(op_id)
    }

    fn finish(mut self) -> Result<Vec<ChangeRecord>> {
        if self.changes.is_empty() && self.pending_ops.is_empty() {
            self.push(Operation::MergeBarrier)?;
        }
        self.flush()?;
        Ok(self.changes)
    }
}

fn estimate_op_bytes(op: &Operation) -> usize {
    match op {
        Operation::MergeBarrier | Operation::RootTextCreate => 8,
        Operation::TextInsertRun(r) => r.utf8.len() + 96,
        Operation::TextInsertInline(i) => estimate_canonical_value_bytes(&i.value) + 96,
        Operation::TextDeleteAtoms(d) => d.intervals.len() * 48 + 48,
        Operation::TextMarkSpan(m) => {
            m.key.len()
                + match &m.value {
                    MarkValue::Clear => 4,
                    MarkValue::Set(v) => estimate_canonical_value_bytes(v),
                }
                + 160
        }
        Operation::CommentCreate(c) => {
            c.message.body.len() + c.quoted_context.as_ref().map_or(0, String::len) + 256
        }
        Operation::CommentAppendMessage(c) => c.message.body.len() + 96,
        Operation::CommentSetStatus(_) => 48,
        Operation::ComponentPlacement(_) => 128,
        Operation::ComponentCreate(c) => {
            let fields_bytes: usize = c
                .initial_fields
                .iter()
                .map(|(k, v)| k.len() + estimate_canonical_value_bytes(v) + 8)
                .sum();
            fields_bytes + c.references.len() * 64 + 128
        }
        Operation::ComponentSetField(s) => {
            s.field.len()
                + s.key.as_ref().map_or(0, String::len)
                + match &s.value {
                    MarkValue::Clear => 4,
                    MarkValue::Set(v) => estimate_canonical_value_bytes(v),
                }
                + 64
        }
        Operation::RegistryAppend(r) => {
            r.definitions
                .iter()
                .map(estimate_canonical_value_bytes)
                .sum::<usize>()
                + 32
        }
        Operation::ScopePolicySet(policy) => collab_history::scope_policy_v1_to_cbor(policy)
            .and_then(|cbor| collab_codec::encode(&cbor).map_err(CollabError::from))
            .map_or(256, |bytes| bytes.len() + 32),
    }
}

fn estimate_canonical_value_bytes(v: &CanonicalValue) -> usize {
    match v {
        CanonicalValue::Null | CanonicalValue::Bool(_) => 2,
        CanonicalValue::Int(_) => 9,
        CanonicalValue::Bytes(b) => b.len() + 9,
        CanonicalValue::Text(s) => s.len() + 9,
        CanonicalValue::Array(items) => {
            9 + items
                .iter()
                .map(estimate_canonical_value_bytes)
                .sum::<usize>()
        }
        CanonicalValue::Map(entries) => {
            9 + entries
                .iter()
                .map(|(k, val)| {
                    estimate_canonical_value_bytes(k) + estimate_canonical_value_bytes(val)
                })
                .sum::<usize>()
        }
    }
}

/// Collects every component reachable from `PlacementTarget::ScopeRoot` (`Attached`), plus
/// transitively every `StrongLocal` target (`Detached` or `Tombstoned`) referenced by a seeded
/// component, topologically sorted so reference targets precede their referrers.
fn collect_seeded_components_topological(runtime: &DocumentRuntime) -> Result<Vec<ComponentId>> {
    let kernel = &runtime.component_kernel;
    let registry = kernel.registry();
    let mut seeded = BTreeSet::new();
    let mut queue = VecDeque::new();

    if let Some(root_children) = kernel.placement_children(&PlacementTarget::ScopeRoot) {
        for &child in root_children {
            if seeded.insert(child) {
                queue.push_back(child);
            }
        }
    }

    while let Some(comp_id) = queue.pop_front() {
        for slot_target in kernel.placement_slots_of(comp_id).unwrap_or_default() {
            if let Some(children) = kernel.placement_children(&slot_target) {
                for &child in children {
                    if seeded.insert(child) {
                        queue.push_back(child);
                    }
                }
            }
        }
        let Some(comp) = kernel.generic_component(comp_id) else {
            continue;
        };
        let Some(def) = registry.definition_by_hash(&comp.definition_hash()) else {
            continue;
        };
        for (field_name, reference) in comp.references() {
            if let Some(spec) = def.fields().get(field_name) {
                if matches!(
                    spec.kind,
                    ComponentFieldKind::Reference {
                        integrity: ReferenceIntegrity::StrongLocal,
                        ..
                    }
                ) && kernel
                    .generic_component(reference.target_component)
                    .is_some()
                    && seeded.insert(reference.target_component)
                {
                    queue.push_back(reference.target_component);
                }
            }
        }
    }

    // Topological sort (target before referrer) over `seeded`, breaking ties by `ComponentId` asc.
    topological_sort_components(runtime, &seeded)
}

fn topological_sort_components(
    runtime: &DocumentRuntime,
    components: &BTreeSet<ComponentId>,
) -> Result<Vec<ComponentId>> {
    let kernel = &runtime.component_kernel;
    let registry = kernel.registry();
    let mut indegree: BTreeMap<ComponentId, usize> =
        components.iter().map(|&id| (id, 0usize)).collect();
    let mut dependents: BTreeMap<ComponentId, Vec<ComponentId>> = BTreeMap::new();

    for &comp_id in components {
        let Some(comp) = kernel.generic_component(comp_id) else {
            continue;
        };
        let Some(def) = registry.definition_by_hash(&comp.definition_hash()) else {
            continue;
        };
        let mut seen_targets = BTreeSet::new();
        for (field_name, reference) in comp.references() {
            let target = reference.target_component;
            if target == comp_id || !components.contains(&target) {
                continue;
            }
            let is_strong = def.fields().get(field_name).is_some_and(|spec| {
                matches!(
                    spec.kind,
                    ComponentFieldKind::Reference {
                        integrity: ReferenceIntegrity::StrongLocal,
                        ..
                    }
                )
            });
            // Order StrongLocal strictly; also order SoftLoadable when acyclic (creation order
            // guarantees no two distinct components were created in mutual reference).
            if (is_strong || components.contains(&target)) && seen_targets.insert(target) {
                *indegree.get_mut(&comp_id).unwrap() += 1;
                dependents.entry(target).or_default().push(comp_id);
            }
        }
    }

    let mut ready: BTreeSet<ComponentId> = indegree
        .iter()
        .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
        .collect();
    let mut ordered = Vec::with_capacity(components.len());
    while let Some(next) = ready.pop_first() {
        ordered.push(next);
        if let Some(deps) = dependents.get(&next) {
            for &dep in deps {
                let deg = indegree.get_mut(&dep).unwrap();
                *deg -= 1;
                if *deg == 0 {
                    ready.insert(dep);
                }
            }
        }
    }
    // Fallback if two SoftLoadable components ever formed a synthetic cycle: append remaining in ID order.
    if ordered.len() < components.len() {
        for &id in components {
            if !ordered.contains(&id) {
                ordered.push(id);
            }
        }
    }
    Ok(ordered)
}

/// Computes the deterministic Tarjan SCC + topological emission order for `selected_hashes`
/// drawn from `registry`.
///
/// Dependencies follow `kernel.rs`'s `RegistryAppend` admission rule (`slot.allowed_definitions`
/// union `slot.family.key_definition`): if definition `U` references custom key `K` (not already
/// visible in `already_present_keys` and not `U`'s own key), then every selected definition `V`
/// defining `K` must be admitted before `U` (or in the same `RegistryAppend` SCC when mutually
/// recursive). Acyclic singletons remain 1-manifest-per-op (preserving multi-chunk splitting for
/// large manifest suites), while mutually recursive custom containers are emitted atomically in a
/// single `RegistryAppend` sorted by `definition_hash` ascending. Kahn's topological sort breaks
/// ties across ready SCCs by minimum member `definition_hash` ascending.
fn order_custom_definitions_tarjan_scc(
    registry: &ComponentRegistry,
    already_present_keys: &BTreeSet<ComponentDefinitionKey>,
    selected_hashes: &BTreeSet<[u8; 32]>,
) -> Result<Vec<Vec<CanonicalValue>>> {
    let nodes: Vec<&ComponentDefinition> = selected_hashes
        .iter()
        .filter_map(|hash| registry.definition_by_hash(hash))
        .collect();
    let n = nodes.len();
    if n == 0 {
        return Ok(Vec::new());
    }

    let mut by_key: BTreeMap<&ComponentDefinitionKey, Vec<usize>> = BTreeMap::new();
    for (idx, def) in nodes.iter().enumerate() {
        by_key.entry(def.key()).or_default().push(idx);
    }

    // `deps[u]` lists all prerequisites `v` that must be admitted before or with `u`.
    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u, def) in nodes.iter().enumerate() {
        let mut prereqs = BTreeSet::new();
        for slot in def.slots().values() {
            let family_key = slot.family.iter().map(|rule| &rule.key_definition);
            for dep_key in slot.allowed_definitions.iter().chain(family_key) {
                if already_present_keys.contains(dep_key) || dep_key == def.key() {
                    continue;
                }
                if let Some(targets) = by_key.get(dep_key) {
                    for &v in targets {
                        if v != u {
                            prereqs.insert(v);
                        }
                    }
                }
            }
        }
        deps[u] = prereqs.into_iter().collect();
    }

    // Iterative Tarjan's SCC algorithm (stack-safe on WASM even at MAX_DEFINITIONS = 1,024).
    let mut index_counter: usize = 0;
    let mut indices: Vec<Option<usize>> = vec![None; n];
    let mut lowlink: Vec<usize> = vec![0; n];
    let mut on_stack: Vec<bool> = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::with_capacity(n);
    let mut sccs: Vec<Vec<usize>> = Vec::new();
    let mut call_stack: Vec<(usize, usize)> = Vec::with_capacity(n);

    for start in 0..n {
        if indices[start].is_some() {
            continue;
        }
        indices[start] = Some(index_counter);
        lowlink[start] = index_counter;
        index_counter += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some((u_ref, next_idx)) = call_stack.last_mut() {
            let u = *u_ref;
            if *next_idx < deps[u].len() {
                let v = deps[u][*next_idx];
                *next_idx += 1;
                if indices[v].is_none() {
                    indices[v] = Some(index_counter);
                    lowlink[v] = index_counter;
                    index_counter += 1;
                    tarjan_stack.push(v);
                    on_stack[v] = true;
                    call_stack.push((v, 0));
                } else if on_stack[v] {
                    lowlink[u] = lowlink[u].min(indices[v].expect("visited node has index"));
                }
            } else {
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    lowlink[parent] = lowlink[parent].min(lowlink[u]);
                }
                if lowlink[u] == indices[u].expect("visited node has index") {
                    let mut component = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        component.push(w);
                        if w == u {
                            break;
                        }
                    }
                    // `nodes` is sorted by `definition_hash` ascending, so ascending node index
                    // equals ascending `definition_hash`.
                    component.sort_unstable();
                    sccs.push(component);
                }
            }
        }
    }

    let m = sccs.len();
    let mut node_to_scc: Vec<usize> = vec![0; n];
    for (scc_id, members) in sccs.iter().enumerate() {
        for &u in members {
            node_to_scc[u] = scc_id;
        }
    }

    // Condensation prerequisite DAG: if `u` depends on `v`, then `scc(v)` precedes `scc(u)`.
    let mut scc_dependents: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); m];
    let mut in_degree: Vec<usize> = vec![0; m];
    for (u, prereqs) in deps.iter().enumerate() {
        let su = node_to_scc[u];
        for &v in prereqs {
            let sv = node_to_scc[v];
            if sv != su && scc_dependents[sv].insert(su) {
                in_degree[su] += 1;
            }
        }
    }

    // Deterministic Kahn topological sort using min-heap keyed by `(min_definition_hash, scc_id)`.
    let mut ready: BinaryHeap<Reverse<([u8; 32], usize)>> = BinaryHeap::new();
    for (scc_id, &deg) in in_degree.iter().enumerate() {
        if deg == 0 {
            ready.push(Reverse((nodes[sccs[scc_id][0]].hash(), scc_id)));
        }
    }

    let mut ordered_sccs: Vec<Vec<CanonicalValue>> = Vec::with_capacity(m);
    while let Some(Reverse((_, scc_id))) = ready.pop() {
        let mut manifests = Vec::with_capacity(sccs[scc_id].len());
        for &u in &sccs[scc_id] {
            manifests.push(nodes[u].manifest()?);
        }
        ordered_sccs.push(manifests);
        for &dep_scc in &scc_dependents[scc_id] {
            in_degree[dep_scc] -= 1;
            if in_degree[dep_scc] == 0 {
                ready.push(Reverse((nodes[sccs[dep_scc][0]].hash(), dep_scc)));
            }
        }
    }
    debug_assert_eq!(
        ordered_sccs.len(),
        m,
        "condensation graph of SCCs must be acyclic"
    );
    Ok(ordered_sccs)
}

/// Expands `seed_hashes` to its transitive closure across `slot.allowed_definitions` and
/// `slot.family.key_definition` over custom definitions in `registry` not already covered by
/// `already_present_keys`.
fn expand_custom_definition_closure(
    registry: &ComponentRegistry,
    already_present_keys: &BTreeSet<ComponentDefinitionKey>,
    seed_hashes: BTreeSet<[u8; 32]>,
) -> BTreeSet<[u8; 32]> {
    let mut custom_by_key: BTreeMap<&ComponentDefinitionKey, Vec<[u8; 32]>> = BTreeMap::new();
    for entry in registry.entries() {
        if !entry.introduced_by().is_empty() {
            custom_by_key
                .entry(entry.definition().key())
                .or_default()
                .push(entry.definition().hash());
        }
    }
    let mut selected = seed_hashes;
    let mut queue: VecDeque<[u8; 32]> = selected.iter().copied().collect();
    while let Some(hash) = queue.pop_front() {
        let Some(def) = registry.definition_by_hash(&hash) else {
            continue;
        };
        for slot in def.slots().values() {
            let family_key = slot.family.iter().map(|rule| &rule.key_definition);
            for dep_key in slot.allowed_definitions.iter().chain(family_key) {
                if already_present_keys.contains(dep_key) {
                    continue;
                }
                if let Some(targets) = custom_by_key.get(dep_key) {
                    for &target_hash in targets {
                        if selected.insert(target_hash) {
                            queue.push_back(target_hash);
                        }
                    }
                }
            }
        }
    }
    selected
}

/// Seeds a clean-genesis successor `DocumentRuntime` directly from a validated `Snapshot`.
pub fn seed_successor_from_snapshot(
    snapshot: &Snapshot,
    successor_document_id: DocumentId,
    successor_scope_id: ScopeId,
    local_actor_id: ActorId,
) -> Result<SeededSuccessor> {
    seed_successor_from_snapshot_with_options(
        snapshot,
        successor_document_id,
        successor_scope_id,
        local_actor_id,
        None,
        SeedSuccessorOptions::default(),
    )
}

/// Seeds a clean-genesis successor `DocumentRuntime` directly from a validated `Snapshot`,
/// optionally embedding `arcanine.checkpoint-restore.v1` metadata in the genesis change extension
/// alongside the `arcanine.successor-seed.v1` predecessor lineage (`ADR-0030` Item 9).
pub fn seed_successor_from_snapshot_with_restore_metadata(
    snapshot: &Snapshot,
    successor_document_id: DocumentId,
    successor_scope_id: ScopeId,
    local_actor_id: ActorId,
    restore_meta: Option<CheckpointRestoreExtension>,
) -> Result<SeededSuccessor> {
    seed_successor_from_snapshot_with_options(
        snapshot,
        successor_document_id,
        successor_scope_id,
        local_actor_id,
        restore_meta,
        SeedSuccessorOptions::default(),
    )
}

/// Seeds a clean-genesis successor `DocumentRuntime` directly from a validated `Snapshot` with
/// explicit [`SeedSuccessorOptions`].
pub fn seed_successor_from_snapshot_with_options(
    snapshot: &Snapshot,
    successor_document_id: DocumentId,
    successor_scope_id: ScopeId,
    local_actor_id: ActorId,
    restore_meta: Option<CheckpointRestoreExtension>,
    options: SeedSuccessorOptions,
) -> Result<SeededSuccessor> {
    let inspector_actor = ActorId::from_bytes([1; 16]);
    let validated = snapshot.clone().validate()?;
    let inspector = DocumentRuntime::from_snapshot(validated, inspector_actor)?;
    inspector.seed_successor_with_options(
        successor_document_id,
        successor_scope_id,
        local_actor_id,
        restore_meta,
        options,
    )
}

impl DocumentRuntime {
    /// Convenience associated wrapper delegating to [`seed_successor_from_snapshot`].
    pub fn seed_successor_from_snapshot(
        snapshot: &Snapshot,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        local_actor_id: ActorId,
    ) -> Result<SeededSuccessor> {
        seed_successor_from_snapshot(
            snapshot,
            successor_document_id,
            successor_scope_id,
            local_actor_id,
        )
    }

    /// Convenience associated wrapper delegating to
    /// [`seed_successor_from_snapshot_with_restore_metadata`].
    pub fn seed_successor_from_snapshot_with_restore_metadata(
        snapshot: &Snapshot,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        local_actor_id: ActorId,
        restore_meta: Option<CheckpointRestoreExtension>,
    ) -> Result<SeededSuccessor> {
        seed_successor_from_snapshot_with_restore_metadata(
            snapshot,
            successor_document_id,
            successor_scope_id,
            local_actor_id,
            restore_meta,
        )
    }

    /// Deterministically seeds a clean-genesis successor `DocumentRuntime` from `self` (`ADR-0026`).
    pub fn seed_successor(
        &self,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        local_actor_id: ActorId,
    ) -> Result<SeededSuccessor> {
        self.seed_successor_with_restore_metadata(
            successor_document_id,
            successor_scope_id,
            local_actor_id,
            None,
        )
    }

    /// Deterministically seeds a clean-genesis successor `DocumentRuntime` from `self`, optionally
    /// recording `arcanine.checkpoint-restore.v1` genesis restore metadata (`ADR-0030` Item 9).
    pub fn seed_successor_with_restore_metadata(
        &self,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        local_actor_id: ActorId,
        restore_meta: Option<CheckpointRestoreExtension>,
    ) -> Result<SeededSuccessor> {
        self.seed_successor_with_options(
            successor_document_id,
            successor_scope_id,
            local_actor_id,
            restore_meta,
            SeedSuccessorOptions::default(),
        )
    }

    /// Deterministically seeds a clean-genesis successor `DocumentRuntime` from `self` with
    /// explicit [`SeedSuccessorOptions`].
    pub fn seed_successor_with_options(
        &self,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        local_actor_id: ActorId,
        restore_meta: Option<CheckpointRestoreExtension>,
        options: SeedSuccessorOptions,
    ) -> Result<SeededSuccessor> {
        if (successor_document_id, successor_scope_id) == (self.document_id, self.scope_id) {
            return Err(CollabError::InvalidRange);
        }
        let predecessor_state_hash = self.state_hash()?;
        if let Some(meta) = &restore_meta {
            if meta.restored_state_hash != predecessor_state_hash {
                return Err(CollabError::Structural(
                    "checkpoint restore state hash does not match source snapshot".into(),
                ));
            }
        }
        let predecessor_heads = self.graph.version().heads.clone();
        let predecessor = PredecessorLink {
            predecessor_document_id: self.document_id,
            predecessor_scope_id: self.scope_id,
            predecessor_state_hash,
            predecessor_heads,
        };
        let seed_actor_id = derive_successor_seed_actor(
            self.document_id,
            self.scope_id,
            predecessor_state_hash,
            successor_document_id,
            successor_scope_id,
        );
        let mut packer = SeedPacker::new(
            successor_document_id,
            successor_scope_id,
            seed_actor_id,
            predecessor.clone(),
            restore_meta,
        );
        let mut id_map = SuccessorIdMap::default();
        let kernel = &self.component_kernel;
        let registry = kernel.registry();

        // Step 2: Live + StrongLocal-reachable components in topological order.
        let seeded_components = collect_seeded_components_topological(self)?;
        let seeded_set: BTreeSet<ComponentId> = seeded_components.iter().copied().collect();

        // Step 3: Carry forward custom (non-official) definitions in deterministic Tarjan SCC
        // topological order over `slot.allowed_definitions U slot.family.key_definition`
        // (ADR-0026 Section 2.2). By default ALL custom definitions in the predecessor's effective
        // registry are preserved so uninstantiated block types and container slot allowlists remain
        // valid in the successor; when `options.prune_unused_definitions` is explicitly enabled,
        // carry the transitive closure of pinned hashes and carried `scope_policy` keys.
        let official_keys: BTreeSet<ComponentDefinitionKey> = registry
            .entries()
            .filter(|entry| entry.introduced_by().is_empty())
            .map(|entry| entry.definition().key().clone())
            .collect();
        let selected_custom_hashes: BTreeSet<[u8; 32]> = if options.prune_unused_definitions {
            let pinned_hashes: BTreeSet<[u8; 32]> = seeded_components
                .iter()
                .filter_map(|&id| kernel.generic_component(id).map(|c| c.definition_hash()))
                .collect();
            let mut policy_referenced_keys: BTreeSet<ComponentDefinitionKey> = BTreeSet::new();
            if let Some(policy) = kernel.effective_scope_policy() {
                if let Some(scope_root) = &policy.scope_root {
                    policy_referenced_keys.extend(scope_root.allowed_definitions.iter().cloned());
                    if let Some(leading) = &scope_root.leading {
                        policy_referenced_keys
                            .extend(leading.entries.iter().map(|entry| entry.definition.clone()));
                    }
                }
                policy_referenced_keys.extend(
                    policy
                        .protected_definitions
                        .iter()
                        .map(|rule| rule.definition.clone()),
                );
                policy_referenced_keys.extend(
                    policy
                        .text_policy_overrides
                        .iter()
                        .map(|ov| ov.definition.clone()),
                );
            }
            let direct_roots: BTreeSet<[u8; 32]> = registry
                .entries()
                .filter(|entry| {
                    !entry.introduced_by().is_empty()
                        && (pinned_hashes.contains(&entry.definition().hash())
                            || policy_referenced_keys.contains(entry.definition().key()))
                })
                .map(|entry| entry.definition().hash())
                .collect();
            expand_custom_definition_closure(registry, &official_keys, direct_roots)
        } else {
            registry
                .entries()
                .filter(|entry| !entry.introduced_by().is_empty())
                .map(|entry| entry.definition().hash())
                .collect()
        };
        let ordered_sccs =
            order_custom_definitions_tarjan_scc(registry, &official_keys, &selected_custom_hashes)?;
        for scc_manifests in ordered_sccs {
            packer.push(Operation::RegistryAppend(RegistryAppend {
                definitions: scc_manifests,
            }))?;
        }

        // Step 3b (ADR-0027 Section 5): Carry forward the effective scope policy at genesis,
        // after any appended custom definitions and strictly before any ScopeRoot placement (128).
        if let Some(policy) = kernel.effective_scope_policy() {
            packer.push(Operation::ScopePolicySet(policy.clone()))?;
        }

        // Step 4: Root texts in ascending `old_root_text_id` order.
        let mut old_root_texts: Vec<TextId> = kernel.root_texts().map(|(id, _)| id).collect();
        old_root_texts.sort();
        for old_text_id in &old_root_texts {
            let op_id = packer.push(Operation::RootTextCreate)?;
            let new_text_id = root_text_id_for_create(op_id)?;
            id_map.texts.insert(*old_text_id, new_text_id);
        }

        // Step 5a: Create seeded components (129) and spill large optional `profile_state` fields (130).
        // Components kept solely as tombstoned StrongLocal targets are recorded in `tombstoned_seeded`
        // and tombstoned after their pre-tombstone fields, owned texts, marks, and comments are seeded.
        let mut tombstoned_seeded = Vec::new();
        for &old_comp_id in &seeded_components {
            let comp = kernel
                .generic_component(old_comp_id)
                .ok_or(CollabError::InvalidRange)?;
            let def = registry
                .definition_by_hash(&comp.definition_hash())
                .ok_or(CollabError::InvalidRange)?;
            let lifecycle = kernel
                .placement_lifecycle(old_comp_id)
                .ok_or(CollabError::InvalidRange)?;

            let mut references = BTreeMap::new();
            for (field_name, old_ref) in comp.references() {
                let is_strong = def.fields().get(field_name).is_some_and(|spec| {
                    matches!(
                        spec.kind,
                        ComponentFieldKind::Reference {
                            integrity: ReferenceIntegrity::StrongLocal,
                            ..
                        }
                    )
                });
                let new_target = if is_strong {
                    *id_map
                        .components
                        .get(&old_ref.target_component)
                        .ok_or(CollabError::InvalidRange)?
                } else {
                    id_map
                        .components
                        .get(&old_ref.target_component)
                        .copied()
                        .unwrap_or(old_ref.target_component)
                };
                references.insert(
                    field_name.clone(),
                    ComponentReference {
                        target_scope: successor_scope_id,
                        target_component: new_target,
                    },
                );
            }

            let mut initial_fields = BTreeMap::new();
            let mut spilled_fields: Vec<(String, CanonicalValue)> = Vec::new();
            let mut approx_initial_bytes = 0usize;
            for (field_name, spec) in def.fields() {
                let ComponentFieldKind::ProfileState { immutable, .. } = &spec.kind else {
                    continue;
                };
                let Some(val) = comp.visible_value(field_name) else {
                    continue;
                };
                let val_bytes = field_name.len() + estimate_canonical_value_bytes(val) + 8;
                if spec.required
                    || *immutable
                    || approx_initial_bytes + val_bytes <= MAX_CREATE_INITIAL_FIELD_SOFT_BYTES
                {
                    approx_initial_bytes += val_bytes;
                    initial_fields.insert(field_name.clone(), val.clone());
                } else {
                    spilled_fields.push((field_name.clone(), val.clone()));
                }
            }

            let create_op_id = packer.push(Operation::ComponentCreate(ComponentCreate {
                definition: PinnedDefinitionKey {
                    type_id: comp.definition().type_id.clone(),
                    schema_version: comp.definition().schema_version,
                    definition_hash: comp.definition_hash(),
                },
                initial_fields,
                references,
            }))?;
            let new_comp_id = component_id_for_create(create_op_id)?;
            id_map.components.insert(old_comp_id, new_comp_id);

            for (field_name, old_text_id) in comp.owned_resources() {
                let new_text_id = owned_text_id_for_create(create_op_id, field_name)?;
                id_map.texts.insert(*old_text_id, new_text_id);
            }
            if matches!(lifecycle, ComponentLifecycleState::Tombstoned) {
                tombstoned_seeded.push(new_comp_id);
            }

            for (field_name, val) in spilled_fields {
                packer.push(Operation::ComponentSetField(ComponentSetField {
                    component_id: new_comp_id,
                    field: field_name,
                    key: None,
                    value: MarkValue::Set(val),
                }))?;
            }
        }

        // Step 5b: Emit `profile_map` `ComponentSetField` (130) writes now that `id_map.components`
        // holds every seeded component (including all `core.table-column` IDs).
        for &old_comp_id in &seeded_components {
            let comp = kernel
                .generic_component(old_comp_id)
                .ok_or(CollabError::InvalidRange)?;
            let def = registry
                .definition_by_hash(&comp.definition_hash())
                .ok_or(CollabError::InvalidRange)?;
            let new_comp_id = id_map.components[&old_comp_id];
            let is_table_row = comp.definition().type_id == "core.table-row";

            for (field_name, spec) in def.fields() {
                if !matches!(spec.kind, ComponentFieldKind::ProfileMap { .. }) {
                    continue;
                }
                let Some(GenericFieldState::Map(entries)) = comp.fields().get(field_name) else {
                    continue;
                };
                for key in entries.keys() {
                    let Some(val) = comp.visible_map_value(field_name, key) else {
                        continue;
                    };
                    let mapped_key = if is_table_row && field_name == "cell_attributes" {
                        let Ok(old_col_id) = ComponentId::from_hex(key) else {
                            continue;
                        };
                        let Some(&new_col_id) = id_map.components.get(&old_col_id) else {
                            continue;
                        };
                        new_col_id.to_hex()
                    } else {
                        key.clone()
                    };
                    packer.push(Operation::ComponentSetField(ComponentSetField {
                        component_id: new_comp_id,
                        field: field_name.clone(),
                        key: Some(mapped_key),
                        value: MarkValue::Set(val.clone()),
                    }))?;
                }
            }
        }

        // Step 6: Top-down breadth-first `Attach` placements (parents before children, static key
        // slots before `cell:<col_hex>` slot families).
        let mut bfs = VecDeque::new();
        if let Some(root_children) = kernel.placement_children(&PlacementTarget::ScopeRoot) {
            let mut prev_new: Option<ComponentId> = None;
            for &old_child in root_children {
                if !seeded_set.contains(&old_child) {
                    continue;
                }
                let new_child = id_map.components[&old_child];
                packer.push(Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: new_child,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: prev_new.map_or(BlockRef::Start, BlockRef::Component),
                        after: BlockRef::End,
                    },
                }))?;
                prev_new = Some(new_child);
                bfs.push_back(old_child);
            }
        }

        while let Some(old_parent) = bfs.pop_front() {
            let new_parent = id_map.components[&old_parent];
            let Some(parent_comp) = kernel.generic_component(old_parent) else {
                continue;
            };
            let Some(parent_def) = registry.definition_by_hash(&parent_comp.definition_hash())
            else {
                continue;
            };
            let mut remapped_slots: Vec<(bool, String, Vec<ComponentId>)> = Vec::new();
            for slot_target in kernel.placement_slots_of(old_parent).unwrap_or_default() {
                let PlacementTarget::ComponentSlot { slot: old_slot, .. } = &slot_target else {
                    continue;
                };
                let Some(children) = kernel.placement_children(&slot_target) else {
                    continue;
                };
                if children.is_empty() {
                    continue;
                }
                if let Some((_spec, rule, old_key_comp)) = parent_def.family_of(old_slot) {
                    let Some(&new_key_comp) = id_map.components.get(&old_key_comp) else {
                        continue;
                    };
                    remapped_slots.push((
                        true,
                        format!("{}:{}", rule.prefix, new_key_comp.to_hex()),
                        children.to_vec(),
                    ));
                } else {
                    remapped_slots.push((false, old_slot.clone(), children.to_vec()));
                }
            }
            // Static slots (`false`, e.g. `"columns"` then `"rows"`) come before family slots (`true`).
            remapped_slots.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            for (_is_family, new_slot, children) in remapped_slots {
                let mut prev_new: Option<ComponentId> = None;
                let target = PlacementTarget::ComponentSlot {
                    parent: new_parent,
                    slot: new_slot,
                };
                for old_child in children {
                    if !seeded_set.contains(&old_child) {
                        continue;
                    }
                    let new_child = id_map.components[&old_child];
                    packer.push(Operation::ComponentPlacement(ComponentPlacementOp {
                        component_id: new_child,
                        action: PlacementAction::Attach {
                            target: target.clone(),
                            before: prev_new.map_or(BlockRef::Start, BlockRef::Component),
                            after: BlockRef::End,
                        },
                    }))?;
                    prev_new = Some(new_child);
                    bfs.push_back(old_child);
                }
            }
        }

        // Step 7: Populate all seeded texts (`id_map.texts`) — visible runs, inline atoms, and marks.
        let causal = GraphCausalContext::new(&self.graph);
        let text_pairs: Vec<(TextId, TextId)> =
            id_map.texts.iter().map(|(&old, &new)| (old, new)).collect();
        for (old_text_id, new_text_id) in text_pairs {
            let mut spans = Vec::new();
            if let Some(pred_state) = self.text(old_text_id) {
                let visible = pred_state.visible_text();
                let chars: Vec<char> = visible.chars().collect();
                let inlines: Vec<(usize, InlineKind, CanonicalValue)> = pred_state
                    .inline_atoms()
                    .into_iter()
                    .filter_map(|atom| {
                        atom.visible_scalar_index
                            .map(|idx| (idx, atom.kind, atom.value))
                    })
                    .collect();

                let mut prev_last_atom = AtomRef::Start;
                let mut cursor = 0usize;
                for (inline_idx, kind, value) in inlines {
                    if cursor < inline_idx {
                        emit_text_chunks(
                            &mut packer,
                            new_text_id,
                            &chars[cursor..inline_idx],
                            cursor,
                            &mut prev_last_atom,
                            &mut spans,
                        )?;
                    }
                    let op_id = packer.push(Operation::TextInsertInline(TextInsertInline {
                        text_id: new_text_id,
                        left_origin: prev_last_atom,
                        right_origin: AtomRef::End,
                        kind,
                        value,
                    }))?;
                    spans.push(SeedTextRunSpan {
                        start_scalar: inline_idx,
                        scalar_len: 1,
                        operation_id: op_id,
                    });
                    prev_last_atom = AtomRef::Atom(AtomId::new(op_id, 0));
                    cursor = inline_idx + 1;
                }
                if cursor < chars.len() {
                    emit_text_chunks(
                        &mut packer,
                        new_text_id,
                        &chars[cursor..],
                        cursor,
                        &mut prev_last_atom,
                        &mut spans,
                    )?;
                }

                id_map.seed_text_runs.insert(new_text_id, spans);

                let mark_keys: BTreeSet<String> = pred_state
                    .marks()
                    .iter()
                    .map(|m| m.span.key.clone())
                    .collect();
                for key in mark_keys {
                    for (start_s, end_s, val, start_assoc, end_assoc) in
                        pred_state.projected_mark_spans_with_associations(&key, &causal)
                    {
                        let start = id_map.seed_anchor_at(new_text_id, start_s, start_assoc)?;
                        let end = id_map.seed_anchor_at(new_text_id, end_s, end_assoc)?;
                        let (boundary_mode, explicit_start, explicit_end) =
                            classify_mark_boundary(start_assoc, end_assoc);
                        packer.push(Operation::TextMarkSpan(TextMarkSpan {
                            text_id: new_text_id,
                            start,
                            end,
                            key: key.clone(),
                            value: MarkValue::Set(val),
                            boundary_mode,
                            explicit_start_association: explicit_start,
                            explicit_end_association: explicit_end,
                        }))?;
                    }
                }
            } else {
                id_map.seed_text_runs.insert(new_text_id, spans);
            }
        }

        // Step 8: Seed comment threads whose anchor text is in `id_map.texts` (ascending CommentId).
        for (&old_comment_id, thread) in self.comments.as_map() {
            let old_text_id = thread.anchor().start.text_id;
            let Some(&new_text_id) = id_map.texts.get(&old_text_id) else {
                continue;
            };
            let (start_s, end_s) = self.resolve_comment_range(old_comment_id)?;
            let start =
                id_map.seed_anchor_at(new_text_id, start_s, AnchorAssociation::AfterConcurrent)?;
            let end =
                id_map.seed_anchor_at(new_text_id, end_s, AnchorAssociation::BeforeConcurrent)?;
            let ordered_msgs = self.comment_messages(old_comment_id)?;
            let Some((_, first_msg)) = ordered_msgs.first() else {
                continue;
            };
            let create_op_id = packer.push(Operation::CommentCreate(CommentCreate {
                anchor: TextRange { start, end },
                status: thread.status(),
                message: first_msg.clone(),
                quoted_context: thread.quoted_context().map(str::to_owned),
                created_by: thread.created_by().clone(),
            }))?;
            let new_comment_id = comment_id_for_create(create_op_id)?;
            id_map.comments.insert(old_comment_id, new_comment_id);

            for (_, reply) in ordered_msgs.iter().skip(1) {
                packer.push(Operation::CommentAppendMessage(CommentAppendMessage {
                    comment_id: new_comment_id,
                    message: reply.clone(),
                }))?;
            }
        }

        // Step 8b: Tombstone seeded StrongLocal targets that were Tombstoned in the predecessor,
        // now that their pre-tombstone fields, owned texts, marks, and comments have been seeded.
        for new_comp_id in tombstoned_seeded {
            packer.push(Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: new_comp_id,
                action: PlacementAction::Tombstone,
            }))?;
        }

        // Step 9 & 10: Finish packing `seed_changes` and apply to a fresh successor runtime
        // with structural privileges active during genesis seeding (ADR-0027 Section 5).
        let seed_changes = packer.finish()?;
        let mut succ_runtime =
            DocumentRuntime::new(successor_document_id, successor_scope_id, local_actor_id)
                .with_authoring_privileges(collab_types::AuthoringPrivileges::structural());
        {
            let mut batch = succ_runtime.begin_silent_record_batch();
            for record in &seed_changes {
                batch.apply(Arc::new(record.clone()))?;
            }
            batch.check_budget(BudgetLimit::Hard)?;
            batch.commit();
        }
        succ_runtime.set_authoring_privileges(collab_types::AuthoringPrivileges::standard());
        let succ_runtime = succ_runtime.into_fresh_projection();
        let snap_frag = succ_runtime.current_snapshot().snapshot_blob_fragment()?;
        Snapshot::decode_canonical(snap_frag.as_bytes())?;

        Ok(SeededSuccessor {
            predecessor,
            seed_actor_id,
            seed_changes,
            runtime: succ_runtime,
            id_map,
        })
    }
}

fn emit_text_chunks(
    packer: &mut SeedPacker,
    new_text_id: TextId,
    chars: &[char],
    mut start_scalar: usize,
    prev_last_atom: &mut AtomRef,
    spans: &mut Vec<SeedTextRunSpan>,
) -> Result<()> {
    let mut chunk = String::new();
    let mut chunk_scalars = 0usize;
    for &ch in chars {
        if !chunk.is_empty() && chunk.len() + ch.len_utf8() > MAX_INSERT_RUN_BYTES_V1 {
            let count_u32 = u32::try_from(chunk_scalars).map_err(|_| CollabError::InvalidRange)?;
            let utf8 = std::mem::take(&mut chunk).into_bytes();
            let op_id = packer.push(Operation::TextInsertRun(TextInsertRun {
                text_id: new_text_id,
                left_origin: *prev_last_atom,
                right_origin: AtomRef::End,
                utf8,
            }))?;
            spans.push(SeedTextRunSpan {
                start_scalar,
                scalar_len: chunk_scalars,
                operation_id: op_id,
            });
            *prev_last_atom = AtomRef::Atom(AtomId::new(op_id, count_u32 - 1));
            start_scalar += chunk_scalars;
            chunk_scalars = 0;
        }
        chunk.push(ch);
        chunk_scalars += 1;
    }
    if !chunk.is_empty() {
        let count_u32 = u32::try_from(chunk_scalars).map_err(|_| CollabError::InvalidRange)?;
        let op_id = packer.push(Operation::TextInsertRun(TextInsertRun {
            text_id: new_text_id,
            left_origin: *prev_last_atom,
            right_origin: AtomRef::End,
            utf8: chunk.into_bytes(),
        }))?;
        spans.push(SeedTextRunSpan {
            start_scalar,
            scalar_len: chunk_scalars,
            operation_id: op_id,
        });
        *prev_last_atom = AtomRef::Atom(AtomId::new(op_id, count_u32 - 1));
    }
    Ok(())
}

fn classify_mark_boundary(
    start_assoc: AnchorAssociation,
    end_assoc: AnchorAssociation,
) -> (
    MarkBoundaryMode,
    Option<AnchorAssociation>,
    Option<AnchorAssociation>,
) {
    match (start_assoc, end_assoc) {
        (AnchorAssociation::AfterConcurrent, AnchorAssociation::BeforeConcurrent) => {
            (MarkBoundaryMode::Fixed, None, None)
        }
        (AnchorAssociation::BeforeConcurrent, AnchorAssociation::AfterConcurrent) => {
            (MarkBoundaryMode::Expanding, None, None)
        }
        _ => (
            MarkBoundaryMode::Explicit,
            Some(start_assoc),
            Some(end_assoc),
        ),
    }
}

// ============================================================================
// Refused Local Changes & Commands Re-Application Compiler
// ============================================================================

#[derive(Default)]
struct TouchedDelta {
    source_change_ids: Vec<ChangeId>,
    skipped: Vec<ReapplySkippedItem>,
    created_root_texts: BTreeSet<TextId>,
    created_components: BTreeSet<ComponentId>,
    touched_fields: BTreeSet<(ComponentId, String, Option<String>)>,
    touched_placements: BTreeSet<ComponentId>,
    touched_texts: BTreeSet<TextId>,
    touched_marks: BTreeSet<(TextId, String)>,
    created_comments: BTreeSet<CommentId>,
    appended_comments: BTreeMap<CommentId, Vec<OperationId>>,
    touched_comment_status: BTreeSet<CommentId>,
    op_sources: Vec<(u32, u32, OperationId, Operation)>,
}

impl TouchedDelta {
    fn record_change(&mut self, source_index: u32, record: &ChangeRecord) -> Result<()> {
        let actor_id = record.body().actor_id();
        let actor_sequence = record.body().actor_sequence();
        for (op_idx, op) in record.body().operations().iter().enumerate() {
            let op_u32 = u32::try_from(op_idx).map_err(|_| CollabError::InvalidOperationIndex)?;
            let op_id = OperationId::new(actor_id, actor_sequence, op_u32)?;
            self.op_sources
                .push((source_index, op_u32, op_id, op.clone()));
            match op {
                Operation::MergeBarrier
                | Operation::RegistryAppend(_)
                | Operation::ScopePolicySet(_) => {}
                Operation::RootTextCreate => {
                    if let Ok(tid) = root_text_id_for_create(op_id) {
                        self.created_root_texts.insert(tid);
                    }
                }
                Operation::ComponentCreate(_) => {
                    if let Ok(cid) = component_id_for_create(op_id) {
                        self.created_components.insert(cid);
                    }
                }
                Operation::ComponentSetField(sf) => {
                    self.touched_fields
                        .insert((sf.component_id, sf.field.clone(), sf.key.clone()));
                }
                Operation::ComponentPlacement(cp) => {
                    self.touched_placements.insert(cp.component_id);
                }
                Operation::TextInsertRun(ins) => {
                    self.touched_texts.insert(ins.text_id);
                }
                Operation::TextInsertInline(inl) => {
                    self.touched_texts.insert(inl.text_id);
                }
                Operation::TextDeleteAtoms(del) => {
                    self.touched_texts.insert(del.text_id);
                }
                Operation::TextMarkSpan(m) => {
                    self.touched_marks.insert((m.text_id, m.key.clone()));
                }
                Operation::CommentCreate(_) => {
                    if let Ok(cid) = comment_id_for_create(op_id) {
                        self.created_comments.insert(cid);
                    }
                }
                Operation::CommentAppendMessage(app) => {
                    self.appended_comments
                        .entry(app.comment_id)
                        .or_default()
                        .push(op_id);
                }
                Operation::CommentSetStatus(st) => {
                    self.touched_comment_status.insert(st.comment_id);
                }
            }
        }
        Ok(())
    }
}

fn shadow_runtime_config() -> RuntimeConfig {
    RuntimeConfig {
        max_frontier_heads: 65_536,
        max_pending_changes: 65_536,
        max_dependency_fanout: 65_536,
        ..RuntimeConfig::default()
    }
}

/// Compiles refused canonical `ChangeRecord` bytes against `sealed_snapshot` into a deterministic
/// `SuccessorReapplyPlan` targeting `(successor_document_id, successor_scope_id)`.
pub fn plan_refused_changes_reapplication(
    sealed_snapshot: &Snapshot,
    successor_document_id: DocumentId,
    successor_scope_id: ScopeId,
    refused_changes: &[Vec<u8>],
) -> Result<SuccessorReapplyPlan> {
    if (successor_document_id, successor_scope_id)
        == (sealed_snapshot.document_id(), sealed_snapshot.scope_id())
    {
        return Err(CollabError::InvalidRange);
    }
    let seeded = seed_successor_from_snapshot(
        sealed_snapshot,
        successor_document_id,
        successor_scope_id,
        ActorId::from_bytes([1; 16]),
    )?;
    let before = DocumentRuntime::from_snapshot(
        sealed_snapshot.clone().validate()?,
        ActorId::from_bytes([2; 16]),
    )?
    .with_config(shadow_runtime_config());
    let mut shadow = before.clone();
    let mut delta = TouchedDelta::default();

    for (idx, raw) in refused_changes.iter().enumerate() {
        let source_index = u32::try_from(idx).unwrap_or(u32::MAX);
        let record = match ChangeRecord::decode_with_config(raw, &shadow.config) {
            Ok(rec) => rec,
            Err(err) => {
                delta.skipped.push(ReapplySkippedItem {
                    source_index,
                    operation_index: None,
                    reason: ReapplySkipReason::InvalidInput,
                    detail: format!("failed to decode change: {err}"),
                });
                continue;
            }
        };
        if record.body().document_id() != sealed_snapshot.document_id()
            || record.body().scope_id() != sealed_snapshot.scope_id()
        {
            delta.skipped.push(ReapplySkippedItem {
                source_index,
                operation_index: None,
                reason: ReapplySkipReason::InvalidInput,
                detail: "change targets a different document or scope".into(),
            });
            continue;
        }
        let actor_id = record.body().actor_id();
        let seq = record.body().actor_sequence();
        if shadow.graph().change_id_for_actor_clock(actor_id, seq) == Some(record.id()) {
            delta.skipped.push(ReapplySkippedItem {
                source_index,
                operation_index: None,
                reason: ReapplySkipReason::NoOp,
                detail: "change already accepted in sealed document".into(),
            });
            continue;
        }
        let change_id = record.id();
        match shadow.apply_change_record_silent_deferred_hash(record.clone()) {
            Ok(_) => {
                if shadow.graph().accepted().contains_key(&change_id)
                    || shadow.graph().change_id_for_actor_clock(actor_id, seq) == Some(change_id)
                {
                    delta.source_change_ids.push(change_id);
                    delta.record_change(source_index, &record)?;
                } else if shadow.graph().quarantined().contains(&change_id) {
                    delta.skipped.push(ReapplySkippedItem {
                        source_index,
                        operation_index: None,
                        reason: ReapplySkipReason::QuarantinedFork,
                        detail: "change was quarantined as an actor fork".into(),
                    });
                } else if shadow.graph().pending().contains_key(&change_id) {
                    delta.skipped.push(ReapplySkippedItem {
                        source_index,
                        operation_index: None,
                        reason: ReapplySkipReason::UnresolvedDependencies,
                        detail: "change has unresolved causal dependencies".into(),
                    });
                } else {
                    delta.skipped.push(ReapplySkippedItem {
                        source_index,
                        operation_index: None,
                        reason: ReapplySkipReason::InvalidInput,
                        detail: "change was not accepted".into(),
                    });
                }
            }
            Err(err) => {
                delta.skipped.push(ReapplySkippedItem {
                    source_index,
                    operation_index: None,
                    reason: ReapplySkipReason::InvalidInput,
                    detail: format!("change rejected semantically: {err}"),
                });
            }
        }
    }

    compile_touched_delta(
        &before,
        &shadow,
        &seeded,
        successor_document_id,
        successor_scope_id,
        delta,
    )
}

/// Compiles refused `HostCommand` bytes against `sealed_runtime` into a deterministic
/// `SuccessorReapplyPlan` targeting `(successor_document_id, successor_scope_id)`.
pub fn plan_refused_commands_reapplication(
    sealed_runtime: &DocumentRuntime,
    successor_document_id: DocumentId,
    successor_scope_id: ScopeId,
    refused_commands: &[Vec<u8>],
) -> Result<SuccessorReapplyPlan> {
    if (successor_document_id, successor_scope_id)
        == (sealed_runtime.document_id, sealed_runtime.scope_id)
    {
        return Err(CollabError::InvalidRange);
    }
    let sealed_snapshot = sealed_runtime.current_snapshot();
    let seeded = sealed_runtime.seed_successor(
        successor_document_id,
        successor_scope_id,
        ActorId::from_bytes([1; 16]),
    )?;

    // Fresh non-colliding actor for command replay on an unsealed shadow with unbounded budgets.
    let mut shadow_actor_bytes = [0xffu8; 16];
    for idx in 0u8..=254 {
        shadow_actor_bytes[15] = idx;
        let candidate = ActorId::from_bytes(shadow_actor_bytes);
        if !sealed_runtime
            .graph()
            .version()
            .actor_max
            .contains_key(&candidate)
        {
            break;
        }
    }
    let shadow_actor = ActorId::from_bytes(shadow_actor_bytes);

    let _unbounded = unbounded_shadow_budgets_if_test();
    let mut before = sealed_runtime.clone();
    before.seal = None;
    before.config = shadow_runtime_config();
    before.budgets = collab_snapshot::kernel::Budgets::HARD;

    let mut shadow = before.clone();
    shadow.set_actor(shadow_actor);
    let mut delta = TouchedDelta::default();

    for (idx, raw) in refused_commands.iter().enumerate() {
        let source_index = u32::try_from(idx).unwrap_or(u32::MAX);
        let host_cmd = match decode_host_command(raw) {
            Ok(cmd) => cmd,
            Err(err) => {
                delta.skipped.push(ReapplySkippedItem {
                    source_index,
                    operation_index: None,
                    reason: ReapplySkipReason::InvalidInput,
                    detail: format!("failed to decode host command: {err}"),
                });
                continue;
            }
        };
        match host_cmd {
            HostCommand::Step(cmd) => {
                run_shadow_commands(&mut shadow, &mut delta, source_index, &[cmd], false)?;
            }
            HostCommand::Transaction(cmds)
            | HostCommand::ConditionalTransaction { commands: cmds, .. } => {
                run_shadow_commands(&mut shadow, &mut delta, source_index, &cmds, true)?;
            }
        }
    }

    let _ = sealed_snapshot;
    compile_touched_delta(
        &before,
        &shadow,
        &seeded,
        successor_document_id,
        successor_scope_id,
        delta,
    )
}

#[cfg(test)]
fn unbounded_shadow_budgets_if_test() -> collab_snapshot::kernel::BudgetOverride {
    collab_snapshot::kernel::budget_override(collab_snapshot::kernel::Budgets::HARD)
}

#[cfg(not(test))]
struct NoopBudgetGuard;

#[cfg(not(test))]
fn unbounded_shadow_budgets_if_test() -> NoopBudgetGuard {
    NoopBudgetGuard
}

fn classify_command_error(err: &CollabError) -> ReapplySkipReason {
    match err {
        CollabError::ComponentKernel(ComponentKernelError::ComponentTombstoned) => {
            ReapplySkipReason::TargetTombstoned
        }
        _ => ReapplySkipReason::InvalidInput,
    }
}

fn run_shadow_commands(
    shadow: &mut DocumentRuntime,
    delta: &mut TouchedDelta,
    source_index: u32,
    commands: &[Command],
    is_batch: bool,
) -> Result<()> {
    let handle_before = shadow.next_transaction_handle;
    let handle = shadow.begin_transaction_with_budget(
        TransactionMetadata {
            undoable: false,
            ..TransactionMetadata::default()
        },
        BudgetLimit::Hard,
    )?;
    let mut any_accepted = false;
    for (step_idx, cmd) in commands.iter().enumerate() {
        // ADR-0027 Section 5: scope policy is carried forward in the successor genesis seed and
        // skipped in reapply compilation (`reapply-step` never emits tag 19).
        if matches!(cmd, Command::SetScopePolicy(_)) {
            delta.skipped.push(ReapplySkippedItem {
                source_index,
                operation_index: is_batch.then_some(step_idx as u32),
                reason: ReapplySkipReason::NoOp,
                detail: "scope policy is carried forward by successor genesis seed".into(),
            });
            continue;
        }
        match shadow.execute(handle, cmd.clone()) {
            Ok(_) => {
                any_accepted = true;
            }
            Err(err) => {
                let reason = classify_command_error(&err);
                if reason == ReapplySkipReason::TargetTombstoned {
                    delta.skipped.push(ReapplySkippedItem {
                        source_index,
                        operation_index: is_batch.then_some(step_idx as u32),
                        reason,
                        detail: format!("command targets tombstoned entity: {err}"),
                    });
                } else {
                    let _ = shadow.abort(handle);
                    shadow.next_transaction_handle = handle_before;
                    delta.skipped.push(ReapplySkippedItem {
                        source_index,
                        operation_index: is_batch.then_some(step_idx as u32),
                        reason,
                        detail: format!("command failed validation: {err}"),
                    });
                    return Ok(());
                }
            }
        }
    }
    if !any_accepted {
        let _ = shadow.abort(handle);
        shadow.next_transaction_handle = handle_before;
        return Ok(());
    }
    match shadow.commit_deferred_hash(handle) {
        Ok(committed) => {
            if let Some(rec) = shadow.graph().record(&committed.change_id).cloned() {
                delta.record_change(source_index, &rec)?;
            }
        }
        Err(err) => {
            let _ = shadow.abort(handle);
            shadow.next_transaction_handle = handle_before;
            delta.skipped.push(ReapplySkippedItem {
                source_index,
                operation_index: None,
                reason: classify_command_error(&err),
                detail: format!("command commit failed: {err}"),
            });
        }
    }
    Ok(())
}

/// Compiles the net $(S_{\text{sealed}} \to S_{\text{after}})$ touched state into `SuccessorReapplyPlan`.
fn compile_touched_delta(
    before: &DocumentRuntime,
    after: &DocumentRuntime,
    seeded: &SeededSuccessor,
    successor_document_id: DocumentId,
    successor_scope_id: ScopeId,
    mut delta: TouchedDelta,
) -> Result<SuccessorReapplyPlan> {
    let mut steps: Vec<ReapplyStep> = Vec::new();
    let mut comp_ref_map: BTreeMap<ComponentId, ReapplyIdRef> = seeded
        .id_map
        .components
        .iter()
        .map(|(&old, &new)| (old, ReapplyIdRef::Concrete(*new.as_bytes())))
        .collect();
    let mut text_ref_map: BTreeMap<TextId, ReapplyIdRef> = seeded
        .id_map
        .texts
        .iter()
        .map(|(&old, &new)| (old, ReapplyIdRef::Concrete(*new.as_bytes())))
        .collect();
    let mut comment_ref_map: BTreeMap<CommentId, ReapplyIdRef> = seeded
        .id_map
        .comments
        .iter()
        .map(|(&old, &new)| (old, ReapplyIdRef::Concrete(*new.as_bytes())))
        .collect();

    // Determine which components are live/reachable in `after`, plus any newly created component
    // that stayed Detached (e.g. a newly created dataset or unattached block in `delta.created_components`).
    let mut after_reachable: BTreeSet<ComponentId> = collect_seeded_components_topological(after)?
        .into_iter()
        .collect();
    for &cid in &delta.created_components {
        if !matches!(
            after.component_kernel.placement_lifecycle(cid),
            Some(ComponentLifecycleState::Tombstoned) | None
        ) {
            after_reachable.insert(cid);
            // Also include StrongLocal targets of `cid`.
            if let Some(comp) = after.component_kernel.generic_component(cid) {
                if let Some(def) = after
                    .component_kernel
                    .registry()
                    .definition_by_hash(&comp.definition_hash())
                {
                    for (fname, r) in comp.references() {
                        if def.fields().get(fname).is_some_and(|s| {
                            matches!(
                                s.kind,
                                ComponentFieldKind::Reference {
                                    integrity: ReferenceIntegrity::StrongLocal,
                                    ..
                                }
                            )
                        }) {
                            after_reachable.insert(r.target_component);
                        }
                    }
                }
            }
        }
    }

    // Reconstructed components = components in `after_reachable` that are NOT in `seeded.id_map.components`!
    let reconstructed_set: BTreeSet<ComponentId> = after_reachable
        .iter()
        .copied()
        .filter(|cid| !seeded.id_map.components.contains_key(cid))
        .collect();
    let reconstructed_ordered = topological_sort_components(after, &reconstructed_set)?;

    // Record `TargetTombstoned` in `skipped` for operations in `delta.op_sources` whose target
    // component/text/comment is tombstoned/absent in `after` (and not a tombstone op itself!).
    record_tombstoned_skips(after, &seeded.id_map, &reconstructed_set, &mut delta);

    // 1. Auto-prepend `AppendRegistryDefinitions` if any reconstructed component pins a custom
    //    definition absent from `seeded.runtime.component_registry()`, expanding its transitive
    //    slot dependencies and ordering via Tarjan SCC topological sort.
    let seeded_registry = seeded.runtime.component_registry();
    let seeded_keys: BTreeSet<ComponentDefinitionKey> = seeded_registry
        .entries()
        .map(|entry| entry.definition().key().clone())
        .collect();
    let mut missing_roots = BTreeSet::new();
    for &cid in &reconstructed_ordered {
        if let Some(comp) = after.component_kernel.generic_component(cid) {
            let hash = comp.definition_hash();
            if seeded_registry.definition_by_hash(&hash).is_none() {
                missing_roots.insert(hash);
            }
        }
    }
    let missing_closure: BTreeSet<[u8; 32]> = expand_custom_definition_closure(
        after.component_kernel.registry(),
        &seeded_keys,
        missing_roots,
    )
    .into_iter()
    .filter(|hash| seeded_registry.definition_by_hash(hash).is_none())
    .collect();
    let ordered_missing_sccs = order_custom_definitions_tarjan_scc(
        after.component_kernel.registry(),
        &seeded_keys,
        &missing_closure,
    )?;
    for scc_manifests in ordered_missing_sccs {
        steps.push(ReapplyStep::AppendRegistryDefinitions {
            definitions: scc_manifests,
        });
    }

    // 2. Newly created root texts.
    for &old_root_tid in &delta.created_root_texts {
        if after
            .component_kernel
            .root_text_creation(old_root_tid)
            .is_some()
        {
            let step_index = u32::try_from(steps.len()).map_err(|_| CollabError::InvalidRange)?;
            steps.push(ReapplyStep::CreateRootText);
            text_ref_map.insert(
                old_root_tid,
                ReapplyIdRef::Created {
                    step_index,
                    slot: 0,
                },
            );
        }
    }

    // 3. Reconstructed components (`CreateComponent` + spilled `profile_state`; `TombstoneComponent`
    //    for reconstructed tombstoned StrongLocal targets is deferred until Step 8 after fields/texts).
    let mut deferred_reconstructed_maps = Vec::new();
    let mut deferred_reconstructed_tombstones = Vec::new();
    for &old_cid in &reconstructed_ordered {
        let Some(comp) = after.component_kernel.generic_component(old_cid) else {
            continue;
        };
        let Some(def) = after
            .component_kernel
            .registry()
            .definition_by_hash(&comp.definition_hash())
        else {
            continue;
        };
        let lifecycle = after
            .component_kernel
            .placement_lifecycle(old_cid)
            .ok_or(CollabError::InvalidRange)?;

        let mut references = BTreeMap::new();
        for (fname, old_ref) in comp.references() {
            let is_strong = def.fields().get(fname).is_some_and(|s| {
                matches!(
                    s.kind,
                    ComponentFieldKind::Reference {
                        integrity: ReferenceIntegrity::StrongLocal,
                        ..
                    }
                )
            });
            let target_ref = if is_strong {
                *comp_ref_map
                    .get(&old_ref.target_component)
                    .ok_or(CollabError::InvalidRange)?
            } else {
                comp_ref_map
                    .get(&old_ref.target_component)
                    .copied()
                    .unwrap_or_else(|| ReapplyIdRef::Concrete(*old_ref.target_component.as_bytes()))
            };
            references.insert(
                fname.clone(),
                ReapplyReference {
                    target_scope: successor_scope_id,
                    target_component: target_ref,
                },
            );
        }

        let mut initial_fields = BTreeMap::new();
        let mut spilled = Vec::new();
        let mut approx_bytes = 0usize;
        for (fname, spec) in def.fields() {
            let ComponentFieldKind::ProfileState { immutable, .. } = &spec.kind else {
                continue;
            };
            let Some(val) = comp.visible_value(fname) else {
                continue;
            };
            let vb = fname.len() + estimate_canonical_value_bytes(val) + 8;
            if spec.required
                || *immutable
                || approx_bytes + vb <= MAX_CREATE_INITIAL_FIELD_SOFT_BYTES
            {
                approx_bytes += vb;
                initial_fields.insert(fname.clone(), val.clone());
            } else {
                spilled.push((fname.clone(), val.clone()));
            }
        }

        let create_step_index =
            u32::try_from(steps.len()).map_err(|_| CollabError::InvalidRange)?;
        steps.push(ReapplyStep::CreateComponent {
            definition: PinnedDefinitionKey {
                type_id: comp.definition().type_id.clone(),
                schema_version: comp.definition().schema_version,
                definition_hash: comp.definition_hash(),
            },
            initial_fields,
            references,
        });
        let created_comp_ref = ReapplyIdRef::Created {
            step_index: create_step_index,
            slot: 0,
        };
        comp_ref_map.insert(old_cid, created_comp_ref);

        for (slot_zero, (_fname, old_tid)) in comp.owned_resources().iter().enumerate() {
            let slot = u32::try_from(slot_zero + 1).map_err(|_| CollabError::InvalidRange)?;
            text_ref_map.insert(
                *old_tid,
                ReapplyIdRef::Created {
                    step_index: create_step_index,
                    slot,
                },
            );
        }

        for (fname, val) in spilled {
            steps.push(ReapplyStep::SetField {
                component: created_comp_ref,
                field: fname,
                key: ReapplyFieldKey::None,
                value: MarkValue::Set(val),
            });
        }
        deferred_reconstructed_maps.push(old_cid);
        if matches!(lifecycle, ComponentLifecycleState::Tombstoned) {
            deferred_reconstructed_tombstones.push(created_comp_ref);
        }
    }

    // 4. Non-tombstone placements (`DetachComponent`, `RestoreComponent`, `AttachComponent`,
    //    `MoveComponent`) BEFORE `SetField` and text/comment steps so restored components are live
    //    and table columns/rows are attached before cell attributes or owned text edits run!
    emit_non_tombstone_placement_reapply_steps(
        before,
        after,
        &seeded.id_map,
        &reconstructed_set,
        &delta.touched_placements,
        &comp_ref_map,
        &mut steps,
    )?;

    // 5. `profile_map` entries on reconstructed components + touched fields on seeded live components.
    for old_cid in deferred_reconstructed_maps {
        let comp = after.component_kernel.generic_component(old_cid).unwrap();
        let def = after
            .component_kernel
            .registry()
            .definition_by_hash(&comp.definition_hash())
            .unwrap();
        let comp_ref = comp_ref_map[&old_cid];
        let is_table_row = comp.definition().type_id == "core.table-row";
        for (fname, spec) in def.fields() {
            if !matches!(spec.kind, ComponentFieldKind::ProfileMap { .. }) {
                continue;
            }
            let Some(GenericFieldState::Map(entries)) = comp.fields().get(fname) else {
                continue;
            };
            for key in entries.keys() {
                let Some(val) = comp.visible_map_value(fname, key) else {
                    continue;
                };
                let Some(field_key) =
                    remap_field_key(is_table_row, fname, Some(key), &comp_ref_map)
                else {
                    continue;
                };
                steps.push(ReapplyStep::SetField {
                    component: comp_ref,
                    field: fname.clone(),
                    key: field_key,
                    value: MarkValue::Set(val.clone()),
                });
            }
        }
    }

    for (old_cid, fname, opt_key) in &delta.touched_fields {
        if reconstructed_set.contains(old_cid) || !seeded.id_map.components.contains_key(old_cid) {
            continue;
        }
        // Tombstoned components cannot receive local SetField commands!
        if matches!(
            after.component_kernel.placement_lifecycle(*old_cid),
            Some(ComponentLifecycleState::Tombstoned) | None
        ) {
            continue;
        }
        let Some(after_comp) = after.component_kernel.generic_component(*old_cid) else {
            continue;
        };
        let before_comp = before.component_kernel.generic_component(*old_cid);
        let (before_val, after_val) = match opt_key {
            None => (
                before_comp.and_then(|c| c.visible_value(fname)),
                after_comp.visible_value(fname),
            ),
            Some(k) => (
                before_comp.and_then(|c| c.visible_map_value(fname, k)),
                after_comp.visible_map_value(fname, k),
            ),
        };
        if before_val == after_val {
            continue;
        }
        let is_table_row = after_comp.definition().type_id == "core.table-row";
        let Some(field_key) =
            remap_field_key(is_table_row, fname, opt_key.as_deref(), &comp_ref_map)
        else {
            continue;
        };
        let value = after_val.cloned().map_or(MarkValue::Clear, MarkValue::Set);
        steps.push(ReapplyStep::SetField {
            component: comp_ref_map[old_cid],
            field: fname.clone(),
            key: field_key,
            value,
        });
    }

    // 6. Texts & marks:
    //    (a) Reconstructed / newly-created texts (not in `seeded.id_map.texts`): emit full visible
    //        runs, inlines, and marks using `ReapplyTextPos::Scalar`.
    let new_texts: Vec<TextId> = text_ref_map
        .keys()
        .copied()
        .filter(|tid| !seeded.id_map.texts.contains_key(tid))
        .collect();
    let after_causal = GraphCausalContext::new(&after.graph);
    for old_tid in new_texts {
        let tref = text_ref_map[&old_tid];
        let Some(after_state) = after.text(old_tid) else {
            continue;
        };
        emit_created_text_steps(after_state, tref, &after_causal, &mut steps)?;
    }

    //    (b) Seeded texts (`old_tid` in `seeded.id_map.texts`) touched by text or mark ops!
    let mut touched_seeded_texts: BTreeSet<TextId> = delta
        .touched_texts
        .iter()
        .copied()
        .filter(|tid| seeded.id_map.texts.contains_key(tid))
        .collect();
    for (tid, _) in &delta.touched_marks {
        if seeded.id_map.texts.contains_key(tid) {
            touched_seeded_texts.insert(*tid);
        }
    }
    for old_tid in touched_seeded_texts {
        if text_owner_is_tombstoned_in(after, old_tid) {
            continue;
        }
        let new_tid = seeded.id_map.texts[&old_tid];
        let tref = ReapplyIdRef::Concrete(*new_tid.as_bytes());
        let before_state = before.text(old_tid);
        let after_state = after.text(old_tid);
        if delta.touched_texts.contains(&old_tid) {
            if let Some(after_state) = after_state {
                emit_seeded_text_diff_steps(
                    before_state,
                    after_state,
                    new_tid,
                    tref,
                    &seeded.id_map,
                    &mut steps,
                )?;
            }
        }
        let touched_keys: Vec<String> = delta
            .touched_marks
            .iter()
            .filter_map(|(t, k)| (*t == old_tid).then_some(k.clone()))
            .collect();
        if !touched_keys.is_empty() {
            if let Some(after_state) = after_state {
                emit_seeded_mark_diff_steps(
                    before,
                    before_state,
                    after_state,
                    &after_causal,
                    new_tid,
                    tref,
                    &seeded.id_map,
                    &touched_keys,
                    &mut steps,
                )?;
            }
        }
    }

    // 7. Comments:
    //    (a) Newly created comments (and comments on reconstructed texts).
    for &old_comment_id in &delta.created_comments {
        let Some(thread) = after.comment(old_comment_id) else {
            continue;
        };
        let old_tid = thread.anchor().start.text_id;
        if text_owner_is_tombstoned_in(after, old_tid) {
            continue;
        }
        let Some(&tref) = text_ref_map.get(&old_tid) else {
            continue;
        };
        let (start_s, end_s) = after.resolve_comment_range(old_comment_id)?;
        let span = map_after_text_span(
            before.text(old_tid),
            after.text(old_tid),
            seeded.id_map.texts.get(&old_tid).copied(),
            &seeded.id_map,
            start_s,
            end_s,
            AnchorAssociation::AfterConcurrent,
            AnchorAssociation::BeforeConcurrent,
        )?;
        let ordered_msgs = after.comment_messages(old_comment_id)?;
        let Some((_, first_msg)) = ordered_msgs.first() else {
            continue;
        };
        let step_index = u32::try_from(steps.len()).map_err(|_| CollabError::InvalidRange)?;
        steps.push(ReapplyStep::CreateComment {
            text: tref,
            span,
            body: first_msg.body.clone(),
            created_by: thread.created_by().clone(),
            quoted_context: thread.quoted_context().map(str::to_owned),
        });
        let cref = ReapplyIdRef::Created {
            step_index,
            slot: 0,
        };
        comment_ref_map.insert(old_comment_id, cref);

        for (_, reply) in ordered_msgs.iter().skip(1) {
            steps.push(ReapplyStep::AppendComment {
                comment: cref,
                body: reply.body.clone(),
                author: reply.author.clone(),
            });
        }
        if thread.status() != CommentStatus::Open {
            steps.push(ReapplyStep::SetCommentStatus {
                comment: cref,
                status: thread.status(),
            });
        }
    }

    //    (b) Replies & status changes on already-seeded comments.
    for (old_comment_id, op_ids) in &delta.appended_comments {
        if delta.created_comments.contains(old_comment_id) {
            continue;
        }
        let Some(&cref) = comment_ref_map.get(old_comment_id) else {
            continue;
        };
        let Some(thread) = after.comment(*old_comment_id) else {
            continue;
        };
        if text_owner_is_tombstoned_in(after, thread.anchor().start.text_id) {
            continue;
        }
        let op_set: BTreeSet<OperationId> = op_ids.iter().copied().collect();
        for (msg_op, msg) in after.comment_messages(*old_comment_id)? {
            if op_set.contains(&msg_op) {
                steps.push(ReapplyStep::AppendComment {
                    comment: cref,
                    body: msg.body,
                    author: msg.author,
                });
            }
        }
    }
    for old_comment_id in &delta.touched_comment_status {
        if delta.created_comments.contains(old_comment_id) {
            continue;
        }
        let Some(&cref) = comment_ref_map.get(old_comment_id) else {
            continue;
        };
        let Some(after_thread) = after.comment(*old_comment_id) else {
            continue;
        };
        if text_owner_is_tombstoned_in(after, after_thread.anchor().start.text_id) {
            continue;
        }
        let before_status = before.comment(*old_comment_id).map(|t| t.status());
        if before_status != Some(after_thread.status()) {
            steps.push(ReapplyStep::SetCommentStatus {
                comment: cref,
                status: after_thread.status(),
            });
        }
    }

    // 8. Deferred `TombstoneComponent` steps (after `SetField`, texts, marks, and comments).
    for cref in deferred_reconstructed_tombstones {
        steps.push(ReapplyStep::TombstoneComponent { component: cref });
    }
    emit_tombstone_placement_reapply_steps(
        before,
        after,
        &seeded.id_map,
        &delta.touched_placements,
        &comp_ref_map,
        &mut steps,
    );

    Ok(SuccessorReapplyPlan {
        plan_format_version: SUCCESSOR_REAPPLY_PLAN_VERSION,
        predecessor_document_id: before.document_id,
        predecessor_scope_id: before.scope_id,
        predecessor_state_hash: seeded.predecessor.predecessor_state_hash,
        successor_document_id,
        successor_scope_id,
        source_change_ids: delta.source_change_ids,
        steps,
        skipped: delta.skipped,
    })
}

fn text_owner_is_tombstoned_in(runtime: &DocumentRuntime, text_id: TextId) -> bool {
    runtime
        .component_kernel
        .owned_text_owner(text_id)
        .is_some_and(|owner| {
            matches!(
                runtime.component_kernel.placement_lifecycle(owner),
                Some(ComponentLifecycleState::Tombstoned) | None
            )
        })
}

fn record_tombstoned_skips(
    after: &DocumentRuntime,
    seeded_ids: &SuccessorIdMap,
    reconstructed: &BTreeSet<ComponentId>,
    delta: &mut TouchedDelta,
) {
    let is_dead_comp = |cid: ComponentId| -> bool {
        if reconstructed.contains(&cid) {
            return false;
        }
        if !seeded_ids.components.contains_key(&cid) {
            return matches!(
                after.component_kernel.placement_lifecycle(cid),
                Some(ComponentLifecycleState::Tombstoned) | None
            );
        }
        matches!(
            after.component_kernel.placement_lifecycle(cid),
            Some(ComponentLifecycleState::Tombstoned) | None
        )
    };

    for (source_index, op_index, _op_id, op) in &delta.op_sources {
        let dead_reason = match op {
            Operation::ComponentSetField(sf) if is_dead_comp(sf.component_id) => Some(format!(
                "component {} is tombstoned in sealed predecessor",
                sf.component_id
            )),
            Operation::ComponentPlacement(cp)
                if !matches!(cp.action, PlacementAction::Tombstone)
                    && is_dead_comp(cp.component_id) =>
            {
                Some(format!(
                    "component {} is tombstoned in sealed predecessor",
                    cp.component_id
                ))
            }
            Operation::TextInsertRun(ins) if text_owner_is_tombstoned_in(after, ins.text_id) => {
                Some(format!(
                    "owner of text {} is tombstoned in sealed predecessor",
                    ins.text_id
                ))
            }
            Operation::TextInsertInline(inl) if text_owner_is_tombstoned_in(after, inl.text_id) => {
                Some(format!(
                    "owner of text {} is tombstoned in sealed predecessor",
                    inl.text_id
                ))
            }
            Operation::TextDeleteAtoms(del) if text_owner_is_tombstoned_in(after, del.text_id) => {
                Some(format!(
                    "owner of text {} is tombstoned in sealed predecessor",
                    del.text_id
                ))
            }
            Operation::TextMarkSpan(m) if text_owner_is_tombstoned_in(after, m.text_id) => {
                Some(format!(
                    "owner of text {} is tombstoned in sealed predecessor",
                    m.text_id
                ))
            }
            Operation::CommentCreate(c)
                if text_owner_is_tombstoned_in(after, c.anchor.start.text_id) =>
            {
                Some(format!(
                    "owner of commented text {} is tombstoned in sealed predecessor",
                    c.anchor.start.text_id
                ))
            }
            Operation::CommentAppendMessage(c)
                if after.comment(c.comment_id).is_none_or(|t| {
                    text_owner_is_tombstoned_in(after, t.anchor().start.text_id)
                }) =>
            {
                Some(format!(
                    "comment {} target is tombstoned in sealed predecessor",
                    c.comment_id
                ))
            }
            Operation::CommentSetStatus(c)
                if after.comment(c.comment_id).is_none_or(|t| {
                    text_owner_is_tombstoned_in(after, t.anchor().start.text_id)
                }) =>
            {
                Some(format!(
                    "comment {} target is tombstoned in sealed predecessor",
                    c.comment_id
                ))
            }
            _ => None,
        };
        if let Some(detail) = dead_reason {
            delta.skipped.push(ReapplySkippedItem {
                source_index: *source_index,
                operation_index: Some(*op_index),
                reason: ReapplySkipReason::TargetTombstoned,
                detail,
            });
        }
    }
}

fn remap_field_key(
    is_table_row: bool,
    field: &str,
    opt_key: Option<&str>,
    comp_ref_map: &BTreeMap<ComponentId, ReapplyIdRef>,
) -> Option<ReapplyFieldKey> {
    match opt_key {
        None => Some(ReapplyFieldKey::None),
        Some(key) if is_table_row && field == "cell_attributes" => {
            let old_col = ComponentId::from_hex(key).ok()?;
            let col_ref = comp_ref_map.get(&old_col).copied()?;
            Some(ReapplyFieldKey::Column(col_ref))
        }
        Some(key) => Some(ReapplyFieldKey::Literal(key.to_owned())),
    }
}

fn remap_placement_target(
    after: &DocumentRuntime,
    target: &PlacementTarget,
    comp_ref_map: &BTreeMap<ComponentId, ReapplyIdRef>,
) -> Option<ReapplyPlacementTarget> {
    match target {
        PlacementTarget::ScopeRoot => Some(ReapplyPlacementTarget::ScopeRoot),
        PlacementTarget::ComponentSlot { parent, slot } => {
            let parent_ref = *comp_ref_map.get(parent)?;
            let parent_comp = after.component_kernel.generic_component(*parent)?;
            let parent_def = after
                .component_kernel
                .registry()
                .definition_by_hash(&parent_comp.definition_hash())?;
            if let Some((_spec, _rule, old_col)) = parent_def.family_of(slot) {
                let key_ref = *comp_ref_map.get(&old_col)?;
                Some(ReapplyPlacementTarget::CellSlot {
                    parent: parent_ref,
                    key: key_ref,
                })
            } else {
                Some(ReapplyPlacementTarget::ComponentSlot {
                    parent: parent_ref,
                    slot: slot.clone(),
                })
            }
        }
    }
}

fn emit_non_tombstone_placement_reapply_steps(
    before: &DocumentRuntime,
    after: &DocumentRuntime,
    seeded_ids: &SuccessorIdMap,
    reconstructed: &BTreeSet<ComponentId>,
    touched_placements: &BTreeSet<ComponentId>,
    comp_ref_map: &BTreeMap<ComponentId, ReapplyIdRef>,
    steps: &mut Vec<ReapplyStep>,
) -> Result<()> {
    // 1. Seeded components that became Detached in `after`.
    for (&old_cid, &_new_cid) in &seeded_ids.components {
        let before_lc = before.component_kernel.placement_lifecycle(old_cid);
        let after_lc = after.component_kernel.placement_lifecycle(old_cid);
        if before_lc == after_lc {
            continue;
        }
        let cref = comp_ref_map[&old_cid];
        if matches!(after_lc, Some(ComponentLifecycleState::Detached))
            && matches!(before_lc, Some(ComponentLifecycleState::Attached { .. }))
        {
            steps.push(ReapplyStep::DetachComponent { component: cref });
        }
    }

    // 2. Top-down BFS over `after` attached tree, emitting `RestoreComponent` for seeded
    //    `Tombstoned` components restored in `after`, `AttachComponent` for reconstructed
    //    components (or seeded `Detached` components newly attached), and `MoveComponent` for
    //    seeded `Attached` components whose target or relative order changed!
    let mut bfs = VecDeque::new();
    reconcile_slot_children(
        before,
        after,
        &PlacementTarget::ScopeRoot,
        reconstructed,
        touched_placements,
        comp_ref_map,
        steps,
        &mut bfs,
    )?;

    while let Some(old_parent) = bfs.pop_front() {
        let Some(parent_comp) = after.component_kernel.generic_component(old_parent) else {
            continue;
        };
        let Some(parent_def) = after
            .component_kernel
            .registry()
            .definition_by_hash(&parent_comp.definition_hash())
        else {
            continue;
        };
        let mut slot_targets: Vec<(bool, PlacementTarget)> = after
            .component_kernel
            .placement_slots_of(old_parent)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| match &t {
                PlacementTarget::ComponentSlot { slot, .. } => {
                    let is_fam = parent_def.family_of(slot).is_some();
                    Some((is_fam, t))
                }
                PlacementTarget::ScopeRoot => None,
            })
            .collect();
        slot_targets.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (_is_fam, target) in slot_targets {
            reconcile_slot_children(
                before,
                after,
                &target,
                reconstructed,
                touched_placements,
                comp_ref_map,
                steps,
                &mut bfs,
            )?;
        }
    }
    Ok(())
}

fn emit_tombstone_placement_reapply_steps(
    before: &DocumentRuntime,
    after: &DocumentRuntime,
    seeded_ids: &SuccessorIdMap,
    touched_placements: &BTreeSet<ComponentId>,
    comp_ref_map: &BTreeMap<ComponentId, ReapplyIdRef>,
    steps: &mut Vec<ReapplyStep>,
) {
    for (&old_cid, &_new_cid) in &seeded_ids.components {
        if !touched_placements.contains(&old_cid) {
            let before_lc = before.component_kernel.placement_lifecycle(old_cid);
            let after_lc = after.component_kernel.placement_lifecycle(old_cid);
            if before_lc == after_lc {
                continue;
            }
        }
        let before_lc = before.component_kernel.placement_lifecycle(old_cid);
        let after_lc = after.component_kernel.placement_lifecycle(old_cid);
        if before_lc == after_lc {
            continue;
        }
        if matches!(after_lc, Some(ComponentLifecycleState::Tombstoned)) {
            steps.push(ReapplyStep::TombstoneComponent {
                component: comp_ref_map[&old_cid],
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn reconcile_slot_children(
    before: &DocumentRuntime,
    after: &DocumentRuntime,
    target: &PlacementTarget,
    reconstructed: &BTreeSet<ComponentId>,
    touched_placements: &BTreeSet<ComponentId>,
    comp_ref_map: &BTreeMap<ComponentId, ReapplyIdRef>,
    steps: &mut Vec<ReapplyStep>,
    bfs: &mut VecDeque<ComponentId>,
) -> Result<()> {
    let after_children = after
        .component_kernel
        .placement_children(target)
        .unwrap_or(&[]);
    if after_children.is_empty() {
        return Ok(());
    }
    for &c in after_children {
        bfs.push_back(c);
    }
    let Some(reapply_target) = remap_placement_target(after, target, comp_ref_map) else {
        return Ok(());
    };
    let before_children = before
        .component_kernel
        .placement_children(target)
        .unwrap_or(&[]);

    // Simulated current list of children already standing in `target` in the successor:
    // those from `before_children` that are still attached in `after_children`!
    let after_set: BTreeSet<ComponentId> = after_children.iter().copied().collect();
    let mut current: Vec<ComponentId> = before_children
        .iter()
        .copied()
        .filter(|c| after_set.contains(c) && !reconstructed.contains(c))
        .collect();

    for (idx, &child) in after_children.iter().enumerate() {
        let Some(&cref) = comp_ref_map.get(&child) else {
            continue;
        };
        let is_new_here = !current.contains(&child);
        let needs_move = !is_new_here
            && (current.get(idx) != Some(&child) || touched_placements.contains(&child));
        if !is_new_here && !needs_move {
            continue;
        }
        if !is_new_here && current.get(idx) == Some(&child) {
            continue;
        }
        current.retain(|&c| c != child);
        let insert_pos = idx.min(current.len());
        let before_ref = match insert_pos.checked_sub(1) {
            Some(prev_i) => ReapplyBlockRef::Component(comp_ref_map[&current[prev_i]]),
            None => ReapplyBlockRef::Start,
        };
        let after_ref = match current.get(insert_pos) {
            Some(&next_c) => ReapplyBlockRef::Component(comp_ref_map[&next_c]),
            None => ReapplyBlockRef::End,
        };
        current.insert(insert_pos, child);

        let before_lc = before.component_kernel.placement_lifecycle(child);
        if !reconstructed.contains(&child)
            && matches!(before_lc, Some(ComponentLifecycleState::Tombstoned))
        {
            steps.push(ReapplyStep::RestoreComponent {
                component: cref,
                target: reapply_target.clone(),
                before: before_ref,
                after: after_ref,
            });
        } else if reconstructed.contains(&child)
            || matches!(before_lc, Some(ComponentLifecycleState::Detached) | None)
        {
            steps.push(ReapplyStep::AttachComponent {
                component: cref,
                target: reapply_target.clone(),
                before: before_ref,
                after: after_ref,
            });
        } else {
            steps.push(ReapplyStep::MoveComponent {
                component: cref,
                target: reapply_target.clone(),
                before: before_ref,
                after: after_ref,
            });
        }
    }
    Ok(())
}

fn emit_created_text_steps(
    after_state: &ProductionTextState,
    tref: ReapplyIdRef,
    causal: &GraphCausalContext<'_>,
    steps: &mut Vec<ReapplyStep>,
) -> Result<()> {
    let visible = after_state.visible_text();
    let chars: Vec<char> = visible.chars().collect();
    let inlines: Vec<(usize, InlineKind, CanonicalValue)> = after_state
        .inline_atoms()
        .into_iter()
        .filter_map(|a| a.visible_scalar_index.map(|i| (i, a.kind, a.value)))
        .collect();
    let mut cursor = 0usize;
    for (inline_idx, kind, value) in inlines {
        if cursor < inline_idx {
            emit_scalar_text_chunks(tref, &chars[cursor..inline_idx], cursor, steps);
        }
        steps.push(ReapplyStep::InsertInline {
            text: tref,
            pos: ReapplyTextPos::Scalar(inline_idx),
            kind,
            value,
        });
        cursor = inline_idx + 1;
    }
    if cursor < chars.len() {
        emit_scalar_text_chunks(tref, &chars[cursor..], cursor, steps);
    }

    let mark_keys: BTreeSet<String> = after_state
        .marks()
        .iter()
        .map(|m| m.span.key.clone())
        .collect();
    for key in mark_keys {
        for (start_s, end_s, val, start_assoc, end_assoc) in
            after_state.projected_mark_spans_with_associations(&key, causal)
        {
            let (mode, _, _) = classify_mark_boundary(start_assoc, end_assoc);
            steps.push(ReapplyStep::SetMark {
                text: tref,
                span: ReapplyTextSpan {
                    start: ReapplyTextPos::Scalar(start_s),
                    end: ReapplyTextPos::Scalar(end_s),
                },
                key: key.clone(),
                value: val,
                boundary_mode: mode,
            });
        }
    }
    Ok(())
}

fn emit_scalar_text_chunks(
    tref: ReapplyIdRef,
    chars: &[char],
    mut pos_scalar: usize,
    steps: &mut Vec<ReapplyStep>,
) {
    let mut chunk = String::new();
    let mut count = 0usize;
    for &ch in chars {
        if !chunk.is_empty() && chunk.len() + ch.len_utf8() > MAX_INSERT_RUN_BYTES_V1 {
            steps.push(ReapplyStep::InsertText {
                text: tref,
                pos: ReapplyTextPos::Scalar(pos_scalar),
                content: std::mem::take(&mut chunk),
            });
            pos_scalar += count;
            count = 0;
        }
        chunk.push(ch);
        count += 1;
    }
    if !chunk.is_empty() {
        steps.push(ReapplyStep::InsertText {
            text: tref,
            pos: ReapplyTextPos::Scalar(pos_scalar),
            content: chunk,
        });
    }
}

fn visible_atoms_of(state: Option<&ProductionTextState>) -> Result<Vec<AtomId>> {
    let Some(state) = state else {
        return Ok(Vec::new());
    };
    let len = state.scalar_len();
    if len == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(len);
    for interval in state.visible_pieces(0, len)? {
        for offset in interval.start_scalar..interval.start_scalar + interval.scalar_count {
            out.push(AtomId::new(interval.run_id, offset));
        }
    }
    Ok(out)
}

#[derive(Clone)]
enum GapInsertionPiece {
    Text {
        intra_gap_offset: usize,
        content: String,
    },
    Inline {
        intra_gap_offset: usize,
        kind: InlineKind,
        value: CanonicalValue,
    },
}

fn emit_seeded_text_diff_steps(
    before_state: Option<&ProductionTextState>,
    after_state: &ProductionTextState,
    new_text_id: TextId,
    tref: ReapplyIdRef,
    id_map: &SuccessorIdMap,
    steps: &mut Vec<ReapplyStep>,
) -> Result<()> {
    let before_atoms = visible_atoms_of(before_state)?;
    let before_len = before_atoms.len();
    let before_index_by_atom: BTreeMap<AtomId, usize> = before_atoms
        .iter()
        .copied()
        .enumerate()
        .map(|(i, a)| (a, i))
        .collect();

    let after_atoms = visible_atoms_of(Some(after_state))?;
    let after_chars: Vec<char> = after_state.visible_text().chars().collect();
    let after_inlines: BTreeMap<usize, (InlineKind, CanonicalValue)> = after_state
        .inline_atoms()
        .into_iter()
        .filter_map(|a| a.visible_scalar_index.map(|i| (i, (a.kind, a.value))))
        .collect();

    let mut surviving_seed = vec![false; before_len];
    let mut insertions_by_gap: BTreeMap<usize, Vec<GapInsertionPiece>> = BTreeMap::new();
    let mut current_seed_gap = 0usize;
    let mut current_offset_in_gap = 0usize;

    for (after_idx, &atom) in after_atoms.iter().enumerate() {
        if let Some(&seed_idx) = before_index_by_atom.get(&atom) {
            surviving_seed[seed_idx] = true;
            current_seed_gap = seed_idx + 1;
            current_offset_in_gap = 0;
        } else {
            let entry = insertions_by_gap.entry(current_seed_gap).or_default();
            if let Some((kind, value)) = after_inlines.get(&after_idx) {
                entry.push(GapInsertionPiece::Inline {
                    intra_gap_offset: current_offset_in_gap,
                    kind: *kind,
                    value: value.clone(),
                });
            } else {
                let ch = after_chars[after_idx];
                match entry.last_mut() {
                    Some(GapInsertionPiece::Text { content: buf, .. })
                        if buf.len() + ch.len_utf8() <= MAX_INSERT_RUN_BYTES_V1 =>
                    {
                        buf.push(ch);
                    }
                    _ => entry.push(GapInsertionPiece::Text {
                        intra_gap_offset: current_offset_in_gap,
                        content: ch.to_string(),
                    }),
                }
            }
            current_offset_in_gap += 1;
        }
    }

    // 1. Emit deletions of contiguous non-surviving seed ranges in descending order!
    let mut deleted_ranges: Vec<(usize, usize)> = Vec::new();
    let mut idx = 0usize;
    while idx < before_len {
        if !surviving_seed[idx] {
            let start = idx;
            while idx < before_len && !surviving_seed[idx] {
                idx += 1;
            }
            deleted_ranges.push((start, idx));
        } else {
            idx += 1;
        }
    }
    for (del_start, del_end) in deleted_ranges.into_iter().rev() {
        let start_anchor =
            id_map.seed_anchor_at(new_text_id, del_start, AnchorAssociation::AfterConcurrent)?;
        let end_anchor =
            id_map.seed_anchor_at(new_text_id, del_end, AnchorAssociation::BeforeConcurrent)?;
        steps.push(ReapplyStep::DeleteText {
            text: tref,
            span: ReapplyTextSpan {
                start: ReapplyTextPos::SeedAnchor {
                    intra_gap_offset: 0,
                    anchor_cbor: encode_text_anchor_v1(&start_anchor)?,
                },
                end: ReapplyTextPos::SeedAnchor {
                    intra_gap_offset: 0,
                    anchor_cbor: encode_text_anchor_v1(&end_anchor)?,
                },
            },
        });
    }

    // 2. Emit insertions at each `seed_gap` in ascending gap order using stateless `intra_gap_offset`
    //    relative to `BeforeConcurrent(seed_gap)`!
    for (seed_gap, pieces) in insertions_by_gap {
        let anchor =
            id_map.seed_anchor_at(new_text_id, seed_gap, AnchorAssociation::BeforeConcurrent)?;
        let anchor_cbor = encode_text_anchor_v1(&anchor)?;
        for piece in pieces {
            match piece {
                GapInsertionPiece::Text {
                    intra_gap_offset,
                    content,
                } => {
                    steps.push(ReapplyStep::InsertText {
                        text: tref,
                        pos: ReapplyTextPos::SeedAnchor {
                            intra_gap_offset,
                            anchor_cbor: anchor_cbor.clone(),
                        },
                        content,
                    });
                }
                GapInsertionPiece::Inline {
                    intra_gap_offset,
                    kind,
                    value,
                } => {
                    steps.push(ReapplyStep::InsertInline {
                        text: tref,
                        pos: ReapplyTextPos::SeedAnchor {
                            intra_gap_offset,
                            anchor_cbor: anchor_cbor.clone(),
                        },
                        kind,
                        value,
                    });
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_seeded_mark_diff_steps(
    before_rt: &DocumentRuntime,
    before_state: Option<&ProductionTextState>,
    after_state: &ProductionTextState,
    after_causal: &GraphCausalContext<'_>,
    new_text_id: TextId,
    tref: ReapplyIdRef,
    id_map: &SuccessorIdMap,
    touched_keys: &[String],
    steps: &mut Vec<ReapplyStep>,
) -> Result<()> {
    let before_causal = GraphCausalContext::new(&before_rt.graph);
    for key in touched_keys {
        let before_spans = before_state
            .map(|s| s.projected_mark_spans_with_associations(key, &before_causal))
            .unwrap_or_default();
        let after_spans = after_state.projected_mark_spans_with_associations(key, after_causal);
        if before_spans == after_spans {
            continue;
        }
        // Clear any pre-existing mark coverage on `[0, seed_len)` if `before_spans` was non-empty,
        // then apply the active `after_spans` so net Set + Clear changes converge cleanly!
        let seed_len = before_state.map_or(0, ProductionTextState::scalar_len);
        if !before_spans.is_empty() && seed_len > 0 {
            let s_anc =
                id_map.seed_anchor_at(new_text_id, 0, AnchorAssociation::AfterConcurrent)?;
            let e_anc = id_map.seed_anchor_at(
                new_text_id,
                seed_len,
                AnchorAssociation::BeforeConcurrent,
            )?;
            steps.push(ReapplyStep::ClearMark {
                text: tref,
                span: ReapplyTextSpan {
                    start: ReapplyTextPos::SeedAnchor {
                        intra_gap_offset: 0,
                        anchor_cbor: encode_text_anchor_v1(&s_anc)?,
                    },
                    end: ReapplyTextPos::SeedAnchor {
                        intra_gap_offset: 0,
                        anchor_cbor: encode_text_anchor_v1(&e_anc)?,
                    },
                },
                key: key.clone(),
                boundary_mode: MarkBoundaryMode::Fixed,
            });
        }
        for (start_s, end_s, val, start_assoc, end_assoc) in after_spans {
            let span = map_after_text_span(
                before_state,
                Some(after_state),
                Some(new_text_id),
                id_map,
                start_s,
                end_s,
                start_assoc,
                end_assoc,
            )?;
            let (mode, _, _) = classify_mark_boundary(start_assoc, end_assoc);
            steps.push(ReapplyStep::SetMark {
                text: tref,
                span,
                key: key.clone(),
                value: val,
                boundary_mode: mode,
            });
        }
    }
    Ok(())
}

/// Maps a `[start_after, end_after)` scalar span in `after_state` either to `SeedAnchor`s (when
/// `new_text_id` is a seeded text) or `Scalar` indices (when `new_text_id` is `None`, i.e. a
/// newly-created/reconstructed text).
#[allow(clippy::too_many_arguments)]
fn map_after_text_span(
    before_state: Option<&ProductionTextState>,
    after_state: Option<&ProductionTextState>,
    new_text_id: Option<TextId>,
    id_map: &SuccessorIdMap,
    start_after: usize,
    end_after: usize,
    start_assoc: AnchorAssociation,
    end_assoc: AnchorAssociation,
) -> Result<ReapplyTextSpan> {
    let Some(new_tid) = new_text_id else {
        return Ok(ReapplyTextSpan {
            start: ReapplyTextPos::Scalar(start_after),
            end: ReapplyTextPos::Scalar(end_after),
        });
    };
    let before_atoms = visible_atoms_of(before_state)?;
    let before_len = before_atoms.len();
    let before_index: BTreeMap<AtomId, usize> = before_atoms
        .iter()
        .copied()
        .enumerate()
        .map(|(i, a)| (a, i))
        .collect();
    let after_atoms = visible_atoms_of(after_state)?;

    // Track for each `after_idx` either `Ok(seed_idx)` (surviving seed atom) or
    // `Err((seed_gap, offset_in_gap))` (newly inserted atom in `seed_gap`).
    let mut mapping: Vec<std::result::Result<usize, (usize, usize)>> =
        Vec::with_capacity(after_atoms.len());
    let mut current_gap = 0usize;
    let mut current_offset_in_gap = 0usize;
    for atom in &after_atoms {
        if let Some(&s_idx) = before_index.get(atom) {
            mapping.push(Ok(s_idx));
            current_gap = s_idx + 1;
            current_offset_in_gap = 0;
        } else {
            mapping.push(Err((current_gap, current_offset_in_gap)));
            current_offset_in_gap += 1;
        }
    }

    let (start_offset, start_anchor) = match mapping.get(start_after).copied() {
        Some(Ok(seed_idx)) => (0, id_map.seed_anchor_at(new_tid, seed_idx, start_assoc)?),
        Some(Err((seed_gap, off))) => (
            off,
            id_map.seed_anchor_at(new_tid, seed_gap, AnchorAssociation::BeforeConcurrent)?,
        ),
        None => match mapping.last().copied() {
            Some(Ok(seed_idx)) => (
                0,
                id_map.seed_anchor_at(new_tid, seed_idx + 1, start_assoc)?,
            ),
            Some(Err((seed_gap, off))) => (
                off + 1,
                id_map.seed_anchor_at(new_tid, seed_gap, AnchorAssociation::BeforeConcurrent)?,
            ),
            None => (0, id_map.seed_anchor_at(new_tid, before_len, start_assoc)?),
        },
    };
    let (end_offset, end_anchor) = if end_after == 0 {
        (0, id_map.seed_anchor_at(new_tid, 0, end_assoc)?)
    } else {
        match mapping
            .get(end_after - 1)
            .copied()
            .or_else(|| mapping.last().copied())
        {
            Some(Ok(seed_idx)) => (0, id_map.seed_anchor_at(new_tid, seed_idx + 1, end_assoc)?),
            Some(Err((seed_gap, off))) => (
                off + 1,
                id_map.seed_anchor_at(new_tid, seed_gap, AnchorAssociation::BeforeConcurrent)?,
            ),
            None => (0, id_map.seed_anchor_at(new_tid, before_len, end_assoc)?),
        }
    };

    Ok(ReapplyTextSpan {
        start: ReapplyTextPos::SeedAnchor {
            intra_gap_offset: start_offset,
            anchor_cbor: encode_text_anchor_v1(&start_anchor)?,
        },
        end: ReapplyTextPos::SeedAnchor {
            intra_gap_offset: end_offset,
            anchor_cbor: encode_text_anchor_v1(&end_anchor)?,
        },
    })
}

// ============================================================================
// Successor Plan Execution on `DocumentRuntime`
// ============================================================================

#[derive(Default)]
struct PlanResolutionState {
    created_steps: BTreeMap<(u32, u32), CreatedIdentity>,
}

impl PlanResolutionState {
    fn resolve_component(&self, r: ReapplyIdRef) -> Result<ComponentId> {
        match r {
            ReapplyIdRef::Concrete(bytes) => Ok(ComponentId::from_bytes(bytes)),
            ReapplyIdRef::Created { step_index, slot } => {
                match self.created_steps.get(&(step_index, slot)) {
                    Some(CreatedIdentity::Component(id)) => Ok(*id),
                    _ => Err(CollabError::InvalidRange),
                }
            }
        }
    }

    fn resolve_text(&self, r: ReapplyIdRef) -> Result<TextId> {
        match r {
            ReapplyIdRef::Concrete(bytes) => Ok(TextId::from_bytes(bytes)),
            ReapplyIdRef::Created { step_index, slot } => {
                match self.created_steps.get(&(step_index, slot)) {
                    Some(CreatedIdentity::Text(id) | CreatedIdentity::RootText(id)) => Ok(*id),
                    _ => Err(CollabError::InvalidRange),
                }
            }
        }
    }

    fn resolve_comment(&self, r: ReapplyIdRef) -> Result<CommentId> {
        match r {
            ReapplyIdRef::Concrete(bytes) => Ok(CommentId::from_bytes(bytes)),
            ReapplyIdRef::Created { step_index, slot } => {
                match self.created_steps.get(&(step_index, slot)) {
                    Some(CreatedIdentity::Comment(id)) => Ok(*id),
                    _ => Err(CollabError::InvalidRange),
                }
            }
        }
    }

    fn resolve_block_ref(&self, b: ReapplyBlockRef) -> Result<BlockRef> {
        match b {
            ReapplyBlockRef::Start => Ok(BlockRef::Start),
            ReapplyBlockRef::End => Ok(BlockRef::End),
            ReapplyBlockRef::Component(r) => Ok(BlockRef::Component(self.resolve_component(r)?)),
        }
    }

    fn resolve_placement_target(&self, t: &ReapplyPlacementTarget) -> Result<PlacementTarget> {
        match t {
            ReapplyPlacementTarget::ScopeRoot => Ok(PlacementTarget::ScopeRoot),
            ReapplyPlacementTarget::ComponentSlot { parent, slot } => {
                Ok(PlacementTarget::ComponentSlot {
                    parent: self.resolve_component(*parent)?,
                    slot: slot.clone(),
                })
            }
            ReapplyPlacementTarget::CellSlot { parent, key } => {
                let parent_id = self.resolve_component(*parent)?;
                let col_id = self.resolve_component(*key)?;
                Ok(PlacementTarget::ComponentSlot {
                    parent: parent_id,
                    slot: format!("{SLOT_FAMILY_PREFIX}:{}", col_id.to_hex()),
                })
            }
        }
    }

    fn resolve_pos(
        &self,
        state: &ProductionTextState,
        text_id: TextId,
        pos: &ReapplyTextPos,
    ) -> Result<usize> {
        let len = state.scalar_len();
        match pos {
            ReapplyTextPos::Scalar(s) => {
                if *s > len {
                    Err(CollabError::InvalidRange)
                } else {
                    Ok(*s)
                }
            }
            ReapplyTextPos::SeedAnchor {
                intra_gap_offset,
                anchor_cbor,
            } => {
                let anchor = decode_text_anchor(1, anchor_cbor)?;
                if anchor.text_id != text_id {
                    return Err(CollabError::InvalidAnchor);
                }
                match state
                    .validate_anchor(&anchor)
                    .and_then(|()| state.resolve_anchor_scalar(&anchor))
                {
                    Ok(base) => Ok(base.saturating_add(*intra_gap_offset).min(len)),
                    Err(_) => Ok((*intra_gap_offset).min(len)),
                }
            }
        }
    }
}

fn estimate_reapply_step_bytes(step: &ReapplyStep) -> usize {
    match step {
        ReapplyStep::InsertText { content, .. } => content.len() + 128,
        ReapplyStep::InsertInline { value, .. } => estimate_canonical_value_bytes(value) + 128,
        ReapplyStep::SetMark { key, value, .. } => {
            key.len() + estimate_canonical_value_bytes(value) + 160
        }
        ReapplyStep::CreateComponent { initial_fields, .. } => {
            initial_fields
                .iter()
                .map(|(k, v)| k.len() + estimate_canonical_value_bytes(v) + 8)
                .sum::<usize>()
                + 256
        }
        ReapplyStep::SetField { field, value, .. } => {
            field.len()
                + match value {
                    MarkValue::Clear => 4,
                    MarkValue::Set(v) => estimate_canonical_value_bytes(v),
                }
                + 96
        }
        ReapplyStep::AppendRegistryDefinitions { definitions } => {
            definitions
                .iter()
                .map(estimate_canonical_value_bytes)
                .sum::<usize>()
                + 64
        }
        ReapplyStep::CreateComment { body, .. } | ReapplyStep::AppendComment { body, .. } => {
            body.len() + 192
        }
        _ => 128,
    }
}

fn partition_plan_chunks(steps: &[ReapplyStep]) -> Vec<(usize, usize)> {
    if steps.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut count = 0usize;
    let mut approx_bytes = 0usize;
    for (idx, step) in steps.iter().enumerate() {
        let sb = estimate_reapply_step_bytes(step);
        if count > 0
            && (count >= MAX_PLAN_STEPS_PER_CHUNK || approx_bytes + sb > PLAN_STEP_SOFT_BYTES)
        {
            chunks.push((start, idx));
            start = idx;
            count = 0;
            approx_bytes = 0;
        }
        count += 1;
        approx_bytes += sb;
    }
    if start < steps.len() {
        chunks.push((start, steps.len()));
    }
    chunks
}

impl DocumentRuntime {
    /// Executes a `SuccessorReapplyPlan` against this successor runtime, grouping `< 512` steps
    /// into a single atomic transaction (and chunking larger plans at `512` operations / `512 KiB`).
    pub fn apply_reapply_plan(
        &mut self,
        plan: &SuccessorReapplyPlan,
        metadata: TransactionMetadata,
    ) -> Result<Vec<CommitResult>> {
        let deferred = self.apply_reapply_plan_deferred_hash(plan, metadata)?;
        if deferred.is_empty() {
            return Ok(Vec::new());
        }
        let final_hash = self.state_hash()?;
        let last_idx = deferred.len() - 1;
        let mut out = Vec::with_capacity(deferred.len());
        for (idx, item) in deferred.into_iter().enumerate() {
            let hash = if idx == last_idx {
                final_hash
            } else {
                // Multi-chunk (> 512 steps) plans report the authoritative hash on each chunk; compute
                // from the final state or per-chunk when needed.
                final_hash
            };
            out.push(item.with_state_hash(hash));
        }
        Ok(out)
    }

    /// Deferred-hash variant of [`Self::apply_reapply_plan`].
    pub fn apply_reapply_plan_deferred_hash(
        &mut self,
        plan: &SuccessorReapplyPlan,
        metadata: TransactionMetadata,
    ) -> Result<Vec<DeferredCommitResult>> {
        self.apply_reapply_plan_gated_deferred_hash::<std::convert::Infallible>(
            plan,
            metadata,
            BudgetLimit::LocalReserve,
            false,
            |_| Ok(()),
        )
        .map_err(|err| match err {
            StagedCommitError::Runtime(e) => e,
            StagedCommitError::ConflictingDefinitions => {
                CollabError::ComponentKernel(ComponentKernelError::ComponentDefinitionConflict)
            }
            StagedCommitError::Persist(never) => match never {},
        })
    }

    /// Persist-before-install gated variant of [`Self::apply_reapply_plan`], for `RelayRoom` thin
    /// sessions (`RM10b`) and durable hosts. Multi-chunk (`> 512` steps / `> 450 KiB`) plans stage
    /// every chunk on an `O(1)` runtime clone first, invoke `persist_batch` once atomically over
    /// all committed `ChangeRecord`s, and install the staged state into `*self` only after
    /// `persist_batch` returns `Ok(())`.
    pub fn apply_reapply_plan_gated_deferred_hash<E>(
        &mut self,
        plan: &SuccessorReapplyPlan,
        metadata: TransactionMetadata,
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist_batch: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<Vec<DeferredCommitResult>, StagedCommitError<E>> {
        self.ensure_not_sealed()
            .map_err(StagedCommitError::Runtime)?;
        if plan.plan_format_version != SUCCESSOR_REAPPLY_PLAN_VERSION {
            return Err(StagedCommitError::Runtime(CollabError::Structural(
                format!(
                    "unsupported successor-reapply-plan version {}",
                    plan.plan_format_version
                ),
            )));
        }
        if self.document_id != plan.successor_document_id
            || self.scope_id != plan.successor_scope_id
        {
            return Err(StagedCommitError::Runtime(CollabError::InvalidRange));
        }
        if (plan.predecessor_document_id, plan.predecessor_scope_id)
            == (plan.successor_document_id, plan.successor_scope_id)
        {
            return Err(StagedCommitError::Runtime(CollabError::InvalidRange));
        }
        let chunks = partition_plan_chunks(&plan.steps);
        if chunks.is_empty() {
            return Ok(Vec::new());
        }

        // Group multi-chunk plans under a shared undo_group when undoable and none was supplied.
        let effective_meta =
            if chunks.len() > 1 && metadata.undoable && metadata.undo_group.is_none() {
                TransactionMetadata {
                    undo_group: Some(format!("reapply-{}", plan.predecessor_state_hash.to_hex())),
                    ..metadata
                }
            } else {
                metadata
            };

        if chunks.len() == 1 {
            let (start_step, end_step) = chunks[0];
            let mut resolver = PlanResolutionState::default();
            let handle_before = self.next_transaction_handle;
            let handle = self
                .begin_transaction_with_budget(effective_meta, budget_limit)
                .map_err(StagedCommitError::Runtime)?;
            for (offset, step) in plan.steps[start_step..end_step].iter().enumerate() {
                let step_index = (start_step + offset) as u32;
                if let Err(err) = self.execute_reapply_step(handle, step_index, step, &mut resolver)
                {
                    let _ = self.abort(handle);
                    self.next_transaction_handle = handle_before;
                    return Err(StagedCommitError::Runtime(err));
                }
            }
            if self
                .open_transactions
                .get(&handle)
                .is_some_and(|tx| tx.operations.is_empty())
            {
                let _ = self.abort(handle);
                self.next_transaction_handle = handle_before;
                return Ok(Vec::new());
            }
            let mut persist_opt = Some(persist_batch);
            return match self.commit_transaction_gated(
                handle,
                refuse_conflicting_definitions,
                |record| {
                    let f = persist_opt
                        .take()
                        .expect("commit_transaction_gated invokes persist at most once");
                    f(std::slice::from_ref(record))
                },
            ) {
                Ok(committed) => Ok(vec![committed]),
                Err(err) => {
                    let _ = self.abort(handle);
                    self.next_transaction_handle = handle_before;
                    Err(err)
                }
            };
        }

        let mut candidate = self.clone();
        let mut resolver = PlanResolutionState::default();
        let mut results = Vec::with_capacity(chunks.len());
        let mut records: Vec<Arc<ChangeRecord>> = Vec::with_capacity(chunks.len());
        for (start_step, end_step) in chunks {
            let handle_before = candidate.next_transaction_handle;
            let handle = candidate
                .begin_transaction_with_budget(effective_meta.clone(), budget_limit)
                .map_err(StagedCommitError::Runtime)?;
            for (offset, step) in plan.steps[start_step..end_step].iter().enumerate() {
                let step_index = (start_step + offset) as u32;
                if let Err(err) =
                    candidate.execute_reapply_step(handle, step_index, step, &mut resolver)
                {
                    let _ = candidate.abort(handle);
                    return Err(StagedCommitError::Runtime(err));
                }
            }
            if candidate
                .open_transactions
                .get(&handle)
                .is_some_and(|tx| tx.operations.is_empty())
            {
                let _ = candidate.abort(handle);
                candidate.next_transaction_handle = handle_before;
                continue;
            }
            let mut chunk_record: Option<Arc<ChangeRecord>> = None;
            match candidate.commit_transaction_gated::<std::convert::Infallible>(
                handle,
                refuse_conflicting_definitions,
                |record| {
                    chunk_record = Some(Arc::clone(record));
                    Ok(())
                },
            ) {
                Ok(committed) => {
                    records.push(chunk_record.expect("committed chunk must emit ChangeRecord"));
                    results.push(committed);
                }
                Err(StagedCommitError::Runtime(err)) => {
                    let _ = candidate.abort(handle);
                    return Err(StagedCommitError::Runtime(err));
                }
                Err(StagedCommitError::ConflictingDefinitions) => {
                    let _ = candidate.abort(handle);
                    return Err(StagedCommitError::ConflictingDefinitions);
                }
                Err(StagedCommitError::Persist(never)) => match never {},
            }
        }
        if records.is_empty() {
            return Ok(Vec::new());
        }
        persist_batch(&records).map_err(StagedCommitError::Persist)?;
        *self = candidate;
        let _ = (
            encode,
            encoded_size,
            KernelStateHash::from_bytes,
            TransactionId::from_bytes,
        );
        Ok(results)
    }

    fn text_in_open_tx(
        &self,
        handle: TransactionHandle,
        text_id: TextId,
    ) -> Result<&ProductionTextState> {
        self.open_transactions
            .get(&handle)
            .and_then(|tx| tx.stage.texts.entries.get(&text_id))
            .or_else(|| self.texts.as_map().get(&text_id))
            .map(|e| &**e)
            .ok_or(CollabError::InvalidRange)
    }

    fn execute_reapply_step(
        &mut self,
        handle: TransactionHandle,
        step_index: u32,
        step: &ReapplyStep,
        resolver: &mut PlanResolutionState,
    ) -> Result<()> {
        let cmd = match step {
            ReapplyStep::InsertText { text, pos, content } => {
                let text_id = resolver.resolve_text(*text)?;
                let scalar_index = {
                    let state = self.text_in_open_tx(handle, text_id)?;
                    resolver.resolve_pos(state, text_id, pos)?
                };
                Command::InsertText {
                    text_id,
                    scalar_index,
                    text: content.clone(),
                }
            }
            ReapplyStep::DeleteText { text, span } => {
                let text_id = resolver.resolve_text(*text)?;
                let (start_scalar, end_scalar) = {
                    let state = self.text_in_open_tx(handle, text_id)?;
                    let s = resolver.resolve_pos(state, text_id, &span.start)?;
                    let e = resolver.resolve_pos(state, text_id, &span.end)?;
                    (s, e)
                };
                if start_scalar >= end_scalar {
                    return Ok(());
                }
                Command::DeleteText {
                    text_id,
                    start_scalar,
                    end_scalar,
                }
            }
            ReapplyStep::SetMark {
                text,
                span,
                key,
                value,
                boundary_mode,
            } => {
                let text_id = resolver.resolve_text(*text)?;
                let (start_scalar, end_scalar) = {
                    let state = self.text_in_open_tx(handle, text_id)?;
                    let s = resolver.resolve_pos(state, text_id, &span.start)?;
                    let e = resolver.resolve_pos(state, text_id, &span.end)?;
                    (s, e)
                };
                if start_scalar >= end_scalar {
                    return Ok(());
                }
                Command::SetMark {
                    text_id,
                    start_scalar,
                    end_scalar,
                    key: key.clone(),
                    value: value.clone(),
                    boundary_mode: *boundary_mode,
                }
            }
            ReapplyStep::ClearMark {
                text,
                span,
                key,
                boundary_mode,
            } => {
                let text_id = resolver.resolve_text(*text)?;
                let (start_scalar, end_scalar) = {
                    let state = self.text_in_open_tx(handle, text_id)?;
                    let s = resolver.resolve_pos(state, text_id, &span.start)?;
                    let e = resolver.resolve_pos(state, text_id, &span.end)?;
                    (s, e)
                };
                if start_scalar >= end_scalar {
                    return Ok(());
                }
                Command::ClearMark {
                    text_id,
                    start_scalar,
                    end_scalar,
                    key: key.clone(),
                    boundary_mode: *boundary_mode,
                }
            }
            ReapplyStep::CreateComment {
                text,
                span,
                body,
                created_by,
                quoted_context,
            } => {
                let text_id = resolver.resolve_text(*text)?;
                let (start_scalar, end_scalar) = {
                    let state = self.text_in_open_tx(handle, text_id)?;
                    let len = state.scalar_len();
                    let s = resolver.resolve_pos(state, text_id, &span.start)?;
                    let mut e = resolver.resolve_pos(state, text_id, &span.end)?;
                    if e <= s && s < len {
                        e = s + 1;
                    }
                    (s, e)
                };
                Command::CreateTextComment {
                    text_id,
                    start_scalar,
                    end_scalar,
                    body: body.clone(),
                    created_by: created_by.clone(),
                    quoted_context: quoted_context.clone(),
                }
            }
            ReapplyStep::CreateComponent {
                definition,
                initial_fields,
                references,
            } => {
                let mut resolved_refs = BTreeMap::new();
                for (fname, r) in references {
                    resolved_refs.insert(
                        fname.clone(),
                        ComponentReference {
                            target_scope: r.target_scope,
                            target_component: resolver.resolve_component(r.target_component)?,
                        },
                    );
                }
                Command::CreateComponent {
                    definition: definition.clone(),
                    initial_fields: initial_fields.clone(),
                    references: resolved_refs,
                }
            }
            ReapplyStep::SetField {
                component,
                field,
                key,
                value,
            } => {
                let component_id = resolver.resolve_component(*component)?;
                let resolved_key = match key {
                    ReapplyFieldKey::None => None,
                    ReapplyFieldKey::Literal(s) => Some(s.clone()),
                    ReapplyFieldKey::Column(col_ref) => {
                        Some(resolver.resolve_component(*col_ref)?.to_hex())
                    }
                };
                Command::SetField {
                    component_id,
                    field: field.clone(),
                    key: resolved_key,
                    value: value.clone(),
                }
            }
            ReapplyStep::AppendRegistryDefinitions { definitions } => {
                Command::AppendRegistryDefinitions {
                    definitions: definitions.clone(),
                }
            }
            ReapplyStep::AttachComponent {
                component,
                target,
                before,
                after,
            } => Command::AttachComponent {
                component_id: resolver.resolve_component(*component)?,
                target: resolver.resolve_placement_target(target)?,
                before: resolver.resolve_block_ref(*before)?,
                after: resolver.resolve_block_ref(*after)?,
            },
            ReapplyStep::MoveComponent {
                component,
                target,
                before,
                after,
            } => Command::MoveComponent {
                component_id: resolver.resolve_component(*component)?,
                target: resolver.resolve_placement_target(target)?,
                before: resolver.resolve_block_ref(*before)?,
                after: resolver.resolve_block_ref(*after)?,
            },
            ReapplyStep::DetachComponent { component } => Command::DetachComponent {
                component_id: resolver.resolve_component(*component)?,
            },
            ReapplyStep::TombstoneComponent { component } => Command::TombstoneComponent {
                component_id: resolver.resolve_component(*component)?,
            },
            ReapplyStep::RestoreComponent {
                component,
                target,
                before,
                after,
            } => Command::RestoreComponent {
                component_id: resolver.resolve_component(*component)?,
                target: resolver.resolve_placement_target(target)?,
                before: resolver.resolve_block_ref(*before)?,
                after: resolver.resolve_block_ref(*after)?,
            },
            ReapplyStep::CreateRootText => Command::CreateRootText,
            ReapplyStep::InsertInline {
                text,
                pos,
                kind,
                value,
            } => {
                let text_id = resolver.resolve_text(*text)?;
                let scalar_index = {
                    let state = self.text_in_open_tx(handle, text_id)?;
                    resolver.resolve_pos(state, text_id, pos)?
                };
                Command::InsertInline {
                    text_id,
                    scalar_index,
                    kind: *kind,
                    value: value.clone(),
                }
            }
            ReapplyStep::AppendComment {
                comment,
                body,
                author,
            } => Command::AppendComment {
                comment_id: resolver.resolve_comment(*comment)?,
                body: body.clone(),
                author: author.clone(),
            },
            ReapplyStep::SetCommentStatus { comment, status } => Command::SetCommentStatus {
                comment_id: resolver.resolve_comment(*comment)?,
                status: *status,
            },
        };

        let res = self.execute(handle, cmd)?;
        for (slot, id) in res.created.into_iter().enumerate() {
            resolver.created_steps.insert((step_index, slot as u32), id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod checkpoint_restore_seed_tests {
    use super::*;
    use collab_history::{
        decode_checkpoint_restore_extension, decode_lineage_extension, ChangeRecord,
        CheckpointRestoreExtension,
    };
    use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
    use collab_types::{
        AuthoringPrivileges, BlockRef, DefinitionKey, PinnedDefinitionKey, PlacementTarget,
        ScopePolicyV1, ScopeRootPolicy, TransactionMetadata,
    };
    use std::collections::BTreeMap;

    #[test]
    fn seed_successor_from_snapshot_with_restore_metadata_preserves_policy_lineage_and_id_map() {
        let pred_doc = DocumentId::from_bytes([0x10; 16]);
        let pred_scope = ScopeId::from_bytes([0x11; 16]);
        let succ_doc = DocumentId::from_bytes([0x10; 16]);
        let succ_scope = ScopeId::from_bytes([0x12; 16]);
        let author = ActorId::from_bytes([0x21; 16]);
        let seeder = ActorId::from_bytes([0x22; 16]);

        let mut rt = DocumentRuntime::new(pred_doc, pred_scope, author)
            .with_authoring_privileges(AuthoringPrivileges::structural());
        let policy = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![DefinitionKey {
                    type_id: "core.paragraph".into(),
                    schema_version: 1,
                }],
                allowed_capabilities: Vec::new(),
                max: None,
                leading: None,
            }),
            protected_definitions: Vec::new(),
            text_policy_overrides: Vec::new(),
        };
        rt.transact(
            TransactionMetadata::default(),
            &[Command::SetScopePolicy(policy.clone())],
        )
        .unwrap();
        let official = ComponentRegistry::official();
        let para_def = official
            .definition(&ComponentDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap();
        let created = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: PinnedDefinitionKey {
                        type_id: "core.paragraph".into(),
                        schema_version: 1,
                        definition_hash: para_def.hash(),
                    },
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let comp_id = match &created.created[0] {
            collab_types::CreatedIdentity::Component(id) => *id,
            other => panic!("expected Component, got {other:?}"),
        };
        let text_id = match &created.created[1] {
            collab_types::CreatedIdentity::Text(text_id) => *text_id,
            other => panic!("expected Text, got {other:?}"),
        };
        rt.transact(
            TransactionMetadata::default(),
            &[
                Command::AttachComponent {
                    component_id: comp_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "checkpoint-v1".into(),
                },
            ],
        )
        .unwrap();

        let ckpt_snap = rt.current_snapshot();
        let ckpt_hash = ckpt_snap.state_hash().unwrap();
        let restore_meta = CheckpointRestoreExtension {
            checkpoint_id: [0xab; 16],
            restored_state_hash: ckpt_hash,
        };

        // Mismatched restored_state_hash must fail closed.
        let bad_meta = CheckpointRestoreExtension {
            checkpoint_id: [0xab; 16],
            restored_state_hash: KernelStateHash::from_bytes([0xff; 32]),
        };
        assert!(seed_successor_from_snapshot_with_restore_metadata(
            &ckpt_snap,
            succ_doc,
            succ_scope,
            seeder,
            Some(bad_meta),
        )
        .is_err());

        let seeded = seed_successor_from_snapshot_with_restore_metadata(
            &ckpt_snap,
            succ_doc,
            succ_scope,
            seeder,
            Some(restore_meta),
        )
        .unwrap();
        assert!(!seeded.seed_changes.is_empty());

        // Inspect sequence 1 genesis ChangeMetadata.extension (key 255) directly.
        let genesis = ChangeRecord::decode(seeded.seed_changes[0].canonical_bytes()).unwrap();
        let ext = genesis
            .body()
            .metadata()
            .extension
            .as_ref()
            .expect("genesis must carry lineage + checkpoint-restore extension");
        let decoded_pred = decode_lineage_extension(ext)
            .unwrap()
            .expect("predecessor link");
        assert_eq!(decoded_pred.predecessor_document_id, pred_doc);
        assert_eq!(decoded_pred.predecessor_scope_id, pred_scope);
        assert_eq!(decoded_pred.predecessor_state_hash, ckpt_hash);
        assert_eq!(
            decode_checkpoint_restore_extension(ext).unwrap(),
            Some(restore_meta)
        );

        // Apply all seed changes into a clean successor DocumentRuntime.
        let mut succ_rt =
            DocumentRuntime::new(succ_doc, succ_scope, ActorId::from_bytes([0x23; 16]));
        for change in &seeded.seed_changes {
            succ_rt.apply_change(change.canonical_bytes()).unwrap();
        }
        assert_eq!(succ_rt.genesis_predecessor_link(), Some(decoded_pred));
        assert_eq!(succ_rt.genesis_checkpoint_restore(), Some(restore_meta));
        assert_eq!(succ_rt.effective_scope_policy(), Some(&policy));

        // SuccessorIdMap maps component & text IDs cleanly and preserves restored content.
        let new_comp = *seeded.id_map.components.get(&comp_id).unwrap();
        let new_text = *seeded.id_map.texts.get(&text_id).unwrap();
        assert_eq!(succ_rt.visible_text(new_text), "checkpoint-v1");
        assert_eq!(
            succ_rt.children_view(&PlacementTarget::ScopeRoot).unwrap(),
            vec![new_comp]
        );
    }
}
