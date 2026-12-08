//! Read accessors and anchor and range queries (RM4.2 item 1 split).

use super::*;
use crate::causal::GraphCausalContext;
use crate::ordering::{text_block_order, text_block_view, TextBlockView};
use crate::views::{chart_projection_for, table_projection_for};
use collab_snapshot::kernel::{DatasetView, DerivedView, DerivedViewKind};

#[cfg(test)]
thread_local! {
    static COMMENT_MESSAGE_DAG_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn last_comment_message_dag_work() -> usize {
    COMMENT_MESSAGE_DAG_WORK.with(std::cell::Cell::get)
}

impl DocumentRuntime {
    pub fn graph(&self) -> &ChangeGraph {
        &self.graph
    }

    /// Returns the `PredecessorLink` recorded in the genesis `successor-seed` change (`ADR-0026`)
    /// when this runtime holds uncompacted genesis history from `seed_successor`.
    pub fn genesis_predecessor_link(&self) -> Option<collab_types::PredecessorLink> {
        for ((_, sequence), change_id) in self.graph.actor_clock_entries() {
            if sequence != 1 {
                continue;
            }
            let Some(record) = self.graph.record(&change_id) else {
                continue;
            };
            if !record.body().dependencies().is_empty() {
                continue;
            }
            if let Some(ext) = record.body().metadata().extension.as_ref() {
                if let Ok(Some(link)) = collab_history::decode_lineage_extension(ext) {
                    return Some(link);
                }
            }
        }
        None
    }

    /// Returns the `CheckpointRestoreExtension` recorded in the genesis `successor-seed` change
    /// (`ADR-0030` Item 9) when this runtime holds uncompacted genesis history from a
    /// checkpoint-seeded restore.
    pub fn genesis_checkpoint_restore(&self) -> Option<collab_history::CheckpointRestoreExtension> {
        for ((_, sequence), change_id) in self.graph.actor_clock_entries() {
            if sequence != 1 {
                continue;
            }
            let Some(record) = self.graph.record(&change_id) else {
                continue;
            };
            if !record.body().dependencies().is_empty() {
                continue;
            }
            if let Some(ext) = record.body().metadata().extension.as_ref() {
                if let Ok(Some(restore)) = collab_history::decode_checkpoint_restore_extension(ext)
                {
                    return Some(restore);
                }
            }
        }
        None
    }

    pub fn text(&self, text_id: TextId) -> Option<&ProductionTextState> {
        self.texts.get(&text_id).map(|entry| &**entry)
    }

    /// The projected ranges of the mark `key` on a text, as `(start, end, value)` in visible scalar
    /// indexes (SPEC-005 section 13.4).
    pub fn projected_mark_ranges(
        &self,
        text_id: TextId,
        key: &str,
    ) -> Result<Vec<(usize, usize, collab_types::CanonicalValue)>> {
        let text = self.texts.get(&text_id).ok_or(CollabError::InvalidRange)?;
        // The winner of an interval is a causal choice among the spans that cover it (ADR-0024
        // decision 4), answered from the accepted change graph: the same context that decides every
        // other happens-before question of the remote apply path.
        Ok(text.projected_mark_ranges(key, &GraphCausalContext::new(&self.graph)))
    }

    /// The inline atoms of a text (ADR-0024 decision 1): the visible ones in document order with
    /// their visible scalar index, then the deleted ones by OperationId. A binding reads
    /// them through the text view of the read surface (`read.rs`).
    pub fn inline_atoms(&self, text_id: TextId) -> Result<Vec<collab_text::InlineAtomView>> {
        let text = self.texts.get(&text_id).ok_or(CollabError::InvalidRange)?;
        Ok(text.inline_atoms())
    }

    pub fn comment(&self, comment_id: CommentId) -> Option<&CommentThread> {
        self.comments.get(&comment_id).map(|entry| &**entry)
    }

    /// The visible status of a comment thread (ADR-0024 rule K3).
    pub fn comment_status(&self, comment_id: CommentId) -> Result<CommentStatus> {
        self.comments
            .get(&comment_id)
            .map(|thread| thread.status())
            .ok_or(CollabError::InvalidRange)
    }

    /// The messages of a comment thread in display order (ADR-0024 rule K6): a linear extension
    /// of the happens-before relation of the operations that wrote them, computed by Kahn's
    /// algorithm with the least OperationId first among the ready messages (ADR-0018 section 3
    /// step 2) over the sparse per-actor transitive-reduction DAG ($O((V + A \cdot V) \log V)$).
    /// It is derived state: the canonical thread keeps the messages by OperationId.
    pub fn comment_messages(
        &self,
        comment_id: CommentId,
    ) -> Result<Vec<(OperationId, CommentMessage)>> {
        let thread = self
            .comments
            .get(&comment_id)
            .ok_or(CollabError::InvalidRange)?;
        let messages = thread.messages();
        let count = messages.len();
        if count <= 1 {
            #[cfg(test)]
            COMMENT_MESSAGE_DAG_WORK.with(|work| work.set(0));
            return Ok(messages.to_vec());
        }

        // `thread.messages()` is stored in strictly ascending `OperationId`
        // (`(actor_id, actor_sequence, operation_index)`) order, so each actor's messages form a
        // contiguous range `start..end` and index order `0..count` equals `OperationId` order.
        struct ActorBucket {
            actor_id: collab_types::ActorId,
            range: std::ops::Range<usize>,
            covered: Vec<usize>,
        }

        let mut change_ids: Vec<Option<ChangeId>> = Vec::with_capacity(count);
        let mut buckets: Vec<ActorBucket> = Vec::new();
        let mut idx = 0;
        while idx < count {
            let actor_id = messages[idx].0.actor_id;
            let start = idx;
            let mut covered = Vec::new();
            let mut cached_seq: Option<(u64, Option<ChangeId>)> = None;
            while idx < count && messages[idx].0.actor_id == actor_id {
                let seq = messages[idx].0.actor_sequence;
                let cid = match cached_seq {
                    Some((prev_seq, prev_cid)) if prev_seq == seq => prev_cid,
                    _ => {
                        let resolved = self.graph.change_id_for_actor_clock(actor_id, seq);
                        cached_seq = Some((seq, resolved));
                        resolved
                    }
                };
                change_ids.push(cid);
                if cid.is_some() {
                    covered.push(idx);
                }
                idx += 1;
            }
            buckets.push(ActorBucket {
                actor_id,
                range: start..idx,
                covered,
            });
        }

        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut in_degree: Vec<usize> = vec![0; count];
        #[cfg(test)]
        let mut edge_count = 0_usize;

        for bucket in &buckets {
            for u in bucket.range.start..bucket.range.end.saturating_sub(1) {
                adj[u].push(u + 1);
                in_degree[u + 1] += 1;
                #[cfg(test)]
                {
                    edge_count += 1;
                }
            }
        }

        if buckets.len() > 1 {
            let mut prev_pos = vec![0_usize; buckets.len()];
            for (v_bucket_idx, bucket_v) in buckets.iter().enumerate() {
                prev_pos.fill(0);
                for v in bucket_v.range.clone() {
                    if v > bucket_v.range.start
                        && messages[v - 1].0.actor_sequence == messages[v].0.actor_sequence
                    {
                        // `(v - 1) -> v` is already in `adj` and carries the exact same change's
                        // cross-actor causal predecessors.
                        continue;
                    }
                    let Some(cid_v) = change_ids[v] else {
                        continue;
                    };
                    for (a_bucket_idx, bucket_a) in buckets.iter().enumerate() {
                        if a_bucket_idx == v_bucket_idx || bucket_a.covered.is_empty() {
                            continue;
                        }
                        let max_seq = self.graph.ancestor_max_sequence(cid_v, bucket_a.actor_id);
                        if max_seq == 0 {
                            continue;
                        }
                        let pos = bucket_a
                            .covered
                            .partition_point(|&u| messages[u].0.actor_sequence <= max_seq);
                        if pos > prev_pos[a_bucket_idx] {
                            let pred = bucket_a.covered[pos - 1];
                            adj[pred].push(v);
                            in_degree[v] += 1;
                            prev_pos[a_bucket_idx] = pos;
                            #[cfg(test)]
                            {
                                edge_count += 1;
                            }
                        }
                    }
                }
            }
        }

        #[cfg(test)]
        COMMENT_MESSAGE_DAG_WORK.with(|work| work.set(edge_count));

        let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<usize>> = (0..count)
            .filter(|&u| in_degree[u] == 0)
            .map(std::cmp::Reverse)
            .collect();
        let mut out = Vec::with_capacity(count);
        while let Some(std::cmp::Reverse(u)) = ready.pop() {
            out.push(messages[u].clone());
            for &next in &adj[u] {
                in_degree[next] -= 1;
                if in_degree[next] == 0 {
                    ready.push(std::cmp::Reverse(next));
                }
            }
        }
        debug_assert_eq!(out.len(), count, "happens-before is acyclic");
        Ok(out)
    }

    /// The view of a text block (`core.paragraph@1` or `core.heading@1`), if the component is one.
    pub fn text_block(&self, component_id: ComponentId) -> Option<TextBlockView> {
        text_block_view(&self.component_kernel, component_id)
    }

    /// The text blocks of the scope root in placement order (ADR-0022 decision 8.1). Without an
    /// explicit placement the order is empty.
    pub fn text_block_order(&self) -> Result<Vec<ComponentId>> {
        if self.component_kernel.explicit_placement_log().is_empty() {
            return Ok(Vec::new());
        }
        let state = self.component_state()?;
        Ok(text_block_order(&self.component_kernel, &state))
    }

    /// A generic component of the `core.generic.v1` profile (ADR-0022 decisions 2 to 4).
    pub fn generic_component(
        &self,
        component_id: ComponentId,
    ) -> Option<&collab_snapshot::kernel::GenericComponent> {
        self.component_kernel.generic_component(component_id)
    }

    /// The derived resolution of a reference field of a generic component (SPEC-003 section 5).
    pub fn generic_reference_state(
        &self,
        component_id: ComponentId,
        field: &str,
    ) -> Result<Option<collab_types::ReferenceResolutionState>> {
        Ok(self
            .component_kernel
            .resolve_reference(self.scope_id, component_id, field))
    }

    /// The read model of a dataset: a component of the `core.dataset.v3` profile (ADR-0023
    /// decision 1). Its cells are `profile_map` registers of the generic store.
    pub fn dataset(&self, component_id: ComponentId) -> Option<DatasetView<'_>> {
        self.component_kernel.dataset(component_id)
    }

    /// The read model of a `core.table-view@1` component.
    pub fn table_view(&self, component_id: ComponentId) -> Option<DerivedView> {
        self.component_kernel
            .derived_view(component_id)
            .filter(|view| matches!(view.kind, DerivedViewKind::Table))
    }

    /// The read model of a `core.chart-view@1` component. Its two column names are checked at
    /// projection (ADR-0023 rule V2), so a chart over missing columns is still a chart view.
    pub fn chart_view(&self, component_id: ComponentId) -> Option<DerivedView> {
        self.component_kernel
            .derived_view(component_id)
            .filter(|view| matches!(view.kind, DerivedViewKind::Chart { .. }))
    }

    pub fn table_projection(&self, component_id: ComponentId) -> Result<TableProjection> {
        table_projection_for(&self.component_kernel, component_id)
    }

    pub fn chart_projection(&self, component_id: ComponentId) -> Result<ChartProjection> {
        chart_projection_for(&self.component_kernel, component_id)
    }

    pub fn anchor_at(
        &self,
        text_id: TextId,
        scalar_index: usize,
        association: AnchorAssociation,
    ) -> Result<TextAnchor> {
        let text = self.texts.get(&text_id).ok_or(CollabError::InvalidRange)?;
        text.anchor_at(scalar_index, association)
    }

    pub fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize> {
        let text = self
            .texts
            .get(&anchor.text_id)
            .ok_or(CollabError::InvalidAnchor)?;
        text.validate_anchor(anchor)?;
        text.resolve_anchor_scalar(anchor)
    }

    pub fn resolve_comment_range(&self, comment_id: CommentId) -> Result<(usize, usize)> {
        let thread = self
            .comments
            .get(&comment_id)
            .ok_or(CollabError::InvalidRange)?;
        let text = self
            .texts
            .get(&thread.anchor().start.text_id)
            .ok_or(CollabError::InvalidRange)?;
        text.resolve_range_scalars(&thread.anchor().start, &thread.anchor().end)
    }

    pub fn visible_text(&self, text_id: TextId) -> String {
        self.texts
            .get(&text_id)
            .map(|state| state.visible_text())
            .unwrap_or_default()
    }

    pub(crate) fn snapshot_materialized_refs(&self) -> SnapshotMaterializedRefs<'_> {
        SnapshotMaterializedRefs {
            texts: &self.texts,
            comments: &self.comments,
        }
    }

    pub fn has_cached_snapshot(&self) -> bool {
        self.snapshot_cache.get().is_some()
    }

    /// Captures a shared `Snapshot` without assembling CBOR bytes or populating `snapshot_cache`,
    /// so callers (such as `RelayRoom::submit_changes_deferred`) can compute `state_hash` or
    /// persist snapshot bytes outside the room lock.
    pub fn capture_snapshot_unencoded(&self) -> Snapshot {
        if let Some(cached) = self.snapshot_cache.get() {
            return cached.clone();
        }
        match self.dependency_journal.fold_and_share(&self.graph) {
            Some(dependency_edges) => Snapshot::from_shared_parts(
                self.document_id,
                self.scope_id,
                &self.graph,
                SnapshotSharedComponents {
                    texts: self.texts.clone(),
                    comments: self.comments.clone(),
                },
                std::sync::Arc::new(self.graph.actor_clock_index()),
                dependency_edges,
                self.component_kernel.clone(),
            ),
            None => Snapshot::from_parts(
                self.document_id,
                self.scope_id,
                &self.graph,
                self.snapshot_materialized_refs(),
                self.component_kernel.clone(),
            ),
        }
    }

    pub fn current_snapshot(&self) -> Snapshot {
        self.snapshot_cache
            .get_or_init(|| {
                // The maintained edge map is a superset of accepted coverage
                // (hooks only add or overwrite), so exact identity coverage
                // proves it matches what `from_parts` would rebuild. Internal
                // graph quarantines or fork replacement strand stale keys and
                // fail this check, falling back to the rebuilding constructor.
                let snapshot = match self.dependency_journal.fold_and_share(&self.graph) {
                    Some(dependency_edges) => Snapshot::from_shared_parts(
                        self.document_id,
                        self.scope_id,
                        &self.graph,
                        SnapshotSharedComponents {
                            texts: self.texts.clone(),
                            comments: self.comments.clone(),
                        },
                        // Built fresh from the graph per cold snapshot, so it
                        // is exact by construction and needs no coverage
                        // check.
                        std::sync::Arc::new(self.graph.actor_clock_index()),
                        dependency_edges,
                        self.component_kernel.clone(),
                    ),
                    None => Snapshot::from_parts(
                        self.document_id,
                        self.scope_id,
                        &self.graph,
                        self.snapshot_materialized_refs(),
                        self.component_kernel.clone(),
                    ),
                };
                // Assemble the blob (and the nested state) once into the
                // cached snapshot's caches so every warm clone shares the
                // bytes; the fragment handle is dropped without copying.
                let _ = snapshot.snapshot_blob_fragment();
                // The runtime has just encoded the whole state, so the running budget bound
                // is reset to the exact numbers (`budget.rs`).
                #[cfg(test)]
                crate::counters::count_snapshot_encode();
                let _ = self.reset_budget_from(&snapshot);
                snapshot
            })
            .clone()
    }

    /// Rebuilds the folded dependency-edge map to exactly the graph coverage
    /// and clears the pending journal. Used by restore and rebuild paths that
    /// bypass the per-accept journal hook.
    pub(crate) fn rebuild_dependency_edges_from_graph(&mut self) {
        let edges = self
            .graph
            .actor_clock_entries()
            .map(|(_, change_id)| {
                (
                    change_id,
                    self.graph
                        .direct_dependencies(change_id)
                        .copied()
                        .collect::<BTreeSet<_>>(),
                )
            })
            .collect();
        self.dependency_journal.replace(edges);
    }

    pub fn state_hash(&self) -> Result<KernelStateHash> {
        #[cfg(test)]
        STATE_HASH_CALLS.with(|calls| calls.set(calls.get() + 1));
        self.current_snapshot().state_hash()
    }
}

/// Kahn's algorithm over `count` items given in ascending identity order: it repeatedly emits the
/// least index all of whose predecessors under `precedes` were emitted. `precedes` is a strict
/// partial order (transitively closed). The cost is two passes over all pairs.
#[cfg(test)]
pub(crate) fn kahn_least_first(
    count: usize,
    precedes: impl Fn(usize, usize) -> bool,
) -> Vec<usize> {
    let mut pending: Vec<usize> = (0..count)
        .map(|item| {
            (0..count)
                .filter(|other| *other != item && precedes(*other, item))
                .count()
        })
        .collect();
    let mut ready: BTreeSet<usize> = (0..count).filter(|item| pending[*item] == 0).collect();
    let mut order = Vec::with_capacity(count);
    while let Some(item) = ready.pop_first() {
        order.push(item);
        for (later, remaining) in pending.iter_mut().enumerate() {
            if later != item && *remaining > 0 && precedes(item, later) {
                *remaining -= 1;
                if *remaining == 0 {
                    ready.insert(later);
                }
            }
        }
    }
    debug_assert_eq!(order.len(), count, "happens-before is acyclic");
    order
}
