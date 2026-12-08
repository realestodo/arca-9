//! Tier 2 / Tier 3 document scope-policy enforcement and relay durability-point batch validation
//! (ADR-0027, SPEC-013).
//!
//! Enforcement separation:
//! - Tier 1 (`allowed_marks` / `allowed_inlines` on custom manifests) is enforced uniformly in
//!   `lower.rs`, `materialize.rs`, and snapshot admission (`generic.rs`).
//! - Tier 2 (`text_policy_overrides`, Addition B live `leading.entries` `field_equals` /
//!   `empty_texts`, and `DuplicateSiblingKey` / `SlotConstraintViolation` durability refusals)
//!   and Tier 3 (`protected_definitions` + `AuthoringPrivileges { structural }`) are enforced at
//!   local authoring (`validate_local_command_against_policy`) and at the relay durability point
//!   (`DocumentRuntime::validate_batch_against_scope_policy`), never rejecting replicated offline
//!   merges so every replica converges bit-for-bit across every delivery permutation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::Arc;

use collab_history::{ChangeGraph, ChangeRecord, IngestStatus};
use collab_snapshot::kernel::{
    is_scope_root_placement_action, ComponentDefinition, ComponentFieldKind,
    ComponentKernelMetadata,
};
use collab_text::ProductionTextState;
use collab_types::{
    ActorId, AnchoredTextCommand, AuthoringPrivileges, BlockRef, CanonicalValue, ChangeId,
    CollabError, Command, ComponentId, ComponentKernelError, ComponentLifecycleState,
    DefinitionKey, MarkValue, Operation, OperationId, PlacementAction, PlacementConflictReason,
    PlacementTarget, ProtectedAction, Result, ScopePolicyV1, ScopeRootLeading,
    ScopeRootLeadingEntry, ScopeRootPolicy, TextId, TransactionMetadata,
};

use crate::causal::GraphCausalContext;
use crate::document::DocumentRuntime;
use crate::materialize::apply_operation_to_materialized;
use crate::overlay::{CowRead, MaterializedCowReads, MaterializedRefsMut, MaterializedState};
use crate::stage::{validate_staged_change, Touched};

/// Structured policy refusal returned by [`DocumentRuntime::validate_batch_against_scope_policy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopePolicyRefusal {
    /// Operation 132 or a `protected_definitions` action/field was submitted without
    /// `AuthoringPrivileges { structural: true }` (maps to `Nack("Forbidden")` on the relay).
    StructuralPermissionRequired { change_id: ChangeId, detail: String },
    /// A durability-point policy invariant was violated (maps to `RelayError::PolicyRefused`).
    PolicyViolation {
        change_id: Option<ChangeId>,
        code: &'static str,
        detail: String,
    },
}

impl fmt::Display for ScopePolicyRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StructuralPermissionRequired { change_id, detail } => {
                write!(
                    f,
                    "structural permission required for change {change_id}: {detail}"
                )
            }
            Self::PolicyViolation {
                change_id: Some(change_id),
                code,
                detail,
            } => write!(
                f,
                "policy violation ({code}) in change {change_id}: {detail}"
            ),
            Self::PolicyViolation {
                change_id: None,
                code,
                detail,
            } => write!(f, "policy violation ({code}): {detail}"),
        }
    }
}

impl std::error::Error for ScopePolicyRefusal {}

/// Result of [`DocumentRuntime::validate_batch_against_scope_policy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopePolicyBatchReport {
    /// Every change in the batch satisfies all scope-policy and uniqueness durability rules.
    Allowed,
    /// The batch must be refused before durable append.
    Refused(ScopePolicyRefusal),
}

impl ScopePolicyBatchReport {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed)
    }

    pub fn refusal(&self) -> Option<&ScopePolicyRefusal> {
        match self {
            Self::Allowed => None,
            Self::Refused(refusal) => Some(refusal),
        }
    }
}

fn permission_denied(reason: impl Into<String>) -> CollabError {
    CollabError::PermissionDenied {
        reason: reason.into(),
    }
}

fn canonical_cbor_bytes(value: &CanonicalValue) -> Result<Vec<u8>> {
    let cbor = collab_history::canonical_value_to_cbor(value)?;
    collab_codec::encode(&cbor).map_err(CollabError::from)
}

fn text_is_live_empty(state: &ProductionTextState) -> bool {
    state.scalar_len() == 0
        && state
            .inline_atoms()
            .iter()
            .all(|atom| atom.visible_scalar_index.is_none())
}

fn placement_action_to_protected(action: &PlacementAction) -> ProtectedAction {
    match action {
        PlacementAction::Attach { .. } => ProtectedAction::Attach,
        PlacementAction::Move { .. } => ProtectedAction::Move,
        PlacementAction::Detach => ProtectedAction::Detach,
        PlacementAction::Tombstone => ProtectedAction::Tombstone,
        PlacementAction::Restore { .. } => ProtectedAction::Restore,
    }
}

fn matches_scope_root_body(scope_root: &ScopeRootPolicy, definition: &ComponentDefinition) -> bool {
    scope_root.allowed_definitions.contains(definition.key())
        || scope_root
            .allowed_capabilities
            .iter()
            .any(|cap| definition.capabilities().contains(cap))
}

fn component_definition(
    kernel: &ComponentKernelMetadata,
    component_id: ComponentId,
) -> Option<&ComponentDefinition> {
    let component = kernel.generic_component(component_id)?;
    kernel
        .registry()
        .definition_by_hash(&component.definition_hash())
}

/// Evaluates one `scope_root.leading.entries` rule against live component fields and live owned
/// RText state, optionally substituting a proposed `SetField` write or non-empty text write.
fn matches_leading_entry_live(
    reads: MaterializedCowReads<'_>,
    component_id: ComponentId,
    entry: &ScopeRootLeadingEntry,
    field_override: Option<(&str, &MarkValue)>,
    non_empty_text_override: Option<&str>,
) -> Result<bool> {
    let Some(component) = reads.component_kernel.generic_component(component_id) else {
        return Ok(false);
    };
    if component.definition() != &entry.definition {
        return Ok(false);
    }
    for (field_name, expected) in &entry.field_equals {
        let actual = if let Some((override_field, override_value)) = field_override {
            if override_field == field_name {
                match override_value {
                    MarkValue::Clear => return Ok(false),
                    MarkValue::Set(value) => Some(value),
                }
            } else {
                component.visible_value(field_name)
            }
        } else {
            component.visible_value(field_name)
        };
        let Some(actual) = actual else {
            return Ok(false);
        };
        if canonical_cbor_bytes(actual)? != canonical_cbor_bytes(expected)? {
            return Ok(false);
        }
    }
    for text_field in &entry.empty_texts {
        if non_empty_text_override == Some(text_field.as_str()) {
            return Ok(false);
        }
        let Some(text_id) = component.owned_resources().get(text_field) else {
            return Ok(false);
        };
        let Some(text_state) = reads.texts.get(text_id) else {
            return Ok(false);
        };
        if !text_is_live_empty(text_state) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn matches_leading_live(
    reads: MaterializedCowReads<'_>,
    component_id: ComponentId,
    leading: &ScopeRootLeading,
    field_override: Option<(&str, &MarkValue)>,
    non_empty_text_override: Option<&str>,
) -> Result<bool> {
    for entry in &leading.entries {
        if matches_leading_entry_live(
            reads,
            component_id,
            entry,
            field_override,
            non_empty_text_override,
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Checks ADR-0027 Addition B Layer 2 live leading-prefix bounds for a `ScopeRoot` placement
/// (`Attach`, `Move`, or `Restore`).
fn check_scope_root_leading_placement_live(
    reads: MaterializedCowReads<'_>,
    scope_root: &ScopeRootPolicy,
    leading: &ScopeRootLeading,
    component_id: ComponentId,
    before: BlockRef,
    after: BlockRef,
) -> Result<bool> {
    let Some(definition) = component_definition(reads.component_kernel, component_id) else {
        return Ok(true);
    };
    let target = PlacementTarget::ScopeRoot;
    let kernel = reads.component_kernel;
    let self_idx = kernel.placement_child_index(&target, component_id);
    let slot_len = kernel.placement_children_len(&target).unwrap_or(0);
    let sib_len = slot_len - usize::from(self_idx.is_some());
    let find = |id: ComponentId| -> Option<usize> {
        if id == component_id {
            return None;
        }
        let raw = kernel.placement_child_index(&target, id)?;
        Some(if self_idx.is_some_and(|s| s < raw) {
            raw - 1
        } else {
            raw
        })
    };
    let left = match before {
        BlockRef::Start => Some(0usize),
        BlockRef::Component(id) => find(id).map(|idx| idx + 1),
        BlockRef::End => None,
    };
    let right = match after {
        BlockRef::End => Some(sib_len + 1),
        BlockRef::Component(id) => find(id).map(|idx| idx + 1),
        BlockRef::Start => None,
    };
    let index = match (left, right) {
        (Some(l), Some(r)) if l < r => r - 1,
        (Some(l), _) => l,
        (None, Some(r)) => r - 1,
        (None, None) => sib_len,
    };

    let in_body = matches_scope_root_body(scope_root, definition);
    let in_leading = matches_leading_live(reads, component_id, leading, None, None)?;
    let leading_max = usize::try_from(leading.max).unwrap_or(usize::MAX);
    let stop_at = match (in_leading, in_body) {
        (true, false) => leading_max,
        (false, true) => index.saturating_add(1),
        (true, true) => index.saturating_add(1).max(leading_max),
        (false, false) => return Ok(false),
    };
    let mut k_live = 0usize;
    if stop_at > 0 {
        for sibling_id in kernel
            .placement_children_iter(&target)
            .filter(|&id| id != component_id)
        {
            if matches_leading_live(reads, sibling_id, leading, None, None)? {
                k_live += 1;
                if k_live >= stop_at {
                    break;
                }
            } else {
                break;
            }
        }
    }
    let valid = match (in_leading, in_body) {
        (true, false) => index <= k_live && (k_live as u64) < leading.max,
        (false, true) => index >= k_live,
        (true, true) => index >= k_live || (k_live as u64) < leading.max,
        (false, false) => false,
    };
    Ok(valid)
}

/// Checks ADR-0027 Addition B Layer 2 live leading-prefix invariance for a `SetField`,
/// `InsertText`, or `InsertInline` targeting `component_id`.
fn check_scope_root_leading_mutation_live(
    reads: MaterializedCowReads<'_>,
    scope_root: &ScopeRootPolicy,
    leading: &ScopeRootLeading,
    component_id: ComponentId,
    field_override: Option<(&str, &MarkValue)>,
    non_empty_text_override: Option<&str>,
) -> Result<bool> {
    let Some(ComponentLifecycleState::Attached {
        target: PlacementTarget::ScopeRoot,
        index,
    }) = reads.component_kernel.placement_lifecycle(component_id)
    else {
        return Ok(true);
    };
    let Some(definition) = component_definition(reads.component_kernel, component_id) else {
        return Ok(true);
    };
    let in_leading_after = matches_leading_live(
        reads,
        component_id,
        leading,
        field_override,
        non_empty_text_override,
    )?;
    if in_leading_after {
        return Ok(true);
    }
    let in_body = matches_scope_root_body(scope_root, definition);
    if !in_body {
        return Ok(false);
    }
    // Even if this component is valid in the body, mutating it out of `leading` must not strand
    // a trailing leading-only sibling past the contiguous leading prefix.
    let pos = index as usize;
    for (idx, child_id) in reads
        .component_kernel
        .placement_children_iter(&PlacementTarget::ScopeRoot)
        .enumerate()
    {
        if !matches_leading_live(reads, child_id, leading, None, None)? {
            break;
        }
        if idx > pos {
            if let Some(later_def) = component_definition(reads.component_kernel, child_id) {
                if !matches_scope_root_body(scope_root, later_def) {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

#[cold]
#[inline(never)]
pub(crate) fn text_policy_refusal_detail(
    kernel: &ComponentKernelMetadata,
    reason: &'static str,
    text_id: TextId,
    mark: Option<&str>,
    inline: Option<&str>,
) -> collab_types::StructuredRefusalDetail {
    let owned = kernel.owned_text_field(text_id);
    let (component_id, field) = match owned {
        Some((owner_id, field_name)) => (Some(owner_id), Some(field_name)),
        None => (None, None),
    };
    collab_types::StructuredRefusalDetail::text_policy_refusal(
        "Structural",
        reason,
        component_id,
        field.as_deref(),
        mark,
        inline,
    )
}

fn check_text_policy_override_mark(
    kernel: &ComponentKernelMetadata,
    policy: &ScopePolicyV1,
    text_id: TextId,
    mark_key: &str,
) -> Result<bool> {
    let Some((owner_id, field_name)) = kernel.owned_text_field(text_id) else {
        return Ok(true);
    };
    let Some(owner) = kernel.generic_component(owner_id) else {
        return Ok(true);
    };
    let Some(ov) = policy.text_policy_override_for(owner.definition(), &field_name) else {
        return Ok(true);
    };
    if let Some(mask) = ov.allowed_marks_mask()? {
        if !mask.contains_mark_key(mark_key) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn check_text_policy_override_inline(
    kernel: &ComponentKernelMetadata,
    policy: &ScopePolicyV1,
    text_id: TextId,
    kind: collab_types::inline_catalog::InlineKind,
) -> Result<bool> {
    let Some((owner_id, field_name)) = kernel.owned_text_field(text_id) else {
        return Ok(true);
    };
    let Some(owner) = kernel.generic_component(owner_id) else {
        return Ok(true);
    };
    let Some(ov) = policy.text_policy_override_for(owner.definition(), &field_name) else {
        return Ok(true);
    };
    if let Some(mask) = ov.allowed_inlines_mask()? {
        if !mask.contains_inline_kind(kind) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Validates a local authoring [`Command`] against `authoring_privileges` and the effective
/// document `scope_policy` (ADR-0027 Tier 2 and Tier 3).
pub(crate) fn validate_local_command_against_policy(
    command: &Command,
    reads: MaterializedCowReads<'_>,
    privileges: AuthoringPrivileges,
) -> Result<()> {
    let kernel = reads.component_kernel;
    if let Command::SetScopePolicy(policy) = command {
        if !privileges.structural {
            return Err(permission_denied(
                "setting scope policy requires structural authoring privilege",
            ));
        }
        policy.validate()?;
        if !kernel.scope_policy().is_empty() {
            return Err(CollabError::Structural(
                "scope policy is already established in this scope".into(),
            ));
        }
        if kernel
            .explicit_placement_log()
            .values()
            .any(|entry| is_scope_root_placement_action(&entry.action))
        {
            return Err(CollabError::Structural(
                "scope policy cannot be set after a ScopeRoot placement".into(),
            ));
        }
        return Ok(());
    }

    let Some(policy) = kernel.effective_scope_policy() else {
        return Ok(());
    };

    // Tier 3: protected_definitions and op 131 registry checks when `!privileges.structural`.
    if !privileges.structural {
        match command {
            Command::AppendRegistryDefinitions { .. } => {
                return Err(permission_denied(
                    "appending registry definitions requires structural privilege",
                ));
            }
            Command::CreateComponent {
                definition,
                initial_fields,
                ..
            } => {
                let key = definition.definition_key();
                if policy.is_action_protected(&key, ProtectedAction::Create) {
                    return Err(permission_denied(format!(
                        "creating protected component {}@{} requires structural privilege",
                        key.type_id, key.schema_version
                    )));
                }
                for field in initial_fields.keys() {
                    if policy.is_field_protected(&key, field) {
                        return Err(permission_denied(format!(
                            "setting protected field {field} on {}@{} requires structural privilege",
                            key.type_id, key.schema_version
                        )));
                    }
                }
            }
            Command::AttachComponent { component_id, .. } => {
                if let Some(comp) = kernel.generic_component(*component_id) {
                    if policy.is_action_protected(comp.definition(), ProtectedAction::Attach) {
                        return Err(permission_denied(format!(
                            "attaching protected component {}@{} requires structural privilege",
                            comp.definition().type_id,
                            comp.definition().schema_version
                        )));
                    }
                }
            }
            Command::MoveComponent { component_id, .. } => {
                if let Some(comp) = kernel.generic_component(*component_id) {
                    if policy.is_action_protected(comp.definition(), ProtectedAction::Move) {
                        return Err(permission_denied(format!(
                            "moving protected component {}@{} requires structural privilege",
                            comp.definition().type_id,
                            comp.definition().schema_version
                        )));
                    }
                }
            }
            Command::DetachComponent { component_id } => {
                if let Some(comp) = kernel.generic_component(*component_id) {
                    if policy.is_action_protected(comp.definition(), ProtectedAction::Detach) {
                        return Err(permission_denied(format!(
                            "detaching protected component {}@{} requires structural privilege",
                            comp.definition().type_id,
                            comp.definition().schema_version
                        )));
                    }
                }
            }
            Command::TombstoneComponent { component_id } => {
                if let Some(comp) = kernel.generic_component(*component_id) {
                    if policy.is_action_protected(comp.definition(), ProtectedAction::Tombstone) {
                        return Err(permission_denied(format!(
                            "tombstoning protected component {}@{} requires structural privilege",
                            comp.definition().type_id,
                            comp.definition().schema_version
                        )));
                    }
                }
            }
            Command::RestoreComponent { component_id, .. } => {
                if let Some(comp) = kernel.generic_component(*component_id) {
                    if policy.is_action_protected(comp.definition(), ProtectedAction::Restore) {
                        return Err(permission_denied(format!(
                            "restoring protected component {}@{} requires structural privilege",
                            comp.definition().type_id,
                            comp.definition().schema_version
                        )));
                    }
                }
            }
            Command::SetField {
                component_id,
                field,
                ..
            } => {
                if let Some(comp) = kernel.generic_component(*component_id) {
                    if policy.is_field_protected(comp.definition(), field) {
                        return Err(permission_denied(format!(
                            "setting protected field {field} on {}@{} requires structural privilege",
                            comp.definition().type_id,
                            comp.definition().schema_version
                        )));
                    }
                }
            }
            _ => {}
        }
    }

    // Tier 2: text_policy_overrides on marks and inlines.
    match command {
        Command::SetMark { text_id, key, .. } | Command::ClearMark { text_id, key, .. }
            if !check_text_policy_override_mark(kernel, policy, *text_id, key)? =>
        {
            let detail = text_policy_refusal_detail(
                kernel,
                "text_policy_override_violation",
                *text_id,
                Some(key.as_str()),
                None,
            );
            return Err(CollabError::Structural(detail.message));
        }
        Command::InsertInline { text_id, kind, .. }
            if !check_text_policy_override_inline(kernel, policy, *text_id, *kind)? =>
        {
            let detail = text_policy_refusal_detail(
                kernel,
                "text_policy_override_violation",
                *text_id,
                None,
                Some(kind.id()),
            );
            return Err(CollabError::Structural(detail.message));
        }
        Command::AnchoredText(anchored) => match anchored.as_ref() {
            AnchoredTextCommand::SetMark { range, key, .. }
            | AnchoredTextCommand::ClearMark { range, key, .. }
                if !check_text_policy_override_mark(kernel, policy, range.start.text_id, key)? =>
            {
                let detail = text_policy_refusal_detail(
                    kernel,
                    "text_policy_override_violation",
                    range.start.text_id,
                    Some(key.as_str()),
                    None,
                );
                return Err(CollabError::Structural(detail.message));
            }
            _ => {}
        },
        _ => {}
    }

    // Tier 2 Addition B: live-state scope_root.leading checks.
    if let Some(scope_root) = policy.scope_root.as_ref() {
        if let Some(leading) = scope_root.leading.as_ref() {
            match command {
                Command::AttachComponent {
                    component_id,
                    target: PlacementTarget::ScopeRoot,
                    before,
                    after,
                }
                | Command::MoveComponent {
                    component_id,
                    target: PlacementTarget::ScopeRoot,
                    before,
                    after,
                }
                | Command::RestoreComponent {
                    component_id,
                    target: PlacementTarget::ScopeRoot,
                    before,
                    after,
                } if !check_scope_root_leading_placement_live(
                    reads,
                    scope_root,
                    leading,
                    *component_id,
                    *before,
                    *after,
                )? =>
                {
                    return Err(CollabError::ComponentKernel(
                        ComponentKernelError::InvalidPlacement,
                    ));
                }
                Command::SetField {
                    component_id,
                    field,
                    key: None,
                    value,
                } if !check_scope_root_leading_mutation_live(
                    reads,
                    scope_root,
                    leading,
                    *component_id,
                    Some((field.as_str(), value)),
                    None,
                )? =>
                {
                    return Err(CollabError::Structural(
                        "SetField violates scope_policy.scope_root.leading invariant".into(),
                    ));
                }
                Command::InsertText { text_id, text, .. } if !text.is_empty() => {
                    if let Some((owner_id, field_name)) = kernel.owned_text_field(*text_id) {
                        if !check_scope_root_leading_mutation_live(
                            reads,
                            scope_root,
                            leading,
                            owner_id,
                            None,
                            Some(field_name.as_str()),
                        )? {
                            return Err(CollabError::Structural(
                                "InsertText violates scope_policy.scope_root.leading empty_texts invariant"
                                    .into(),
                            ));
                        }
                    }
                }
                Command::AnchoredText(anchored) => {
                    if let AnchoredTextCommand::Insert { anchor, text } = anchored.as_ref() {
                        if !text.is_empty() {
                            if let Some((owner_id, field_name)) =
                                kernel.owned_text_field(anchor.text_id)
                            {
                                if !check_scope_root_leading_mutation_live(
                                    reads,
                                    scope_root,
                                    leading,
                                    owner_id,
                                    None,
                                    Some(field_name.as_str()),
                                )? {
                                    return Err(CollabError::Structural(
                                        "InsertText violates scope_policy.scope_root.leading empty_texts invariant"
                                            .into(),
                                    ));
                                }
                            }
                        }
                    }
                }
                Command::InsertInline { text_id, .. } => {
                    if let Some((owner_id, field_name)) = kernel.owned_text_field(*text_id) {
                        if !check_scope_root_leading_mutation_live(
                            reads,
                            scope_root,
                            leading,
                            owner_id,
                            None,
                            Some(field_name.as_str()),
                        )? {
                            return Err(CollabError::Structural(
                                "InsertInline violates scope_policy.scope_root.leading empty_texts invariant"
                                    .into(),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Ok(())
}

/// Checks one replicated operation against the live Tier 2 policy rules (`text_policy_overrides`
/// and Addition B `leading.entries` live checks) before that operation mutates `reads`.
fn check_operation_tier2_against_live(
    reads: MaterializedCowReads<'_>,
    change_id: ChangeId,
    operation: &Operation,
) -> Result<Option<ScopePolicyRefusal>> {
    let kernel = reads.component_kernel;
    let Some(policy) = kernel.effective_scope_policy() else {
        return Ok(None);
    };

    // Rule 4: text_policy_overrides on operations 34 and 35.
    match operation {
        Operation::TextMarkSpan(mark)
            if !check_text_policy_override_mark(kernel, policy, mark.text_id, &mark.key)? =>
        {
            let detail = text_policy_refusal_detail(
                kernel,
                "text_policy_override_violation",
                mark.text_id,
                Some(mark.key.as_str()),
                None,
            );
            return Ok(Some(ScopePolicyRefusal::PolicyViolation {
                change_id: Some(change_id),
                code: "TextPolicyOverrideViolation",
                detail: detail.message,
            }));
        }
        Operation::TextInsertInline(inline)
            if !check_text_policy_override_inline(kernel, policy, inline.text_id, inline.kind)? =>
        {
            let detail = text_policy_refusal_detail(
                kernel,
                "text_policy_override_violation",
                inline.text_id,
                None,
                Some(inline.kind.id()),
            );
            return Ok(Some(ScopePolicyRefusal::PolicyViolation {
                change_id: Some(change_id),
                code: "TextPolicyOverrideViolation",
                detail: detail.message,
            }));
        }
        _ => {}
    }

    // Rule 5: Addition B live-state leading checks.
    if let Some(scope_root) = policy.scope_root.as_ref() {
        if let Some(leading) = scope_root.leading.as_ref() {
            match operation {
                Operation::ComponentPlacement(placement) => match &placement.action {
                    PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before,
                        after,
                    }
                    | PlacementAction::Move {
                        target: PlacementTarget::ScopeRoot,
                        before,
                        after,
                    }
                    | PlacementAction::Restore {
                        target: PlacementTarget::ScopeRoot,
                        before,
                        after,
                    } if !check_scope_root_leading_placement_live(
                        reads,
                        scope_root,
                        leading,
                        placement.component_id,
                        *before,
                        *after,
                    )? =>
                    {
                        return Ok(Some(ScopePolicyRefusal::PolicyViolation {
                            change_id: Some(change_id),
                            code: "ScopeRootLeadingViolation",
                            detail: format!(
                                "placement of component {} violates scope_policy.scope_root.leading",
                                placement.component_id
                            ),
                        }));
                    }
                    _ => {}
                },
                Operation::ComponentSetField(set)
                    if set.key.is_none()
                        && !check_scope_root_leading_mutation_live(
                            reads,
                            scope_root,
                            leading,
                            set.component_id,
                            Some((set.field.as_str(), &set.value)),
                            None,
                        )? =>
                {
                    return Ok(Some(ScopePolicyRefusal::PolicyViolation {
                        change_id: Some(change_id),
                        code: "ScopeRootLeadingViolation",
                        detail: format!(
                            "SetField on {}.{} violates scope_policy.scope_root.leading",
                            set.component_id, set.field
                        ),
                    }));
                }
                Operation::TextInsertRun(insert) if !insert.utf8.is_empty() => {
                    if let Some((owner_id, field_name)) = kernel.owned_text_field(insert.text_id) {
                        if !check_scope_root_leading_mutation_live(
                            reads,
                            scope_root,
                            leading,
                            owner_id,
                            None,
                            Some(field_name.as_str()),
                        )? {
                            return Ok(Some(ScopePolicyRefusal::PolicyViolation {
                                change_id: Some(change_id),
                                code: "ScopeRootLeadingViolation",
                                detail: format!(
                                    "TextInsertRun on {owner_id}.{field_name} violates scope_policy.scope_root.leading empty_texts"
                                ),
                            }));
                        }
                    }
                }
                Operation::TextInsertInline(inline) => {
                    if let Some((owner_id, field_name)) = kernel.owned_text_field(inline.text_id) {
                        if !check_scope_root_leading_mutation_live(
                            reads,
                            scope_root,
                            leading,
                            owner_id,
                            None,
                            Some(field_name.as_str()),
                        )? {
                            return Ok(Some(ScopePolicyRefusal::PolicyViolation {
                                change_id: Some(change_id),
                                code: "ScopeRootLeadingViolation",
                                detail: format!(
                                    "TextInsertInline on {owner_id}.{field_name} violates scope_policy.scope_root.leading empty_texts"
                                ),
                            }));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Ok(None)
}

/// Returns the set of `ScopeRoot`-attached components whose live state violates `scope_root`
/// body-or-leading invariants (used after a fork-triggered rebuild so replay-order inversions
/// cannot strand or smuggle an invalid leading component).
fn scope_root_leading_live_violations(
    reads: MaterializedCowReads<'_>,
    scope_root: &ScopeRootPolicy,
    leading: &ScopeRootLeading,
) -> Result<BTreeSet<ComponentId>> {
    let mut violations = BTreeSet::new();
    let mut still_in_leading_prefix = true;
    for (idx, child_id) in reads
        .component_kernel
        .placement_children_iter(&PlacementTarget::ScopeRoot)
        .enumerate()
    {
        let in_leading = matches_leading_live(reads, child_id, leading, None, None)?;
        let valid_leading = still_in_leading_prefix && (idx as u64) < leading.max && in_leading;
        if !valid_leading {
            still_in_leading_prefix = false;
            let in_body = component_definition(reads.component_kernel, child_id)
                .is_some_and(|def| matches_scope_root_body(scope_root, def));
            if !in_body {
                violations.insert(child_id);
            }
        }
    }
    Ok(violations)
}

/// Replays `graph.replay_order()` from `rebuild_base` op-by-op, enforcing Tier 2 live policy
/// checks before applying every operation of every change in `checked_ids` (e.g., submitted batch
/// changes or newly promoted changes on a lower-`ChangeId` actor-fork rebuild).
fn rebuild_materialized_state_checking_tier2(
    graph: &ChangeGraph,
    rebuild_base: Option<&MaterializedState>,
    checked_ids: &BTreeSet<ChangeId>,
) -> Result<std::result::Result<MaterializedState, ScopePolicyRefusal>> {
    let order = graph.replay_order();
    if order.len() != graph.accepted().len() {
        return Err(CollabError::Structural(
            "accepted change graph cannot be fully replayed".into(),
        ));
    }
    let mut rebuilt = rebuild_base.cloned().unwrap_or_default();
    let causal = GraphCausalContext::new(graph);
    for id in order {
        let record = graph.record(&id).ok_or(CollabError::UnknownChange)?;
        let check_tier2 = checked_ids.contains(&id);
        for (op_idx, op) in record.body().operations().iter().enumerate() {
            let op_id = record.body().operation_id(op_idx)?;
            if check_tier2 {
                let reads = MaterializedCowReads {
                    component_kernel: &rebuilt.component_kernel,
                    texts: CowRead::Base(rebuilt.texts.as_map()),
                    comments: CowRead::Base(rebuilt.comments.as_map()),
                };
                if let Some(refusal) = check_operation_tier2_against_live(reads, id, op)? {
                    return Ok(Err(refusal));
                }
            }
            apply_operation_to_materialized(
                MaterializedRefsMut::shared(
                    &mut rebuilt.component_kernel,
                    &mut rebuilt.texts,
                    &mut rebuilt.comments,
                ),
                op_id,
                record.body().scope_id(),
                op,
                &causal,
            )?;
        }
        let mut touched = Touched::default();
        touched.add_record(record);
        validate_staged_change(
            &rebuilt.component_kernel,
            CowRead::Base(rebuilt.texts.as_map()),
            CowRead::Base(rebuilt.comments.as_map()),
            record.body().scope_id(),
            &touched,
            &causal,
        )?;
    }
    rebuilt.component_kernel.flatten_layers();
    Ok(Ok(rebuilt))
}

/// Topologically orders `records` by their intra-batch dependencies (breaking ties by `ChangeId`),
/// leaving any remaining records (e.g. cycle or external-dependency order) appended stably.
fn order_batch_topologically<'a>(records: &[&'a ChangeRecord]) -> Vec<&'a ChangeRecord> {
    let by_id: BTreeMap<ChangeId, &'a ChangeRecord> =
        records.iter().map(|rec| (rec.id(), *rec)).collect();
    let mut indegree: BTreeMap<ChangeId, usize> = by_id.keys().map(|&id| (id, 0usize)).collect();
    let mut dependents: BTreeMap<ChangeId, Vec<ChangeId>> = BTreeMap::new();

    for (&id, rec) in &by_id {
        for dep in rec.body().dependencies() {
            if by_id.contains_key(dep) {
                *indegree.get_mut(&id).expect("id present") += 1;
                dependents.entry(*dep).or_default().push(id);
            }
        }
    }

    let mut ready: BTreeSet<ChangeId> = indegree
        .iter()
        .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
        .collect();
    let mut ordered = Vec::with_capacity(by_id.len());
    let mut emitted = BTreeSet::new();
    while let Some(next) = ready.pop_first() {
        emitted.insert(next);
        ordered.push(by_id[&next]);
        if let Some(children) = dependents.get(&next) {
            for &child in children {
                let deg = indegree.get_mut(&child).expect("child present");
                *deg -= 1;
                if *deg == 0 {
                    ready.insert(child);
                }
            }
        }
    }
    for (&id, &rec) in &by_id {
        if !emitted.contains(&id) {
            ordered.push(rec);
        }
    }
    ordered
}

fn matches_leading_immutable_kernel(
    kernel: &ComponentKernelMetadata,
    component_id: ComponentId,
    definition: &ComponentDefinition,
    leading: &ScopeRootLeading,
) -> Result<bool> {
    let Some(component) = kernel.generic_component(component_id) else {
        return Ok(false);
    };
    for entry in &leading.entries {
        if &entry.definition != definition.key() {
            continue;
        }
        let mut matched = true;
        for (field_name, expected) in &entry.field_equals {
            let is_immutable = matches!(
                definition.fields().get(field_name).map(|spec| &spec.kind),
                Some(ComponentFieldKind::ProfileState {
                    immutable: true,
                    ..
                })
            );
            if is_immutable {
                let Some(actual) = component.visible_value(field_name) else {
                    matched = false;
                    break;
                };
                if canonical_cbor_bytes(actual)? != canonical_cbor_bytes(expected)? {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            return Ok(true);
        }
    }
    Ok(false)
}

fn leaving_slot_violates_minimum(
    kernel: &ComponentKernelMetadata,
    component_id: ComponentId,
) -> bool {
    let Some(ComponentLifecycleState::Attached {
        target: previous, ..
    }) = kernel.placement_lifecycle(component_id)
    else {
        return false;
    };
    let PlacementTarget::ComponentSlot { parent, slot } = &previous else {
        return false;
    };
    let Some(owner_def) = component_definition(kernel, *parent) else {
        return false;
    };
    let Some(spec) = owner_def.slot(slot) else {
        return false;
    };
    if spec.min == 0 {
        return false;
    }
    let length = kernel.placement_children_len(&previous).unwrap_or(0) as u64;
    length <= spec.min
}

impl DocumentRuntime {
    /// Validates a candidate batch of changes against this runtime's scope policy,
    /// `unique_among_siblings` constraints, and the caller's [`AuthoringPrivileges`] BEFORE
    /// durable append (ADR-0027 durability-point gate for `collab-relay`).
    ///
    /// Rules enforced in precedence order:
    /// 1. Operation `132` or any `protected_definitions` action/field without
    ///    `privileges.structural` -> [`ScopePolicyRefusal::StructuralPermissionRequired`]
    ///    (relay maps to `Nack("Forbidden")`).
    /// 2. Conflicting operation `132` when `scope_policy` already has an entry ->
    ///    [`ScopePolicyRefusal::PolicyViolation`] (`code: "ConflictingScopePolicy"`).
    /// 3. Any new `DuplicateSiblingKey` (always) or `SlotConstraintViolation` (when `scope_policy`
    ///    is active) introduced by the batch -> [`ScopePolicyRefusal::PolicyViolation`].
    /// 4. Any `text_policy_overrides` violation in operations `34`/`35` ->
    ///    [`ScopePolicyRefusal::PolicyViolation`] (`code: "TextPolicyOverrideViolation"`).
    /// 5. Any live Addition B `leading.entries` `field_equals`/`empty_texts` violation on
    ///    `Attach`/`Move`/`Restore`/`SetField`/`TextInsertRun`/`TextInsertInline` ->
    ///    [`ScopePolicyRefusal::PolicyViolation`] (`code: "ScopeRootLeadingViolation"`).
    pub fn validate_batch_against_scope_policy(
        &self,
        records: &[ChangeRecord],
        privileges: AuthoringPrivileges,
    ) -> Result<ScopePolicyBatchReport> {
        let mut seen_ids = BTreeSet::new();
        let mut new_records: Vec<&ChangeRecord> = Vec::new();
        for record in records {
            let id = record.id();
            if self.graph.contains_change(&id) || !seen_ids.insert(id) {
                continue;
            }
            new_records.push(record);
        }
        if new_records.is_empty() {
            return Ok(ScopePolicyBatchReport::Allowed);
        }
        let ordered = order_batch_topologically(&new_records);

        // Pre-index ComponentIds created within this batch so Rule 1 can resolve protected
        // placement/field operations targeting components created earlier in the same batch.
        let mut batch_created_defs: BTreeMap<ComponentId, DefinitionKey> = BTreeMap::new();
        for record in &ordered {
            for (op_idx, op) in record.body().operations().iter().enumerate() {
                if let Operation::ComponentCreate(create) = op {
                    if let Ok(op_id) = record.body().operation_id(op_idx) {
                        if let Ok(comp_id) = collab_history::component_id_for_create(op_id) {
                            batch_created_defs.insert(comp_id, create.definition.definition_key());
                        }
                    }
                }
            }
        }

        // Rule 1: Structural permission gate (`Forbidden`).
        if !privileges.structural {
            let effective = self.effective_scope_policy();
            for record in &ordered {
                let change_id = record.id();
                for op in record.body().operations() {
                    match op {
                        Operation::ScopePolicySet(_) => {
                            return Ok(ScopePolicyBatchReport::Refused(
                                ScopePolicyRefusal::StructuralPermissionRequired {
                                    change_id,
                                    detail: "operation 132 requires structural permission".into(),
                                },
                            ));
                        }
                        Operation::RegistryAppend(_) => {
                            return Ok(ScopePolicyBatchReport::Refused(
                                ScopePolicyRefusal::StructuralPermissionRequired {
                                    change_id,
                                    detail: "operation 131 requires structural permission".into(),
                                },
                            ));
                        }
                        Operation::ComponentCreate(create) => {
                            if let Some(policy) = effective {
                                let key = create.definition.definition_key();
                                if policy.is_action_protected(&key, ProtectedAction::Create) {
                                    return Ok(ScopePolicyBatchReport::Refused(
                                        ScopePolicyRefusal::StructuralPermissionRequired {
                                            change_id,
                                            detail: format!(
                                                "creating protected component {}@{} requires structural permission",
                                                key.type_id, key.schema_version
                                            ),
                                        },
                                    ));
                                }
                                for field in create.initial_fields.keys() {
                                    if policy.is_field_protected(&key, field) {
                                        return Ok(ScopePolicyBatchReport::Refused(
                                            ScopePolicyRefusal::StructuralPermissionRequired {
                                                change_id,
                                                detail: format!(
                                                    "setting protected initial field {field} on {}@{} requires structural permission",
                                                    key.type_id, key.schema_version
                                                ),
                                            },
                                        ));
                                    }
                                }
                            }
                        }
                        Operation::ComponentPlacement(placement) => {
                            if let Some(policy) = effective {
                                let key = self
                                    .component_kernel
                                    .generic_component(placement.component_id)
                                    .map(|comp| comp.definition().clone())
                                    .or_else(|| {
                                        batch_created_defs.get(&placement.component_id).cloned()
                                    });
                                if let Some(key) = key {
                                    let action = placement_action_to_protected(&placement.action);
                                    if policy.is_action_protected(&key, action) {
                                        return Ok(ScopePolicyBatchReport::Refused(
                                            ScopePolicyRefusal::StructuralPermissionRequired {
                                                change_id,
                                                detail: format!(
                                                    "{} on protected component {}@{} requires structural permission",
                                                    action.as_str(),
                                                    key.type_id,
                                                    key.schema_version
                                                ),
                                            },
                                        ));
                                    }
                                }
                            }
                        }
                        Operation::ComponentSetField(set) => {
                            if let Some(policy) = effective {
                                let key = self
                                    .component_kernel
                                    .generic_component(set.component_id)
                                    .map(|comp| comp.definition().clone())
                                    .or_else(|| batch_created_defs.get(&set.component_id).cloned());
                                if let Some(key) = key {
                                    if policy.is_field_protected(&key, &set.field) {
                                        return Ok(ScopePolicyBatchReport::Refused(
                                            ScopePolicyRefusal::StructuralPermissionRequired {
                                                change_id,
                                                detail: format!(
                                                    "set_field on protected field {}.{} ({}@{}) requires structural permission",
                                                    set.component_id,
                                                    set.field,
                                                    key.type_id,
                                                    key.schema_version
                                                ),
                                            },
                                        ));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // Rule 2: Conflicting operation 132 when a scope policy is already established.
        let mut has_policy = !self.scope_policy().is_empty();
        for record in &ordered {
            for op in record.body().operations() {
                if matches!(op, Operation::ScopePolicySet(_)) {
                    if has_policy {
                        return Ok(ScopePolicyBatchReport::Refused(
                            ScopePolicyRefusal::PolicyViolation {
                                change_id: Some(record.id()),
                                code: "ConflictingScopePolicy",
                                detail: "a scope policy is already established in this scope"
                                    .into(),
                            },
                        ));
                    }
                    has_policy = true;
                }
            }
        }

        // Fast path (zero runtime clone) when no structural/component/policy ops and no actor
        // clock forks are in the batch.
        let mut seen_clocks: BTreeSet<(ActorId, u64)> = BTreeSet::new();
        let needs_scratch = ordered.iter().any(|record| {
            let clock = (record.body().actor_id(), record.body().actor_sequence());
            let is_actor_fork = self
                .graph
                .change_id_for_actor_clock(clock.0, clock.1)
                .is_some()
                || !seen_clocks.insert(clock);
            is_actor_fork
                || record.body().operations().iter().any(|op| {
                    matches!(
                        op,
                        Operation::ComponentPlacement(_)
                            | Operation::ComponentCreate(_)
                            | Operation::ComponentSetField(_)
                            | Operation::RegistryAppend(_)
                            | Operation::ScopePolicySet(_)
                    )
                })
        });
        if !needs_scratch {
            if self.effective_scope_policy().is_none() {
                return Ok(ScopePolicyBatchReport::Allowed);
            }
            let reads = MaterializedCowReads {
                component_kernel: &self.component_kernel,
                texts: CowRead::Base(self.texts.as_map()),
                comments: CowRead::Base(self.comments.as_map()),
            };
            for record in &ordered {
                for op in record.body().operations() {
                    if let Some(refusal) =
                        check_operation_tier2_against_live(reads, record.id(), op)?
                    {
                        return Ok(ScopePolicyBatchReport::Refused(refusal));
                    }
                }
            }
            return Ok(ScopePolicyBatchReport::Allowed);
        }

        // Full op-by-op causal simulation on a scratch clone for Rules 3, 4, and 5.
        let mut scratch = self.clone();
        let diags_before: BTreeSet<(OperationId, ComponentId, PlacementConflictReason)> = scratch
            .component_kernel
            .placement_diagnostics()
            .unwrap_or(&[])
            .iter()
            .map(|d| (d.operation_id, d.component_id, d.reason))
            .collect();
        let leading_violations_before: BTreeSet<ComponentId> = if let Some((scope_root, leading)) =
            self.effective_scope_policy()
                .and_then(|p| p.scope_root.as_ref())
                .and_then(|sr| sr.leading.as_ref().map(|l| (sr, l)))
        {
            let reads = MaterializedCowReads {
                component_kernel: &self.component_kernel,
                texts: CowRead::Base(self.texts.as_map()),
                comments: CowRead::Base(self.comments.as_map()),
            };
            scope_root_leading_live_violations(reads, scope_root, leading)?
        } else {
            BTreeSet::new()
        };

        let mut checked_ids: BTreeSet<ChangeId> =
            ordered.iter().map(|record| record.id()).collect();
        let mut did_rebuild = false;
        let mut pending_queue: VecDeque<&ChangeRecord> = ordered.into_iter().collect();
        let mut progress = true;
        while progress && !pending_queue.is_empty() {
            progress = false;
            let remaining = pending_queue.len();
            for _ in 0..remaining {
                let Some(record) = pending_queue.pop_front() else {
                    break;
                };
                if !scratch.graph.causal_dependencies_ready(record) {
                    pending_queue.push_back(record);
                    continue;
                }
                progress = true;
                let record_arc = Arc::new(record.clone());
                match scratch
                    .graph
                    .ingest_for_runtime(Arc::clone(&record_arc), &scratch.config)?
                {
                    IngestStatus::Accepted {
                        promoted,
                        rebuild_required,
                    } => {
                        checked_ids.extend(promoted.iter().copied());
                        if rebuild_required {
                            did_rebuild = true;
                            match rebuild_materialized_state_checking_tier2(
                                &scratch.graph,
                                scratch.rebuild_base.as_ref(),
                                &checked_ids,
                            )? {
                                Ok(rebuilt) => scratch.install_materialized(rebuilt),
                                Err(refusal) => {
                                    return Ok(ScopePolicyBatchReport::Refused(refusal));
                                }
                            }
                        } else {
                            for promoted_id in promoted {
                                let Some(promoted_rec) =
                                    scratch.graph.record(&promoted_id).cloned()
                                else {
                                    continue;
                                };
                                for (op_idx, op) in
                                    promoted_rec.body().operations().iter().enumerate()
                                {
                                    let op_id = promoted_rec.body().operation_id(op_idx)?;
                                    let reads = MaterializedCowReads {
                                        component_kernel: &scratch.component_kernel,
                                        texts: CowRead::Base(scratch.texts.as_map()),
                                        comments: CowRead::Base(scratch.comments.as_map()),
                                    };
                                    if let Some(refusal) =
                                        check_operation_tier2_against_live(reads, promoted_id, op)?
                                    {
                                        return Ok(ScopePolicyBatchReport::Refused(refusal));
                                    }
                                    let causal = GraphCausalContext::new(&scratch.graph);
                                    apply_operation_to_materialized(
                                        MaterializedRefsMut::shared(
                                            &mut scratch.component_kernel,
                                            &mut scratch.texts,
                                            &mut scratch.comments,
                                        ),
                                        op_id,
                                        promoted_rec.body().scope_id(),
                                        op,
                                        &causal,
                                    )?;
                                    scratch.component_kernel.flatten_layers();
                                }
                            }
                        }
                    }
                    IngestStatus::Pending
                    | IngestStatus::Duplicate
                    | IngestStatus::Quarantined { .. } => {}
                }
            }
        }

        // After a fork-triggered rebuild, also guard against replay-order inversions where a
        // batch change mutated a component before an already-accepted concurrent Attach placed it
        // into ScopeRoot.
        if did_rebuild {
            if let Some((scope_root, leading)) = scratch
                .effective_scope_policy()
                .and_then(|p| p.scope_root.as_ref())
                .and_then(|sr| sr.leading.as_ref().map(|l| (sr, l)))
            {
                let reads = MaterializedCowReads {
                    component_kernel: &scratch.component_kernel,
                    texts: CowRead::Base(scratch.texts.as_map()),
                    comments: CowRead::Base(scratch.comments.as_map()),
                };
                for comp_id in scope_root_leading_live_violations(reads, scope_root, leading)? {
                    if !leading_violations_before.contains(&comp_id) {
                        return Ok(ScopePolicyBatchReport::Refused(
                            ScopePolicyRefusal::PolicyViolation {
                                change_id: None,
                                code: "ScopeRootLeadingViolation",
                                detail: format!(
                                    "rebuilt state leaves component {comp_id} in violation of scope_policy.scope_root.leading"
                                ),
                            },
                        ));
                    }
                }
            }
        }

        // Rule 3: New DuplicateSiblingKey (always) or SlotConstraintViolation (when scope_policy
        // is active) diagnostics introduced by the batch.
        let policy_active = !scratch.scope_policy().is_empty();
        for diag in scratch
            .component_kernel
            .placement_diagnostics()
            .unwrap_or(&[])
        {
            let change_id = scratch.graph.change_id_for_actor_clock(
                diag.operation_id.actor_id,
                diag.operation_id.actor_sequence,
            );
            let is_from_batch = change_id.is_some_and(|id| checked_ids.contains(&id));
            if !is_from_batch
                && diags_before.contains(&(diag.operation_id, diag.component_id, diag.reason))
            {
                continue;
            }
            match diag.reason {
                PlacementConflictReason::DuplicateSiblingKey => {
                    return Ok(ScopePolicyBatchReport::Refused(
                        ScopePolicyRefusal::PolicyViolation {
                            change_id,
                            code: "DuplicateSiblingKey",
                            detail: format!(
                                "component {} collides with a sibling on a unique_among_siblings field",
                                diag.component_id
                            ),
                        },
                    ));
                }
                PlacementConflictReason::SlotConstraintViolation if policy_active => {
                    return Ok(ScopePolicyBatchReport::Refused(
                        ScopePolicyRefusal::PolicyViolation {
                            change_id,
                            code: "SlotConstraintViolation",
                            detail: format!(
                                "component {} violates scope_policy or slot placement constraints",
                                diag.component_id
                            ),
                        },
                    ));
                }
                _ => {}
            }
        }

        Ok(ScopePolicyBatchReport::Allowed)
    }

    /// Classifies a `ComponentKernelError::InvalidPlacement` returned while executing `commands`
    /// under `actor_id` and `privileges`, distinguishing genuine scope-policy / sibling-uniqueness
    /// refusals (`Some(ScopePolicyRefusal)`) from non-policy placement errors (`None`, e.g.
    /// `InvalidAnchorOrder`, `root_placeable: false`, `InvalidLifecycleTransition`, `CycleDetected`,
    /// `TargetUnavailable`, or non-policy slot constraints).
    pub fn classify_invalid_placement_for_commands(
        &self,
        actor_id: ActorId,
        commands: &[Command],
        privileges: AuthoringPrivileges,
    ) -> Option<ScopePolicyRefusal> {
        let mut scratch = self.clone();
        scratch.set_actor(actor_id);
        scratch.set_authoring_privileges(privileges);
        let handle = scratch
            .begin_transaction(TransactionMetadata::default())
            .ok()?;

        for command in commands {
            match scratch.execute(handle, command.clone()) {
                Ok(_) => continue,
                Err(CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)) => {
                    let (component_id, action) = match command {
                        Command::AttachComponent {
                            component_id,
                            target,
                            before,
                            after,
                        } => (
                            *component_id,
                            PlacementAction::Attach {
                                target: target.clone(),
                                before: *before,
                                after: *after,
                            },
                        ),
                        Command::MoveComponent {
                            component_id,
                            target,
                            before,
                            after,
                        } => (
                            *component_id,
                            PlacementAction::Move {
                                target: target.clone(),
                                before: *before,
                                after: *after,
                            },
                        ),
                        Command::RestoreComponent {
                            component_id,
                            target,
                            before,
                            after,
                        } => (
                            *component_id,
                            PlacementAction::Restore {
                                target: target.clone(),
                                before: *before,
                                after: *after,
                            },
                        ),
                        Command::DetachComponent { component_id } => {
                            (*component_id, PlacementAction::Detach)
                        }
                        Command::TombstoneComponent { component_id } => {
                            (*component_id, PlacementAction::Tombstone)
                        }
                        _ => return None,
                    };

                    let Self {
                        texts,
                        comments,
                        component_kernel,
                        open_transactions,
                        ..
                    } = &mut scratch;
                    let transaction = open_transactions.get_mut(&handle)?;
                    component_kernel.fork_placement(&mut transaction.layers);
                    let mounted = component_kernel.mount(&mut transaction.layers);
                    let outcome = (|| -> Option<ScopePolicyRefusal> {
                        let skip_reason = component_kernel
                            .placement_would_skip(component_id, &action)
                            .ok()
                            .flatten();
                        match skip_reason {
                            Some(PlacementConflictReason::DuplicateSiblingKey) => {
                                Some(ScopePolicyRefusal::PolicyViolation {
                                    change_id: None,
                                    code: "DuplicateSiblingKey",
                                    detail: format!(
                                        "component {component_id} collides with a sibling on a unique_among_siblings field"
                                    ),
                                })
                            }
                            Some(PlacementConflictReason::SlotConstraintViolation) => {
                                let target = match &action {
                                    PlacementAction::Attach { target, .. }
                                    | PlacementAction::Move { target, .. }
                                    | PlacementAction::Restore { target, .. } => target,
                                    PlacementAction::Detach | PlacementAction::Tombstone => {
                                        return None;
                                    }
                                };
                                if !matches!(target, PlacementTarget::ScopeRoot) {
                                    return None;
                                }
                                let def = component_definition(component_kernel, component_id)?;
                                if !def.root_placeable() {
                                    return None;
                                }
                                let scope_root = component_kernel
                                    .effective_scope_policy()
                                    .and_then(|policy| policy.scope_root.as_ref())?;
                                let already_at_root = matches!(
                                    component_kernel.placement_lifecycle(component_id),
                                    Some(ComponentLifecycleState::Attached {
                                        target: PlacementTarget::ScopeRoot,
                                        ..
                                    })
                                );
                                let root_len = component_kernel
                                    .placement_children_len(&PlacementTarget::ScopeRoot)
                                    .unwrap_or(0)
                                    as u64;
                                let exceeds_root_max = scope_root
                                    .max
                                    .is_some_and(|max| !already_at_root && root_len >= max);
                                let in_body = matches_scope_root_body(scope_root, def);
                                let in_leading_immutable =
                                    scope_root.leading.as_ref().is_some_and(|leading| {
                                        matches_leading_immutable_kernel(
                                            component_kernel,
                                            component_id,
                                            def,
                                            leading,
                                        )
                                        .unwrap_or(false)
                                    });
                                if exceeds_root_max || (!in_body && !in_leading_immutable) {
                                    return Some(ScopePolicyRefusal::PolicyViolation {
                                        change_id: None,
                                        code: "ScopeRootPolicyViolation",
                                        detail: format!(
                                            "placement of component {component_id} violates scope_policy.scope_root"
                                        ),
                                    });
                                }
                                if leaving_slot_violates_minimum(component_kernel, component_id) {
                                    return None;
                                }
                                Some(ScopePolicyRefusal::PolicyViolation {
                                    change_id: None,
                                    code: "ScopeRootPolicyViolation",
                                    detail: format!(
                                        "placement of component {component_id} violates scope_policy.scope_root"
                                    ),
                                })
                            }
                            Some(
                                PlacementConflictReason::InvalidAnchorOrder
                                | PlacementConflictReason::InvalidLifecycleTransition
                                | PlacementConflictReason::CycleDetected
                                | PlacementConflictReason::TargetUnavailable,
                            ) => None,
                            None => {
                                let (target, before, after) = match &action {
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
                                    } => (target, *before, *after),
                                    PlacementAction::Detach | PlacementAction::Tombstone => {
                                        return None;
                                    }
                                };
                                if !matches!(target, PlacementTarget::ScopeRoot) {
                                    return None;
                                }
                                let scope_root = component_kernel
                                    .effective_scope_policy()
                                    .and_then(|policy| policy.scope_root.as_ref())?;
                                let leading = scope_root.leading.as_ref()?;
                                let reads = MaterializedCowReads {
                                    component_kernel: &*component_kernel,
                                    texts: CowRead::Overlay {
                                        base: texts.as_map(),
                                        overlay: &transaction.stage.texts.entries,
                                    },
                                    comments: CowRead::Overlay {
                                        base: comments.as_map(),
                                        overlay: &transaction.stage.comments.entries,
                                    },
                                };
                                if matches!(
                                    check_scope_root_leading_placement_live(
                                        reads,
                                        scope_root,
                                        leading,
                                        component_id,
                                        before,
                                        after,
                                    ),
                                    Ok(false)
                                ) {
                                    Some(ScopePolicyRefusal::PolicyViolation {
                                        change_id: None,
                                        code: "ScopeRootLeadingViolation",
                                        detail: format!(
                                            "placement of component {component_id} violates scope_policy.scope_root.leading"
                                        ),
                                    })
                                } else {
                                    None
                                }
                            }
                        }
                    })();
                    component_kernel.unmount(&mut transaction.layers, mounted);
                    return outcome;
                }
                Err(_) => return None,
            }
        }
        None
    }
}
