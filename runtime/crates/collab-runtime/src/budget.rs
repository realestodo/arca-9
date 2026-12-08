//! The accounting of the snapshot budgets of ADR-0022 decision 8.5 (RM4.6 P4, BK7). Derived state,
//! never canonical, and never part of a snapshot or a hash.
//!
//! The budgets are five limits that a snapshot must respect: the live components (`Attached` or
//! `Detached`) of a scope, the tombstoned components of a scope, the definitions of the effective
//! registry, the values of the canonical state, and the bytes of the encoded blob. Rule B-1 says no
//! replicated change is refused for a budget; rule B-2 keeps a local reserve; rule B-3 makes the relay
//! refuse a change that would push its room past a budget; rule B-4 refuses a snapshot past a budget
//! at admission.
//!
//! * The three counts are exact and O(1), read from the kernel at check time: the generic store, the
//!   maintained placement reduction (a tombstoned component is one the reducer holds in its set, and a
//!   component with no placement state is Detached and live), and the registry.
//! * The values and the bytes of a snapshot are known exactly only by encoding it, which is
//!   O(document). The runtime therefore keeps a running upper bound (`BudgetUpper`). It is reset to the
//!   exact measure whenever the runtime encodes a snapshot, and it grows, on every installed change,
//!   by `growth_bound` of that change, which `growth_bound_is_sound_over_seeded_changes` proves never
//!   falls below what the change really adds. A check consults the bound first; only when the bound
//!   crosses a threshold does it encode the installed state once and compare the exact numbers, so a
//!   document far below its budgets is checked without any encode.
//! * A staged change is not installed. Its counts are exact (the kernel holds the staged writes in a
//!   window or in mounted layers), and its values and bytes are the running bound plus the growth bound
//!   of the staged change; only when that crosses a threshold is the staged state measured exactly, by
//!   a snapshot built from the installed stores, the staged overlay, the staged kernel, and a copy of
//!   the change graph that holds the staged records (the graph itself cannot roll back, P5). A change is
//!   therefore refused exactly when its staged state is past a budget, and never because of the slack of
//!   the bound.

use super::*;
use crate::overlay::Stage;
use collab_snapshot::kernel::{
    Budgets, ComponentFieldKind, ComponentKernelMetadata, PlacementDelta,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The usage of the five budgets. The counts are exact; the values and the bytes are the running
/// upper bound, which equals the exact measure right after `exact_budget_usage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetUsage {
    /// Components in state `Attached` or `Detached`.
    pub live_components: usize,
    /// Components in state `Tombstoned`.
    pub tombstoned_components: usize,
    /// Definitions of the effective registry.
    pub definitions: usize,
    /// An upper bound on the values that admission counts against the total-values limit.
    pub values_upper: u64,
    /// An upper bound on the encoded bytes of the snapshot blob.
    pub bytes_upper: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BudgetWarningLevel {
    /// Usage is at least 80% and below 90% of the hard budget.
    Approaching80,
    /// Usage is at least 90% of the hard budget.
    Critical90,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetMetric {
    pub kind: LimitKind,
    pub used: u64,
    pub limit: u64,
    pub exact: bool,
    /// Integer basis points in `0..=10_000` (capped at `10_000` if over limit).
    pub basis_points: u16,
    pub warning: Option<BudgetWarningLevel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetReport {
    pub metrics: [BudgetMetric; 5],
    pub warnings: Vec<BudgetMetric>,
}

fn build_budget_metric(kind: LimitKind, used: u64, limit: u64, exact: bool) -> BudgetMetric {
    let used_100 = u128::from(used) * 100;
    let limit_128 = u128::from(limit);
    let warning = if used_100 >= limit_128 * 90 {
        Some(BudgetWarningLevel::Critical90)
    } else if used_100 >= limit_128 * 80 {
        Some(BudgetWarningLevel::Approaching80)
    } else {
        None
    };
    let basis_points =
        u16::try_from((u128::from(used) * 10_000 / u128::from(limit.max(1))).min(10_000))
            .unwrap_or(10_000);
    BudgetMetric {
        kind,
        used,
        limit,
        exact,
        basis_points,
        warning,
    }
}

/// The thresholds that a check compares the usage with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetLimit {
    /// The budgets of the table in ADR-0022 decision 8.5 (rules B-3 and B-4).
    Hard,
    /// The local authoring reserve (rule B-2): 99% of a count and of the values, rounded up, and
    /// 1 MiB short of the byte budget.
    LocalReserve,
}

/// An upper bound on the bytes and the values of a snapshot, or on what a change adds to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BudgetUpper {
    pub bytes: u64,
    pub values: u64,
}

impl BudgetUpper {
    /// No bound is known: every threshold is crossed, so the next check measures exactly.
    pub const UNKNOWN: Self = Self {
        bytes: u64::MAX,
        values: u64::MAX,
    };

    pub(crate) fn saturating_add(self, other: Self) -> Self {
        Self {
            bytes: self.bytes.saturating_add(other.bytes),
            values: self.values.saturating_add(other.values),
        }
    }
}

/// The running upper bound of a runtime, with interior mutability: a snapshot that is built under
/// `&self` resets it to the exact measure it just made.
#[derive(Debug)]
pub(crate) struct BudgetCell {
    bytes: AtomicU64,
    values: AtomicU64,
    /// Whether the cell holds the exact measure of the installed state (no change grew it since).
    exact: AtomicBool,
}

impl BudgetCell {
    /// A runtime whose bound is not known yet: the first check measures it.
    pub(crate) fn unknown() -> Self {
        Self::from_parts(BudgetUpper::UNKNOWN, false)
    }

    fn from_parts(upper: BudgetUpper, exact: bool) -> Self {
        Self {
            bytes: AtomicU64::new(upper.bytes),
            values: AtomicU64::new(upper.values),
            exact: AtomicBool::new(exact),
        }
    }

    pub(crate) fn exact(upper: BudgetUpper) -> Self {
        Self::from_parts(upper, true)
    }

    pub(crate) fn get(&self) -> BudgetUpper {
        BudgetUpper {
            bytes: self.bytes.load(Ordering::Relaxed),
            values: self.values.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn is_exact(&self) -> bool {
        self.exact.load(Ordering::Relaxed)
    }

    /// The bound is the exact measure of the installed state.
    pub(crate) fn set_exact(&self, upper: BudgetUpper) {
        self.bytes.store(upper.bytes, Ordering::Relaxed);
        self.values.store(upper.values, Ordering::Relaxed);
        self.exact.store(true, Ordering::Relaxed);
    }

    /// An installed change grew the state by at most `growth`.
    pub(crate) fn grow(&self, growth: BudgetUpper) {
        let grown = self.get().saturating_add(growth);
        self.bytes.store(grown.bytes, Ordering::Relaxed);
        self.values.store(grown.values, Ordering::Relaxed);
        self.exact.store(false, Ordering::Relaxed);
    }

    /// The stores were replaced: no running bound describes them.
    pub(crate) fn set_unknown(&self) {
        self.bytes.store(u64::MAX, Ordering::Relaxed);
        self.values.store(u64::MAX, Ordering::Relaxed);
        self.exact.store(false, Ordering::Relaxed);
    }
}

impl Clone for BudgetCell {
    fn clone(&self) -> Self {
        Self::from_parts(self.get(), self.is_exact())
    }
}

// ---- the decision ----------------------------------------------------------------------------------

fn as_usize(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// The first count of `kernel` past its threshold, as the error that refuses it. The live budget is
/// judged first, then the tombstoned one, then the definitions.
pub(crate) fn count_breach(
    kernel: &ComponentKernelMetadata,
    thresholds: &Budgets,
) -> Option<CollabError> {
    let (live, tombstoned) = kernel.lifecycle_counts().unwrap_or((0, 0));
    breach_of_counts(live, tombstoned, kernel.definition_count(), thresholds)
}

fn breach_of_counts(
    live: usize,
    tombstoned: usize,
    definitions: usize,
    thresholds: &Budgets,
) -> Option<CollabError> {
    [
        (LimitKind::LiveComponents, live, thresholds.live_components),
        (
            LimitKind::TombstonedComponents,
            tombstoned,
            thresholds.tombstoned_components,
        ),
        (
            LimitKind::ComponentDefinitions,
            definitions,
            thresholds.definitions,
        ),
    ]
    .into_iter()
    .find(|(_, actual, maximum)| actual > maximum)
    .map(|(kind, actual, maximum)| CollabError::limit_exceeded(kind, actual, maximum))
}

/// The values or the bytes of `upper` past their threshold: the values are judged first.
pub(crate) fn size_breach(upper: BudgetUpper, thresholds: &Budgets) -> Option<CollabError> {
    [
        (LimitKind::SnapshotValues, upper.values, thresholds.values),
        (LimitKind::SnapshotBytes, upper.bytes, thresholds.bytes),
    ]
    .into_iter()
    .find(|(_, actual, maximum)| *actual > as_usize_u64(*maximum))
    .map(|(kind, actual, maximum)| CollabError::limit_exceeded(kind, as_usize(actual), maximum))
}

fn as_usize_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// The first budget that `usage` is past, as the error that refuses it, or `None` when every budget
/// is within `thresholds`. The decision is a pure function of the usage: a staged check, a check of
/// the installed state, and the relay's check all end here.
pub(crate) fn breach(usage: &BudgetUsage, thresholds: &Budgets) -> Option<CollabError> {
    breach_of_counts(
        usage.live_components,
        usage.tombstoned_components,
        usage.definitions,
        thresholds,
    )
    .or_else(|| {
        size_breach(
            BudgetUpper {
                bytes: usage.bytes_upper,
                values: usage.values_upper,
            },
            thresholds,
        )
    })
}

// ---- the growth bound ------------------------------------------------------------------------------

/// Bytes that a change adds to the snapshot beyond twice its own canonical bytes: the actor-clock
/// entry (array header, actor identity, sequence, change identity, dependency list), the heads and
/// the actor maxima, and the headers that grow when a count crosses a boundary of the encoding.
const CHANGE_FIXED_BYTES: u64 = 512;
/// Bytes per direct dependency of a change: the dependency identity in the actor-clock entry
/// (34 bytes) and in the dependency map, with the slack of a header.
const DEPENDENCY_BYTES: u64 = 48;
/// Values that a change adds beyond twice the values of its own bytes.
const CHANGE_FIXED_VALUES: u64 = 64;
/// Bytes and values for each component whose lifecycle a placement changed (a lifecycle state is
/// `[tag, target, index]`, and a restore cascade re-attaches components whose state grows).
const PLACED_COMPONENT_BYTES: u64 = 256;
const PLACED_COMPONENT_VALUES: u64 = 16;
/// Bytes and values for each sibling in a slot a placement touched: an index that shifts may cross
/// the boundary of a shorter encoding.
const SIBLING_BYTES: u64 = 8;
const SIBLING_VALUES: u64 = 1;
/// Bytes and values for each field, owned resource, and reference of a created component's
/// definition: the envelope's rows, the register of each field, and the owned text.
const DEFINITION_ITEM_BYTES: u64 = 256;
const DEFINITION_ITEM_VALUES: u64 = 16;
/// Bytes and values for each definition that an operation 131 carries: the registry entry's
/// provenance and the diagnostics.
const APPENDED_DEFINITION_BYTES: u64 = 256;
const APPENDED_DEFINITION_VALUES: u64 = 16;

/// The distinct components and per-slot peak sibling counts that a change's placements touched,
/// from the deltas of the reducer (ADR-0022 rule P-I).
///
/// Deduplicating touched components and taking per-slot `.max()` across commands within a single
/// transaction preserves upper-bound soundness (each component has one lifecycle entry and each
/// slot has one sibling list whose indices can cross a CBOR integer-width boundary at most once
/// per change) while avoiding quadratic O(N^2 / 2) blowup on multi-command tombstones/attaches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PlacementTouch {
    components: BTreeSet<ComponentId>,
    slot_max_lens: BTreeMap<PlacementTarget, usize>,
}

impl PlacementTouch {
    /// What the delta of one stretch of inserts touched: every component whose lifecycle it changed
    /// or whose slot it shifted, and the peak children count of each touched slot.
    pub(crate) fn of(delta: &PlacementDelta) -> Self {
        let mut touch = Self::default();
        touch.record_delta(delta);
        touch
    }

    pub(crate) fn record_delta(&mut self, delta: &PlacementDelta) {
        self.components.extend(delta.after.keys().copied());
        if !delta.slot_max_lens.is_empty() {
            for (target, &max_len) in &delta.slot_max_lens {
                self.slot_max_lens
                    .entry(target.clone())
                    .and_modify(|current| *current = (*current).max(max_len))
                    .or_insert(max_len);
            }
        } else {
            for (target, after) in &delta.slots_after {
                let before = delta.slots_before.get(target).map_or(0, Vec::len);
                let max_len = after.len().max(before);
                self.slot_max_lens
                    .entry(target.clone())
                    .and_modify(|current| *current = (*current).max(max_len))
                    .or_insert(max_len);
            }
        }
    }

    pub(crate) fn merge_from(&mut self, other: Self) {
        self.components.extend(other.components);
        for (target, max_len) in other.slot_max_lens {
            self.slot_max_lens
                .entry(target)
                .and_modify(|current| *current = (*current).max(max_len))
                .or_insert(max_len);
        }
    }

    pub(crate) fn component_count(&self) -> u64 {
        as_usize_u64(self.components.len())
    }

    pub(crate) fn sibling_count(&self) -> u64 {
        self.slot_max_lens.values().fold(0u64, |acc, &max_len| {
            acc.saturating_add(as_usize_u64(max_len))
        })
    }
}

/// What a staged or installed change adds to the upper bound of the snapshot, by operation kind.
/// The terms of the per-change frame and of every operation not named below (the text operations 32
/// to 35, the comment operations 80 to 82, the root text 36, the field write 130) are covered by
/// twice the canonical bytes of the change: the state holds them in the same shape that the change
/// does.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Growth {
    total: BudgetUpper,
}

impl Growth {
    pub(crate) fn upper(&self) -> BudgetUpper {
        self.total
    }

    /// The frame of one change: twice its canonical bytes, twice the values of those bytes, the
    /// actor-clock entry, and its dependencies.
    pub(crate) fn change(&mut self, change_bytes: usize, value_count: usize, dependencies: usize) {
        self.add(BudgetUpper {
            bytes: 2 * as_usize_u64(change_bytes)
                + CHANGE_FIXED_BYTES
                + DEPENDENCY_BYTES * as_usize_u64(dependencies),
            values: 2 * as_usize_u64(value_count) + CHANGE_FIXED_VALUES,
        });
    }

    /// The operations 129 and 131 among `operations`. `kernel` holds the registry that the
    /// operations of the change were admitted against, so the definition of a created component is
    /// found by its content address.
    pub(crate) fn operations(
        &mut self,
        operations: &[Operation],
        kernel: &ComponentKernelMetadata,
    ) {
        for operation in operations {
            match operation {
                Operation::ComponentCreate(create) => {
                    let items = kernel
                        .registry()
                        .definition_by_hash(&create.definition.definition_hash)
                        .map_or(0, |definition| {
                            let fields = definition.fields();
                            let owned = fields
                                .values()
                                .filter(|spec| {
                                    matches!(spec.kind, ComponentFieldKind::OwnedResource { .. })
                                })
                                .count();
                            let references = fields
                                .values()
                                .filter(|spec| {
                                    matches!(spec.kind, ComponentFieldKind::Reference { .. })
                                })
                                .count();
                            as_usize_u64(owned + fields.len() + references)
                        });
                    self.add(BudgetUpper {
                        bytes: DEFINITION_ITEM_BYTES * items,
                        values: DEFINITION_ITEM_VALUES * items,
                    });
                }
                Operation::RegistryAppend(append) => {
                    let definitions = as_usize_u64(append.definitions.len());
                    self.add(BudgetUpper {
                        bytes: APPENDED_DEFINITION_BYTES * definitions,
                        values: APPENDED_DEFINITION_VALUES * definitions,
                    });
                }
                Operation::ScopePolicySet(policy) => {
                    let policy_bytes = collab_history::scope_policy_v1_to_cbor(policy)
                        .and_then(|cbor| collab_codec::encode(&cbor).map_err(CollabError::from))
                        .map_or(256u64, |bytes| as_usize_u64(bytes.len()));
                    self.add(BudgetUpper {
                        bytes: policy_bytes.saturating_add(64),
                        values: 64,
                    });
                }
                _ => {}
            }
        }
    }

    /// The operations 128 of a stretch of the change, from the components and slots that the reducer
    /// reported touched. When an entry lands in the middle of the log and a suffix is redone, the
    /// delta is the one of the whole insert.
    pub(crate) fn placement(&mut self, touch: &PlacementTouch) {
        let components = touch.component_count();
        let siblings = touch.sibling_count();
        self.add(BudgetUpper {
            bytes: PLACED_COMPONENT_BYTES
                .saturating_mul(components)
                .saturating_add(SIBLING_BYTES.saturating_mul(siblings)),
            values: PLACED_COMPONENT_VALUES
                .saturating_mul(components)
                .saturating_add(SIBLING_VALUES.saturating_mul(siblings)),
        });
    }

    /// Zero-allocation fast path for a single `PlacementDelta` (which is already deduplicated by
    /// component ID and `PlacementTarget`).
    pub(crate) fn placement_delta(&mut self, delta: &PlacementDelta) {
        let components = as_usize_u64(delta.after.len());
        let siblings: u64 = if !delta.slot_max_lens.is_empty() {
            delta.slot_max_lens.values().fold(0u64, |acc, &max_len| {
                acc.saturating_add(as_usize_u64(max_len))
            })
        } else {
            delta.slots_after.iter().fold(0u64, |acc, (target, after)| {
                let before = delta.slots_before.get(target).map_or(0, Vec::len);
                acc.saturating_add(as_usize_u64(after.len().max(before)))
            })
        };
        self.add(BudgetUpper {
            bytes: PLACED_COMPONENT_BYTES
                .saturating_mul(components)
                .saturating_add(SIBLING_BYTES.saturating_mul(siblings)),
            values: PLACED_COMPONENT_VALUES
                .saturating_mul(components)
                .saturating_add(SIBLING_VALUES.saturating_mul(siblings)),
        });
    }

    pub(crate) fn add(&mut self, growth: BudgetUpper) {
        self.total = self.total.saturating_add(growth);
    }
}

/// Upper bound on sorted-dictionary `uvarint` index shifts (`snapshot-text.actors`,
/// `component_placement.log.{actors,slots}`, and `component_placement.diagnostics`) induced on
/// pre-existing entries when applying `operations` authored by `actor_id` (ADR-0025, RM4.11 B1).
pub(crate) fn pre_apply_dictionary_shifts<'a>(
    actor_id: collab_types::ActorId,
    operations: &[Operation],
    explicit_placement_log_len: usize,
    is_causal_append: bool,
    lookup_pre_text: impl Fn(TextId) -> Option<&'a ProductionTextState>,
) -> BudgetUpper {
    let mut bytes = 0u64;
    let mut values = 0u64;
    let mut seen_texts = BTreeSet::new();
    let mut k_128 = 0u64;
    for operation in operations {
        let target_text_id = match operation {
            Operation::TextInsertRun(ins) => Some(ins.text_id),
            Operation::TextInsertInline(ins) => Some(ins.text_id),
            Operation::ComponentPlacement(_) => {
                k_128 = k_128.saturating_add(1);
                None
            }
            _ => None,
        };
        if let Some(text_id) = target_text_id {
            if seen_texts.insert(text_id) {
                match lookup_pre_text(text_id) {
                    Some(pre_text) => {
                        if !pre_text.has_run_by_actor(actor_id) {
                            bytes = bytes.saturating_add(pre_text.actor_shift_byte_bound());
                            values = values.saturating_add(2);
                        }
                    }
                    None => {
                        bytes = bytes.saturating_add(32);
                        values = values.saturating_add(2);
                    }
                }
            }
        }
    }
    if k_128 > 0 {
        let l = as_usize_u64(explicit_placement_log_len);
        let applied = if is_causal_append {
            k_128
        } else {
            l.saturating_add(k_128)
        };
        let shift_bytes = 9u64
            .saturating_mul(l)
            .saturating_add(64u64.saturating_mul(k_128.saturating_add(applied)));
        let shift_values = if is_causal_append {
            4u64.saturating_mul(k_128).saturating_add(4)
        } else {
            l.saturating_add(4u64.saturating_mul(k_128))
                .saturating_add(4)
        };
        bytes = bytes.saturating_add(shift_bytes);
        values = values.saturating_add(shift_values);
    }
    BudgetUpper { bytes, values }
}

/// The values and the bytes of the canonical bytes of a change: the exact number of values (the
/// decoder's own tally) and the length. The values fall back to the length, which bounds them (a
/// value takes at least one byte), when the bytes cannot be counted.
pub(crate) fn change_size(record: &ChangeRecord) -> (usize, usize) {
    let bytes = record.canonical_bytes();
    (
        bytes.len(),
        collab_codec::cbor_value_count(bytes).unwrap_or(bytes.len()),
    )
}

// ---- the runtime -----------------------------------------------------------------------------------

/// What a staged change that passed its check adds to the running bound once it is installed: the
/// exact measure of the staged state when the check measured it, else the growth bound.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StagedBudget {
    pub(crate) growth: BudgetUpper,
    pub(crate) exact_after: Option<BudgetUpper>,
}

impl StagedBudget {
    /// Applies the outcome to the bound of the runtime that installs the change.
    pub(crate) fn install(&self, cell: &BudgetCell) {
        match self.exact_after {
            Some(exact) => cell.set_exact(exact),
            None => cell.grow(self.growth),
        }
    }
}

impl DocumentRuntime {
    /// The budgets this runtime was built under: the contract's (ADR-0022 decision 8.5).
    pub fn budgets(&self) -> Budgets {
        self.budgets
    }

    /// The same runtime under lowered budgets (test builds), so a small state reaches a budget.
    #[cfg(test)]
    pub(crate) fn with_budgets(mut self, budgets: Budgets) -> Self {
        self.budgets = budgets;
        self
    }

    /// The thresholds of `limit` for this runtime.
    pub(crate) fn thresholds(&self, limit: BudgetLimit) -> Budgets {
        match limit {
            BudgetLimit::Hard => self.budgets,
            BudgetLimit::LocalReserve => self.budgets.local_reserve(),
        }
    }

    /// The usage of the budgets, in O(1): the counts are exact and the values and bytes are the
    /// running upper bound (no snapshot is encoded).
    pub fn budget_usage(&self) -> BudgetUsage {
        let (live_components, tombstoned_components) =
            self.component_kernel.lifecycle_counts().unwrap_or((0, 0));
        let upper = self.budget_upper.get();
        BudgetUsage {
            live_components,
            tombstoned_components,
            definitions: self.component_kernel.definition_count(),
            values_upper: upper.values,
            bytes_upper: upper.bytes,
        }
    }

    /// Returns usage metrics and 80%/90% warnings across the five hard budgets in O(1) without
    /// encoding a snapshot (`exact` is `false` for `SnapshotValues` and `SnapshotBytes` when using
    /// the running upper bound).
    pub fn budget_report(&self) -> BudgetReport {
        let usage = self.budget_usage();
        let size_exact = self.budget_upper.is_exact();
        let metrics = [
            build_budget_metric(
                LimitKind::LiveComponents,
                as_usize_u64(usage.live_components),
                as_usize_u64(self.budgets.live_components),
                true,
            ),
            build_budget_metric(
                LimitKind::TombstonedComponents,
                as_usize_u64(usage.tombstoned_components),
                as_usize_u64(self.budgets.tombstoned_components),
                true,
            ),
            build_budget_metric(
                LimitKind::ComponentDefinitions,
                as_usize_u64(usage.definitions),
                as_usize_u64(self.budgets.definitions),
                true,
            ),
            build_budget_metric(
                LimitKind::SnapshotValues,
                usage.values_upper,
                as_usize_u64(self.budgets.values),
                size_exact,
            ),
            build_budget_metric(
                LimitKind::SnapshotBytes,
                usage.bytes_upper,
                as_usize_u64(self.budgets.bytes),
                size_exact,
            ),
        ];
        let warnings = metrics
            .into_iter()
            .filter(|metric| metric.warning.is_some())
            .collect();
        BudgetReport { metrics, warnings }
    }

    /// Returns a `BudgetReport` that tightens `SnapshotValues` and `SnapshotBytes` via a single
    /// `exact_budget_usage()` measurement whenever the running upper bound is not exact and reaches
    /// at least 80% of the hard limit, preventing false-positive 80%/90% warnings while remaining
    /// O(1) below 80%.
    pub fn checked_budget_report(&mut self) -> Result<BudgetReport> {
        if !self.budget_upper.is_exact() {
            let upper = self.budget_upper.get();
            let values_limit = u128::from(as_usize_u64(self.budgets.values));
            let bytes_limit = u128::from(as_usize_u64(self.budgets.bytes));
            let values_at_80 = u128::from(upper.values) * 100 >= values_limit * 80;
            let bytes_at_80 = u128::from(upper.bytes) * 100 >= bytes_limit * 80;
            if values_at_80 || bytes_at_80 {
                self.exact_budget_usage()?;
            }
        }
        Ok(self.budget_report())
    }

    /// Measures exact canonical `SnapshotValues` and `SnapshotBytes` unconditionally and returns a
    /// `BudgetReport` with `exact == true` on all five metrics.
    pub fn exact_budget_report(&mut self) -> Result<BudgetReport> {
        self.exact_budget_usage()?;
        Ok(self.budget_report())
    }

    /// Builds the canonical `budget-report-view` across all five ADR-0022 budgets (`ADR-0029`
    /// Item 8). Tightens the running upper bound via the cached snapshot whenever the bound is
    /// uninitialized (`u64::MAX`) or conservatively reaches 70% of hard limits, while staying O(1)
    /// below 70%.
    pub fn budget_report_view(&self) -> collab_history::BudgetReportView {
        if !self.budget_upper.is_exact() {
            let upper = self.budget_upper.get();
            let values_limit = u128::from(as_usize_u64(self.budgets.values));
            let bytes_limit = u128::from(as_usize_u64(self.budgets.bytes));
            let values_at_70 =
                upper.values == u64::MAX || u128::from(upper.values) * 100 >= values_limit * 70;
            let bytes_at_70 =
                upper.bytes == u64::MAX || u128::from(upper.bytes) * 100 >= bytes_limit * 70;
            if values_at_70 || bytes_at_70 {
                let snapshot = self.current_snapshot();
                let _ = self.reset_budget_from(&snapshot);
            }
        }
        let usage = self.budget_usage();
        let reserve = self.budgets.local_reserve();
        let classify = |used: u64, hard: u64| -> collab_history::BudgetTier {
            if used >= hard {
                collab_history::BudgetTier::HardLimit
            } else if u128::from(used) * 100 >= u128::from(hard) * 90 {
                collab_history::BudgetTier::Critical90
            } else if u128::from(used) * 100 >= u128::from(hard) * 70 {
                collab_history::BudgetTier::SoftWarning70
            } else {
                collab_history::BudgetTier::Ok
            }
        };
        let dim = |kind: LimitKind, used: u64, hard: usize, res: usize| {
            let hard_limit = as_usize_u64(hard);
            let reserve_limit = as_usize_u64(res);
            collab_history::BudgetDimensionView {
                name: kind.registry_name().to_owned(),
                used,
                hard_limit,
                reserve_limit,
                tier: classify(used, hard_limit),
            }
        };
        let dimensions = vec![
            dim(
                LimitKind::LiveComponents,
                as_usize_u64(usage.live_components),
                self.budgets.live_components,
                reserve.live_components,
            ),
            dim(
                LimitKind::TombstonedComponents,
                as_usize_u64(usage.tombstoned_components),
                self.budgets.tombstoned_components,
                reserve.tombstoned_components,
            ),
            dim(
                LimitKind::ComponentDefinitions,
                as_usize_u64(usage.definitions),
                self.budgets.definitions,
                reserve.definitions,
            ),
            dim(
                LimitKind::SnapshotValues,
                usage.values_upper,
                self.budgets.values,
                reserve.values,
            ),
            dim(
                LimitKind::SnapshotBytes,
                usage.bytes_upper,
                self.budgets.bytes,
                reserve.bytes,
            ),
        ];
        let highest_tier = dimensions
            .iter()
            .map(|d| d.tier)
            .max()
            .unwrap_or(collab_history::BudgetTier::Ok);
        collab_history::BudgetReportView {
            version: collab_history::BUDGET_REPORT_VIEW_VERSION,
            highest_tier,
            dimensions,
        }
    }

    /// Encodes [`Self::budget_report_view`] as canonical CBOR (`budget-report-view`, `ADR-0029`
    /// Item 8).
    pub fn budget_report_cbor(&self) -> Vec<u8> {
        collab_history::encode_budget_report_view(&self.budget_report_view())
            .expect("canonical budget-report-view encoding is infallible")
    }

    /// The usage of the budgets with the exact values and bytes of the installed state: encodes the
    /// snapshot blob once (O(document)) unless the running bound already is the exact measure, and
    /// resets the bound to it. It measures the installed state, so no change may be staged on the
    /// kernel when it is called.
    pub fn exact_budget_usage(&mut self) -> Result<BudgetUsage> {
        if !self.budget_upper.is_exact() {
            // A cached snapshot may describe state that the bound does not (a rebuild replaced the
            // stores), so the measure is made over a snapshot built from the stores as they are.
            self.snapshot_cache = std::sync::OnceLock::new();
            let snapshot = self.current_snapshot();
            if !self.budget_upper.is_exact() {
                self.reset_budget_from(&snapshot)?;
            }
        }
        Ok(self.budget_usage())
    }

    /// Resets the running bound to the exact measure of `snapshot`, the snapshot of the installed
    /// state.
    pub(crate) fn reset_budget_from(&self, snapshot: &Snapshot) -> Result<()> {
        let measure = snapshot.budget_measure()?;
        self.budget_upper.set_exact(BudgetUpper {
            bytes: as_usize_u64(measure.bytes),
            values: as_usize_u64(measure.values),
        });
        Ok(())
    }

    /// The stores were replaced by a rebuild, a restore of the state before a batch, or a fork
    /// replacement, so the next check measures them exactly.
    pub(crate) fn mark_budget_unknown(&mut self) {
        self.budget_upper.set_unknown();
        self.snapshot_cache = std::sync::OnceLock::new();
    }

    /// Checks the installed state against `limit`: the counts exactly, and the values and the bytes
    /// by the running bound, measured exactly once when the bound crosses a threshold (rules B-2 and
    /// B-3). A refusal is `LimitExceeded` with the kind of the budget.
    pub fn check_budget(&mut self, limit: BudgetLimit) -> Result<()> {
        let thresholds = self.thresholds(limit);
        if let Some(error) = count_breach(&self.component_kernel, &thresholds) {
            return Err(error);
        }
        let Some(_) = size_breach(self.budget_upper.get(), &thresholds) else {
            return Ok(());
        };
        let exact = self.exact_budget_usage()?;
        breach(&exact, &thresholds).map_or(Ok(()), Err)
    }

    /// The exact measure of the state that `stage` and the staged kernel hold over the installed
    /// stores, under `graph`, the change graph that holds the staged records. The kernel is read as
    /// it is, so the caller holds the staged writes in a window or mounts its layers.
    pub(crate) fn staged_measure(
        &self,
        stage: &Stage,
        graph: &ChangeGraph,
    ) -> Result<collab_snapshot::BudgetMeasure> {
        let mut kernel = self.component_kernel.clone();
        kernel.flatten_layers();
        let mut texts = self.texts.clone();
        let mut comments = self.comments.clone();
        stage.clone().install(&mut texts, &mut comments);
        Snapshot::from_parts(
            self.document_id,
            self.scope_id,
            graph,
            SnapshotMaterializedRefs {
                texts: texts.as_map(),
                comments: comments.as_map(),
            },
            kernel,
        )
        .budget_measure()
    }

    /// The check of a staged change against `thresholds`: the counts of the kernel as it is, then the
    /// running bound plus `growth`, and when that crosses a threshold the exact measure of the staged
    /// state (`staged_measure` over `graph`). The staged state is refused exactly when it is past a
    /// budget. The outcome tells the install what the bound becomes.
    pub(crate) fn judge_staged<'g>(
        &self,
        thresholds: &Budgets,
        growth: BudgetUpper,
        stage: &Stage,
        graph: impl FnOnce() -> Result<std::borrow::Cow<'g, ChangeGraph>>,
    ) -> Result<StagedBudget> {
        if let Some(error) = count_breach(&self.component_kernel, thresholds) {
            return Err(error);
        }
        let upper = self.budget_upper.get().saturating_add(growth);
        if size_breach(upper, thresholds).is_none() {
            return Ok(StagedBudget {
                growth,
                exact_after: None,
            });
        }
        let staged_graph = graph()?;
        let measured = self.staged_measure(stage, &staged_graph)?;
        let exact = BudgetUpper {
            bytes: as_usize_u64(measured.bytes),
            values: as_usize_u64(measured.values),
        };
        match size_breach(exact, thresholds) {
            Some(error) => Err(error),
            None => Ok(StagedBudget {
                growth,
                exact_after: Some(exact),
            }),
        }
    }

    /// The growth of the change `record` that a runtime authored with `operations`, whose
    /// placements touched `touch`: the bound that its install adds to the running bound.
    pub(crate) fn growth_of(
        &self,
        record: &ChangeRecord,
        operations: &[Operation],
        touch: &PlacementTouch,
    ) -> BudgetUpper {
        let (bytes, values) = change_size(record);
        let mut growth = Growth::default();
        growth.change(bytes, values, record.body().dependencies().len());
        growth.operations(operations, &self.component_kernel);
        growth.add(pre_apply_dictionary_shifts(
            record.body().actor_id(),
            operations,
            self.component_kernel.explicit_placement_log().len(),
            true,
            |text_id| self.texts.get(&text_id).map(std::sync::Arc::as_ref),
        ));
        growth.placement(touch);
        growth.upper()
    }

    /// The graph that holds `record` as an accepted local change, for the exact measure of a staged
    /// local change: a copy of the change graph that ingests it. A local commit runs outside any
    /// staged graph scope (the record enters the graph only after the staged change validates, and
    /// the judgement reads the runtime through `&self`), so this copy is the one that RM4.6 P5 keeps.
    /// It is made only when the running bound crosses a budget threshold (`judge_staged`), never for
    /// an ordinary keystroke, and it is counted as a graph clone.
    pub(crate) fn graph_with_local(
        &self,
        record: &ChangeRecord,
    ) -> Result<std::borrow::Cow<'static, ChangeGraph>> {
        let mut graph = self.graph.clone();
        match graph.ingest_local_record(record.clone(), &self.config)? {
            IngestStatus::Accepted { .. } => Ok(std::borrow::Cow::Owned(graph)),
            other => Err(CollabError::Structural(format!(
                "local change was not immediately accepted: {other:?}"
            ))),
        }
    }
}

impl SilentRecordBatch<'_> {
    /// Checks the state that the batch staged against `limit` (the relay refuses a submit whose
    /// staged state is past a hard budget, rule B-3). The runtime is not written until `commit`, so
    /// the counts are read through the batch's layers, the values and bytes are the running bound of
    /// the installed state plus the growth of the records the batch applied, and a crossing is
    /// decided by the exact measure of the staged state over the staged graph (the runtime's own
    /// graph, which already holds the batch's records, so nothing is copied).
    pub fn check_budget(&mut self, limit: BudgetLimit) -> Result<()> {
        if limit == BudgetLimit::Hard {
            let heads_len = self.runtime.graph.head_count();
            let max_heads = self.runtime.config.effective_max_frontier_heads();
            if heads_len > max_heads {
                return Err(CollabError::limit_exceeded(
                    LimitKind::FrontierHeads,
                    heads_len,
                    max_heads,
                ));
            }
        }
        let thresholds = self.runtime.thresholds(limit);
        let mounted = self.runtime.component_kernel.mount(&mut self.layers);
        let staged =
            self.runtime
                .judge_staged(&thresholds, self.growth.upper(), &self.stage, || {
                    Ok(std::borrow::Cow::Borrowed(&self.runtime.graph))
                });
        self.runtime
            .component_kernel
            .unmount(&mut self.layers, mounted);
        let staged = staged?;
        self.measured = staged.exact_after.map(|exact| (exact, self.growth.upper()));
        Ok(())
    }
}
