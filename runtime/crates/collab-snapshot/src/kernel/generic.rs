//! The generic component store of RM4.5 R1 and R2c: components of the three profiles of ADR-0022
//! decision 5 (`core.generic.v1`, `core.dataset.v3`, and `core.derived-view.v1`) created by
//! operation 129, their causal registers written by operation 130, and their canonical encoding
//! (ADR-0022 decisions 2 to 4, rules I1 to I4, C1 to C7, P1 to P7, R1 to R6). The dataset rules of
//! ADR-0023 live in `dataset.rs`.
//!
//! The store lives in `ComponentKernelMetadata` next to the registry and the placement log. It is
//! rebuilt from the canonical envelopes at snapshot admission, and every register write is applied
//! through [`ProfileRegister::apply`] with the causal context of the operation.

use super::*;
use collab_history::{component_id_for_create, owned_text_id_for_create, root_text_id_for_create};
use collab_types::{
    ComponentCreate, ComponentSetField, MarkValue, ProfileCandidate, ProfileRegister,
    RegisterApplied,
};

/// The durable state of one field of a generic component (ADR-0022 decision 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenericFieldState {
    /// A `profile_state` field: one register.
    Value(ProfileRegister),
    /// A `profile_map` field: one register per key. A key that was never written is absent.
    Map(BTreeMap<String, ProfileRegister>),
}

/// A component of one of the three profiles. Its identity is derived from the creating operation
/// 129 (rule I1), and its owned texts are derived from the same operation (rule I3).
#[derive(Debug, PartialEq, Eq)]
pub struct GenericComponent {
    pub(crate) component_id: ComponentId,
    pub(crate) definition: ComponentDefinitionKey,
    pub(crate) definition_hash: [u8; 32],
    pub(crate) state_scope_id: ScopeId,
    pub(crate) created_by: OperationId,
    pub(crate) fields: BTreeMap<String, GenericFieldState>,
    pub(crate) owned_resources: BTreeMap<String, TextId>,
    pub(crate) references: BTreeMap<String, ComponentReference>,
    /// Unknown extension data of the envelope, preserved as read (SPEC-003 section 2).
    pub(crate) extensions: BTreeMap<String, CanonicalValue>,
}

impl Clone for GenericComponent {
    fn clone(&self) -> Self {
        crate::instrumentation::count(crate::instrumentation::Counter::ComponentClones);
        Self {
            component_id: self.component_id,
            definition: self.definition.clone(),
            definition_hash: self.definition_hash,
            state_scope_id: self.state_scope_id,
            created_by: self.created_by,
            fields: self.fields.clone(),
            owned_resources: self.owned_resources.clone(),
            references: self.references.clone(),
            extensions: self.extensions.clone(),
        }
    }
}

impl GenericComponent {
    pub fn component_id(&self) -> ComponentId {
        self.component_id
    }

    pub fn definition(&self) -> &ComponentDefinitionKey {
        &self.definition
    }

    pub fn created_by(&self) -> OperationId {
        self.created_by
    }

    pub fn fields(&self) -> &BTreeMap<String, GenericFieldState> {
        &self.fields
    }

    pub fn owned_resources(&self) -> &BTreeMap<String, TextId> {
        &self.owned_resources
    }

    /// The hash of the definition that the component is pinned to (rule R-c).
    pub fn definition_hash(&self) -> [u8; 32] {
        self.definition_hash
    }

    /// The references of the component, by field name.
    pub fn references(&self) -> &BTreeMap<String, ComponentReference> {
        &self.references
    }

    /// The visible value of a `profile_state` field (rule R3). `None` when the field was never
    /// written or its greatest candidate is Clear.
    pub fn visible_value(&self, field: &str) -> Option<&CanonicalValue> {
        match self.fields.get(field)? {
            GenericFieldState::Value(register) => register.visible_value(),
            GenericFieldState::Map(_) => None,
        }
    }

    /// The visible value of one `profile_map` key (rule R3).
    pub fn visible_map_value(&self, field: &str, key: &str) -> Option<&CanonicalValue> {
        match self.fields.get(field)? {
            GenericFieldState::Map(entries) => entries.get(key)?.visible_value(),
            GenericFieldState::Value(_) => None,
        }
    }
}

/// The identities that operation 129 created, in creation order: the component, then one owned
/// text per owned field in field-name order (ADR-0022 rules I1 and I3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericCreated {
    pub component_id: ComponentId,
    pub owned_texts: Vec<(String, TextId)>,
}

/// Canonical form of an OperationId: `[actor-id, actor-sequence, operation-index]`.
fn operation_id_canonical(operation: OperationId) -> CanonicalValue {
    CanonicalValue::Array(vec![
        CanonicalValue::Bytes(operation.actor_id.as_bytes().to_vec()),
        CanonicalValue::Int(i128::from(operation.actor_sequence)),
        CanonicalValue::Int(i128::from(operation.operation_index)),
    ])
}

fn operation_id_from_canonical(value: &CanonicalValue) -> Result<OperationId> {
    let CanonicalValue::Array(items) = value else {
        return Err(Error::InvalidEnvelope.into());
    };
    let [CanonicalValue::Bytes(actor), CanonicalValue::Int(sequence), CanonicalValue::Int(index)] =
        items.as_slice()
    else {
        return Err(Error::InvalidEnvelope.into());
    };
    let actor = ActorId::try_from_slice(actor).map_err(|_| Error::InvalidEnvelope)?;
    let sequence = u64::try_from(*sequence).map_err(|_| Error::InvalidEnvelope)?;
    let index = u32::try_from(*index).map_err(|_| Error::InvalidEnvelope)?;
    OperationId::new(actor, sequence, index)
}

/// Canonical form of a mark-value: `[0]` is Clear and `[1, value]` is Set (wire-protocol.cddl).
fn mark_value_canonical(value: &MarkValue) -> CanonicalValue {
    match value {
        MarkValue::Clear => CanonicalValue::Array(vec![CanonicalValue::Int(0)]),
        MarkValue::Set(value) => CanonicalValue::Array(vec![CanonicalValue::Int(1), value.clone()]),
    }
}

fn mark_value_from_canonical(value: &CanonicalValue) -> Result<MarkValue> {
    let CanonicalValue::Array(items) = value else {
        return Err(Error::InvalidEnvelope.into());
    };
    match items.as_slice() {
        [CanonicalValue::Int(0)] => Ok(MarkValue::Clear),
        [CanonicalValue::Int(1), value] => Ok(MarkValue::Set(value.clone())),
        _ => Err(Error::InvalidEnvelope.into()),
    }
}

/// Canonical form of a register: `[+ [operation-id, mark-value]]`, sorted by OperationId.
fn register_canonical(register: &ProfileRegister) -> CanonicalValue {
    CanonicalValue::Array(
        register
            .candidates()
            .iter()
            .map(|candidate| {
                CanonicalValue::Array(vec![
                    operation_id_canonical(candidate.operation_id()),
                    mark_value_canonical(candidate.value()),
                ])
            })
            .collect(),
    )
}

/// Decodes a register and checks rule R1 against the causal relation of the snapshot. Antichain
/// and clock coverage are checked where the causal relation is known, in the state builder.
fn register_from_canonical(value: &CanonicalValue) -> Result<Vec<(OperationId, MarkValue)>> {
    let CanonicalValue::Array(items) = value else {
        return Err(Error::InvalidEnvelope.into());
    };
    if items.is_empty() {
        return Err(Error::InvalidEnvelope.into());
    }
    items
        .iter()
        .map(|candidate| {
            let CanonicalValue::Array(pair) = candidate else {
                return Err(Error::InvalidEnvelope.into());
            };
            let [operation, mark] = pair.as_slice() else {
                return Err(Error::InvalidEnvelope.into());
            };
            Ok((
                operation_id_from_canonical(operation)?,
                mark_value_from_canonical(mark)?,
            ))
        })
        .collect()
}

/// A stored value in canonical form: map entries in canonical key order, as every replica reads
/// them from the change bytes, so the value that an author stores equals the value that a remote
/// replica decodes. A map with a repeated key is refused.
fn canonical_form(value: &CanonicalValue) -> Result<CanonicalValue> {
    canonical_value_from_cbor(canonical_value_to_cbor(value)?)
}

/// Validates a value against the closed value-schema grammar of ADR-0022 decision 4. A value that
/// does not match its schema is invalid (rule R4). Maps are closed unless `open` is true.
pub(crate) fn value_matches_schema(value: &CanonicalValue, schema: &Json) -> bool {
    let Some(kind) = schema.get("type").and_then(Json::as_str) else {
        return false;
    };
    match (kind, value) {
        ("any", _) => true,
        ("null", CanonicalValue::Null) => true,
        ("bool", CanonicalValue::Bool(_)) => true,
        ("int", CanonicalValue::Int(number)) => {
            schema
                .get("min")
                .and_then(Json::as_i64)
                .is_none_or(|min| *number >= i128::from(min))
                && schema
                    .get("max")
                    .and_then(Json::as_i64)
                    .is_none_or(|max| *number <= i128::from(max))
        }
        ("text", CanonicalValue::Text(text)) => {
            schema
                .get("max_bytes")
                .and_then(Json::as_u64)
                .is_none_or(|max| text.len() as u64 <= max)
                && schema
                    .get("enum")
                    .and_then(Json::as_array)
                    .is_none_or(|values| values.iter().any(|v| v.as_str() == Some(text.as_str())))
                && schema
                    .get("format")
                    .and_then(Json::as_str)
                    .is_none_or(|format| super::text_matches_format(format, text))
        }
        ("bytes", CanonicalValue::Bytes(bytes)) => {
            schema
                .get("exact_size")
                .and_then(Json::as_u64)
                .is_none_or(|size| bytes.len() as u64 == size)
                && schema
                    .get("max_bytes")
                    .and_then(Json::as_u64)
                    .is_none_or(|max| bytes.len() as u64 <= max)
        }
        ("array", CanonicalValue::Array(items)) => {
            schema
                .get("max_items")
                .and_then(Json::as_u64)
                .is_none_or(|max| items.len() as u64 <= max)
                && items
                    .iter()
                    .all(|item| value_matches_schema(item, &schema["items"]))
        }
        ("record", CanonicalValue::Map(entries)) => {
            let open = schema.get("open") == Some(&Json::Bool(true));
            let fields = schema["fields"].as_object();
            let Some(fields) = fields else {
                return false;
            };
            let mut seen = BTreeSet::new();
            for (key, item) in entries {
                let CanonicalValue::Text(name) = key else {
                    return false;
                };
                if !seen.insert(name.clone()) {
                    return false;
                }
                match fields.get(name) {
                    Some(field) => {
                        if !value_matches_schema(item, &field["schema"]) {
                            return false;
                        }
                    }
                    None if open => {}
                    None => return false,
                }
            }
            fields.iter().all(|(name, field)| {
                field["optional"] == Json::Bool(true)
                    || entries
                        .iter()
                        .any(|(key, _)| key == &CanonicalValue::Text(name.clone()))
            })
        }
        ("one_of", _) => schema["options"].as_array().is_some_and(|options| {
            options
                .iter()
                .any(|option| value_matches_schema(value, option))
        }),
        _ => false,
    }
}

/// The causal relation of one state derivation (ADR-0022 decision 8.6): the actor clock that maps
/// an OperationId to its change, and the per-change version vectors that answer happens-before in
/// O(1). The vectors come from the graph that the runtime already holds, or are built at most once
/// from the exact clock and dependency sets of a snapshot, and are shared by the register checks
/// and the placement reducer. The relation is derived, never canonical.
pub(crate) struct StateCausality<'a> {
    pub(crate) clock: Option<&'a BTreeMap<(ActorId, u64), ChangeId>>,
    source: CausalSource<'a>,
}

enum CausalSource<'a> {
    /// No dependency information: only one actor chain is ordered.
    None,
    /// The runtime's own graph, whose version vectors exist already.
    Graph(&'a collab_history::ChangeGraph),
    /// The exact dependency sets of a snapshot; the vectors are built on the first cross-actor
    /// query, and a malformed clock is reported when they are.
    Snapshot {
        clock: &'a BTreeMap<(ActorId, u64), ChangeId>,
        dependencies: &'a BTreeMap<ChangeId, BTreeSet<ChangeId>>,
        built: Box<std::cell::OnceCell<Result<collab_history::ChangeGraph>>>,
    },
}

impl<'a> StateCausality<'a> {
    /// The relation of a snapshot: both the clock and the dependency sets, or only one actor chain
    /// when either is missing.
    pub(crate) fn from_maps(
        clock: Option<&'a BTreeMap<(ActorId, u64), ChangeId>>,
        dependencies: Option<&'a BTreeMap<ChangeId, BTreeSet<ChangeId>>>,
    ) -> Self {
        match (clock, dependencies) {
            (Some(clock), Some(dependencies)) => Self {
                clock: Some(clock),
                source: CausalSource::Snapshot {
                    clock,
                    dependencies,
                    built: Box::new(std::cell::OnceCell::new()),
                },
            },
            (clock, _) => Self {
                clock,
                source: CausalSource::None,
            },
        }
    }

    /// The relation of the runtime's graph, whose vectors answer every query.
    pub(crate) fn from_graph(
        graph: &'a collab_history::ChangeGraph,
        clock: &'a BTreeMap<(ActorId, u64), ChangeId>,
    ) -> Self {
        Self {
            clock: Some(clock),
            source: CausalSource::Graph(graph),
        }
    }

    /// The graph that holds the version vectors, built on first use for a snapshot. `None` when no
    /// dependency information exists. The error is the class of a malformed clock.
    pub(crate) fn graph(&self) -> Result<Option<&collab_history::ChangeGraph>> {
        match &self.source {
            CausalSource::None => Ok(None),
            CausalSource::Graph(graph) => Ok(Some(graph)),
            CausalSource::Snapshot {
                clock,
                dependencies,
                built,
            } => match built.get_or_init(|| placement_causal_graph(clock, dependencies)) {
                Ok(graph) => Ok(Some(graph)),
                Err(error) => Err(error.clone()),
            },
        }
    }

    /// A key that grows strictly along happens-before, for ordering a batch build of the placement
    /// reducer by a linear extension of causality (RM4.6 P2): the causal depth of the change of the
    /// operation, then its operation index. Concurrent operations may share a depth. Without
    /// dependency information only one actor chain is ordered, so the sequence stands for the
    /// depth. An operation that the clock does not cover has no rank (`InvalidPlacement`).
    pub(crate) fn rank(&self, operation: OperationId) -> Result<(u64, u32)> {
        let Some(graph) = self.graph()? else {
            return Ok((operation.actor_sequence, operation.operation_index));
        };
        let clock = self.clock.ok_or(Error::InvalidPlacement)?;
        let change = clock
            .get(&(operation.actor_id, operation.actor_sequence))
            .ok_or(Error::InvalidPlacement)?;
        let depth = graph.causal_depth(*change).ok_or(Error::InvalidPlacement)?;
        Ok((depth, operation.operation_index))
    }

    /// Whether the creation `creation` precedes the use `usage` (rules O1 and O1a). On a derivation
    /// from the runtime's graph, a use that the accepted history does not hold is the local change
    /// in flight, which depends on every accepted change (SPEC-002 section 5), so any creation of
    /// the accepted history precedes it; every other case is happens-before.
    pub(crate) fn creation_precedes_use(
        &self,
        creation: OperationId,
        usage: OperationId,
    ) -> Result<bool> {
        if let (CausalSource::Graph(_), Some(clock)) = (&self.source, self.clock) {
            if usage.actor_id != creation.actor_id
                && !clock.contains_key(&(usage.actor_id, usage.actor_sequence))
            {
                return Ok(clock.contains_key(&(creation.actor_id, creation.actor_sequence)));
            }
        }
        self.operation_happens_before(creation, usage)
    }

    /// Happens-before over OperationIds (rule R1): one actor is a chain, and two actors are
    /// related through the version vectors of their changes. An operation whose change is not in
    /// the clock is related to nothing of another actor.
    pub(crate) fn operation_happens_before(
        &self,
        candidate: OperationId,
        current: OperationId,
    ) -> Result<bool> {
        if candidate.actor_id == current.actor_id {
            return Ok((candidate.actor_sequence, candidate.operation_index)
                < (current.actor_sequence, current.operation_index));
        }
        let Some(clock) = self.clock else {
            return Ok(false);
        };
        let (Some(from), Some(to)) = (
            clock.get(&(candidate.actor_id, candidate.actor_sequence)),
            clock.get(&(current.actor_id, current.actor_sequence)),
        ) else {
            return Ok(false);
        };
        #[cfg(test)]
        REGISTER_PAIR_QUERIES.with(|queries| queries.set(queries.get() + 1));
        Ok(self
            .graph()?
            .is_some_and(|graph| graph.happens_before(*from, *to)))
    }
}

#[cfg(test)]
thread_local! {
    /// Cross-actor happens-before queries answered by the register checks on this thread (test
    /// builds only): each is one version-vector lookup, never a dependency walk.
    static REGISTER_PAIR_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn register_pair_queries() -> usize {
    REGISTER_PAIR_QUERIES.with(|queries| queries.get())
}

#[cfg(test)]
fn reset_register_pair_queries() {
    REGISTER_PAIR_QUERIES.with(|queries| queries.set(0));
}

/// Checks the candidates of one register: no two share an actor, and every pair is concurrent
/// (rule R1). The candidates are sorted by OperationId, whose first key is the actor, so two
/// candidates of one actor are adjacent and a single pass refuses them before any causal query:
/// one actor is a chain, so its candidates are always comparable. The pairs that remain come from
/// distinct actors and cost one version-vector lookup each.
fn check_register_antichain(
    candidates: &[ProfileCandidate],
    causality: &StateCausality<'_>,
) -> Result<()> {
    check_register_antichain_by(candidates, &mut |left, right| {
        causality.operation_happens_before(left, right)
    })
}

/// The antichain check over any happens-before relation: the snapshot derivation answers from its
/// causality, and the incremental validation of a staged change answers from the causal context of
/// the change.
fn check_register_antichain_by(
    candidates: &[ProfileCandidate],
    before: &mut dyn FnMut(OperationId, OperationId) -> Result<bool>,
) -> Result<()> {
    if candidates
        .windows(2)
        .any(|pair| pair[0].operation_id().actor_id == pair[1].operation_id().actor_id)
    {
        return Err(Error::InvalidEnvelope.into());
    }
    for (index, left) in candidates.iter().enumerate() {
        for right in &candidates[index + 1..] {
            if before(left.operation_id(), right.operation_id())?
                || before(right.operation_id(), left.operation_id())?
            {
                return Err(Error::InvalidEnvelope.into());
            }
        }
    }
    Ok(())
}

/// Happens-before over OperationIds by a breadth-first walk of the direct dependencies of the
/// accepted changes. It is the reference that the tests compare the version vectors with; the
/// register checks never call it.
#[cfg(test)]
pub(crate) fn snapshot_happens_before(
    clock: &BTreeMap<(ActorId, u64), ChangeId>,
    dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    candidate: OperationId,
    current: OperationId,
) -> bool {
    if candidate.actor_id == current.actor_id {
        return (candidate.actor_sequence, candidate.operation_index)
            < (current.actor_sequence, current.operation_index);
    }
    let (Some(from), Some(to)) = (
        clock.get(&(candidate.actor_id, candidate.actor_sequence)),
        clock.get(&(current.actor_id, current.actor_sequence)),
    ) else {
        return false;
    };
    // Breadth-first search backwards from `to` over the direct dependencies.
    let mut seen = BTreeSet::new();
    let mut frontier = vec![*to];
    while let Some(change) = frontier.pop() {
        for dependency in dependencies.get(&change).into_iter().flatten() {
            if dependency == from {
                return true;
            }
            if seen.insert(*dependency) {
                frontier.push(*dependency);
            }
        }
    }
    false
}

/// What the store knows about an owned text: the text policy of its field (ADR-0022 decision 4)
/// and the operation 129 of its owner, which is the causal predecessor of every operation 34 or 35
/// on the text (rule O4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OwnedTextBinding {
    pub(crate) policy: TextPolicy,
    pub(crate) created_by: OperationId,
}

/// The binding of every owned text of the decoded generic components.
pub(crate) fn owned_text_bindings_of(
    registry: &ComponentRegistry,
    components: &[GenericComponent],
) -> Result<BTreeMap<TextId, OwnedTextBinding>> {
    let mut bindings = BTreeMap::new();
    for component in components {
        let entry = registry
            .entries
            .get(&component.definition_hash)
            .ok_or(Error::UnsupportedComponentVersion)?;
        for (name, text) in &component.owned_resources {
            if let Some(ComponentFieldKind::OwnedResource { text_policy }) =
                entry.definition.fields().get(name).map(|spec| &spec.kind)
            {
                bindings.insert(
                    *text,
                    OwnedTextBinding {
                        policy: *text_policy,
                        created_by: component.created_by,
                    },
                );
            }
        }
    }
    Ok(bindings)
}

impl ComponentKernelMetadata {
    /// The generic component with this identity, if one exists.
    pub fn generic_component(&self, component_id: ComponentId) -> Option<&GenericComponent> {
        self.generic
            .get(&component_id)
            .map(|component| &**component)
    }

    /// Every generic component, in ComponentId order.
    pub fn generic_components(&self) -> impl Iterator<Item = &GenericComponent> {
        self.generic.values().map(|component| &**component)
    }

    /// Produces a sanitized structured refusal detail for a rejected placement action
    /// (`ADR-0029` Item 10). Never includes document text content or user field values.
    pub fn diagnose_placement_refusal(
        &self,
        component_id: ComponentId,
        action: &collab_types::PlacementAction,
        reason: Option<collab_types::PlacementConflictReason>,
    ) -> collab_types::StructuredRefusalDetail {
        let target = match action {
            collab_types::PlacementAction::Attach { target, .. }
            | collab_types::PlacementAction::Move { target, .. }
            | collab_types::PlacementAction::Restore { target, .. } => Some(target),
            collab_types::PlacementAction::Detach | collab_types::PlacementAction::Tombstone => {
                None
            }
        };
        let child_type_id = self
            .generic_component(component_id)
            .map(|c| format!("{}@{}", c.definition.type_id, c.definition.schema_version));
        let label = reason.map_or("invalid_placement", |r| r.as_str());
        collab_types::StructuredRefusalDetail::placement(
            Error::InvalidPlacement.code(),
            reason,
            label,
            component_id,
            target,
            child_type_id,
        )
    }

    /// Produces a sanitized structured refusal detail for a rejected `CreateComponent` operation
    /// (`ADR-0029` Item 10). Never includes field values or document text content.
    pub fn diagnose_create_generic_refusal(
        &self,
        create: &ComponentCreate,
        scope: ScopeId,
    ) -> Option<collab_types::StructuredRefusalDetail> {
        let hash = create.definition.definition_hash;
        let Some(entry) = self.registry.entries.get(&hash) else {
            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                Error::UnsupportedComponentVersion.code(),
                "unknown_definition",
                None,
                None,
                None,
            ));
        };
        let key = ComponentDefinitionKey {
            type_id: create.definition.type_id.clone(),
            schema_version: create.definition.schema_version,
        };
        if entry.definition.key != key {
            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                Error::UnsupportedComponentVersion.code(),
                "definition_key_mismatch",
                None,
                None,
                None,
            ));
        }
        let fields = entry.definition.fields();
        for (name, value) in &create.initial_fields {
            match fields.get(name).map(|spec| &spec.kind) {
                Some(ComponentFieldKind::ProfileState { value_schema, .. }) => {
                    if !value_matches_schema(value, value_schema) {
                        return Some(collab_types::StructuredRefusalDetail::field_refusal(
                            Error::InvalidEnvelope.code(),
                            "field_schema_violation",
                            None,
                            Some(name),
                            None,
                        ));
                    }
                }
                Some(_) => {
                    return Some(collab_types::StructuredRefusalDetail::field_refusal(
                        Error::InvalidEnvelope.code(),
                        "non_profile_state_initial_field",
                        None,
                        Some(name),
                        None,
                    ));
                }
                None => {
                    return Some(collab_types::StructuredRefusalDetail::field_refusal(
                        Error::InvalidEnvelope.code(),
                        "unknown_field",
                        None,
                        Some(name),
                        None,
                    ));
                }
            }
        }
        for (name, spec) in fields {
            if spec.required
                && matches!(spec.kind, ComponentFieldKind::ProfileState { .. })
                && !create.initial_fields.contains_key(name)
            {
                return Some(collab_types::StructuredRefusalDetail::field_refusal(
                    Error::InvalidEnvelope.code(),
                    "missing_required_field",
                    None,
                    Some(name),
                    None,
                ));
            }
        }
        if entry.definition.profile() == ComponentProfile::DatasetV3 {
            match create.initial_fields.get(DATASET_COLUMNS) {
                None => {
                    return Some(collab_types::StructuredRefusalDetail::field_refusal(
                        Error::InvalidEnvelope.code(),
                        "missing_dataset_columns",
                        None,
                        Some(DATASET_COLUMNS),
                        None,
                    ));
                }
                Some(columns) if dataset::columns_of(columns).is_err() => {
                    return Some(collab_types::StructuredRefusalDetail::field_refusal(
                        Error::InvalidEnvelope.code(),
                        "invalid_dataset_columns",
                        None,
                        Some(DATASET_COLUMNS),
                        None,
                    ));
                }
                _ => {}
            }
        }
        for (name, spec) in fields {
            let ComponentFieldKind::Reference {
                targets, integrity, ..
            } = &spec.kind
            else {
                continue;
            };
            match create.references.get(name) {
                Some(reference) => {
                    if reference.target_scope != scope {
                        return Some(collab_types::StructuredRefusalDetail::field_refusal(
                            Error::InvalidComponentReference.code(),
                            "cross_scope_reference",
                            Some(reference.target_component),
                            Some(name),
                            None,
                        ));
                    }
                    if *integrity == ReferenceIntegrity::StrongLocal {
                        let Some(target_comp) = self.generic.get(&reference.target_component)
                        else {
                            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                                Error::InvalidComponentReference.code(),
                                "missing_reference_target",
                                Some(reference.target_component),
                                Some(name),
                                None,
                            ));
                        };
                        if !targets.contains(&target_comp.definition) {
                            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                                Error::InvalidComponentReference.code(),
                                "invalid_reference_target_type",
                                Some(reference.target_component),
                                Some(name),
                                None,
                            ));
                        }
                    }
                }
                None if spec.required => {
                    return Some(collab_types::StructuredRefusalDetail::field_refusal(
                        Error::InvalidComponentReference.code(),
                        "missing_required_reference",
                        None,
                        Some(name),
                        None,
                    ));
                }
                None => {}
            }
        }
        for name in create.references.keys() {
            if !matches!(
                fields.get(name).map(|s| &s.kind),
                Some(ComponentFieldKind::Reference { .. })
            ) {
                return Some(collab_types::StructuredRefusalDetail::field_refusal(
                    Error::InvalidComponentReference.code(),
                    "unknown_reference_field",
                    None,
                    Some(name),
                    None,
                ));
            }
        }
        None
    }

    /// Produces a sanitized structured refusal detail for a rejected `SetField` operation
    /// (`ADR-0029` Item 10). Never includes field values or document text content.
    pub fn diagnose_set_generic_field_refusal(
        &self,
        write: &ComponentSetField,
    ) -> Option<collab_types::StructuredRefusalDetail> {
        let Some(component) = self.generic.get(&write.component_id) else {
            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                Error::InvalidComponentReference.code(),
                "unknown_component",
                Some(write.component_id),
                Some(&write.field),
                write.key.as_deref(),
            ));
        };
        let Some(entry) = self.registry.entries.get(&component.definition_hash) else {
            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                Error::UnsupportedComponentVersion.code(),
                "unknown_definition",
                Some(write.component_id),
                Some(&write.field),
                write.key.as_deref(),
            ));
        };
        let Some(spec) = entry.definition.fields().get(&write.field) else {
            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                Error::InvalidEnvelope.code(),
                "unknown_field",
                Some(write.component_id),
                Some(&write.field),
                write.key.as_deref(),
            ));
        };
        let (immutable, required, value_schema, key_schema) = match &spec.kind {
            ComponentFieldKind::ProfileState {
                immutable,
                value_schema,
                ..
            } => (*immutable, spec.required, value_schema, None),
            ComponentFieldKind::ProfileMap {
                key_schema,
                value_schema,
            } => (false, false, value_schema, Some(key_schema)),
            _ => {
                return Some(collab_types::StructuredRefusalDetail::field_refusal(
                    Error::InvalidEnvelope.code(),
                    "non_writable_field_kind",
                    Some(write.component_id),
                    Some(&write.field),
                    write.key.as_deref(),
                ));
            }
        };
        match (key_schema, &write.key) {
            (None, None) | (Some(_), Some(_)) => {}
            _ => {
                return Some(collab_types::StructuredRefusalDetail::field_refusal(
                    Error::InvalidEnvelope.code(),
                    "map_key_presence_mismatch",
                    Some(write.component_id),
                    Some(&write.field),
                    write.key.as_deref(),
                ));
            }
        }
        if immutable {
            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                Error::InvalidEnvelope.code(),
                "immutable_field",
                Some(write.component_id),
                Some(&write.field),
                write.key.as_deref(),
            ));
        }
        if let (Some(key_schema), Some(key)) = (key_schema, &write.key) {
            if !value_matches_schema(&CanonicalValue::Text(key.clone()), key_schema) {
                return Some(collab_types::StructuredRefusalDetail::field_refusal(
                    Error::InvalidEnvelope.code(),
                    "invalid_map_key_schema",
                    Some(write.component_id),
                    Some(&write.field),
                    Some(key),
                ));
            }
        }
        if let MarkValue::Set(value) = &write.value {
            if !value_matches_schema(value, value_schema) {
                return Some(collab_types::StructuredRefusalDetail::field_refusal(
                    Error::InvalidEnvelope.code(),
                    "field_schema_violation",
                    Some(write.component_id),
                    Some(&write.field),
                    write.key.as_deref(),
                ));
            }
        }
        if required && matches!(write.value, MarkValue::Clear) {
            return Some(collab_types::StructuredRefusalDetail::field_refusal(
                Error::InvalidEnvelope.code(),
                "cannot_clear_required_field",
                Some(write.component_id),
                Some(&write.field),
                write.key.as_deref(),
            ));
        }
        if entry.definition.profile() == ComponentProfile::DatasetV3 && write.field == DATASET_CELLS
        {
            let valid = component
                .visible_value(DATASET_COLUMNS)
                .and_then(|cols| dataset::columns_of(cols).ok())
                .zip(write.key.as_deref())
                .is_some_and(|(cols, key)| dataset::check_cell(&cols, key, &write.value).is_ok());
            if !valid {
                return Some(collab_types::StructuredRefusalDetail::field_refusal(
                    Error::InvalidEnvelope.code(),
                    "invalid_dataset_cell",
                    Some(write.component_id),
                    Some(&write.field),
                    write.key.as_deref(),
                ));
            }
        }
        None
    }

    /// Produces a sanitized structured refusal detail for a rejected
    /// `Command::AppendRegistryDefinitions` operation without changing [`Error::InvalidDefinition`].
    /// Never includes raw untrusted strings or user payloads.
    pub fn diagnose_append_registry_definitions_refusal(
        &self,
        definitions: &[CanonicalValue],
    ) -> Option<collab_types::StructuredRefusalDetail> {
        let mut seen_hashes = BTreeSet::new();
        let mut batch_keys = BTreeSet::new();
        let mut parsed = Vec::with_capacity(definitions.len());
        for value in definitions {
            if let Some(detail) = ComponentDefinition::diagnose_manifest_refusal(value) {
                return Some(detail);
            }
            let definition = match ComponentDefinition::from_manifest(value.clone()) {
                Ok(def) => def,
                Err(err) => {
                    return Some(collab_types::StructuredRefusalDetail::from_collab_error(
                        &err,
                    ));
                }
            };
            if definition.key.type_id.starts_with("core.")
                && !official_hashes().contains(&definition.hash)
            {
                return Some(collab_types::StructuredRefusalDetail::manifest_refusal(
                    Error::InvalidDefinition.code(),
                    "reserved_core_type_id",
                    Some(&definition.key.type_id),
                    None,
                    None,
                ));
            }
            if !seen_hashes.insert(definition.hash) {
                return Some(collab_types::StructuredRefusalDetail::manifest_refusal(
                    Error::InvalidDefinition.code(),
                    "duplicate_definition_in_append",
                    Some(&definition.key.type_id),
                    None,
                    None,
                ));
            }
            batch_keys.insert(definition.key.clone());
            parsed.push(definition);
        }
        for definition in &parsed {
            for (slot_name, slot) in &definition.slots {
                let family_key = slot.family.iter().map(|rule| &rule.key_definition);
                for allowed in slot.allowed_definitions.iter().chain(family_key) {
                    if !self.registry.keys.contains_key(allowed) && !batch_keys.contains(allowed) {
                        return Some(collab_types::StructuredRefusalDetail::manifest_refusal(
                            Error::InvalidDefinition.code(),
                            "unknown_slot_target_definition",
                            Some(&definition.key.type_id),
                            None,
                            Some(slot_name),
                        ));
                    }
                }
            }
        }
        None
    }

    /// The text policy of an owned text of a generic component (ADR-0022 decision 4).
    pub fn owned_text_policy(&self, text_id: TextId) -> Option<TextPolicy> {
        self.owned_texts.get(&text_id).map(|binding| binding.policy)
    }

    /// The operation 129 that created the component that owns `text_id`, if the text is owned
    /// (ADR-0022 rule O4: it is the causal predecessor of every operation 34 or 35 on the text).
    pub fn owned_text_creation(&self, text_id: TextId) -> Option<OperationId> {
        self.owned_texts
            .get(&text_id)
            .map(|binding| binding.created_by)
    }

    /// Applies operation 36 (ADR-0022 decision 2.3, RT1): records one root text under the identity
    /// derived from `operation` and returns it. The identity is a pure function of the creating
    /// OperationId, so no author chooses it. A derived identity that already names a text, root
    /// or owned, is an ownership conflict (rule I2); it needs a SHA-256 collision.
    pub fn create_root_text(&mut self, operation: OperationId) -> Result<TextId> {
        let text_id = root_text_id_for_create(operation)?;
        if self.root_texts.contains_key(&text_id) || self.owned_texts.contains_key(&text_id) {
            return Err(Error::OwnershipConflict.into());
        }
        self.root_texts.insert(text_id, operation);
        Ok(text_id)
    }

    /// The operation 36 that created the root text `text_id`, if it is a root text.
    pub fn root_text_creation(&self, text_id: TextId) -> Option<OperationId> {
        self.root_texts.get(&text_id).copied()
    }

    /// Every root text and the operation 36 that created it, in TextId order.
    pub fn root_texts(&self) -> impl Iterator<Item = (TextId, OperationId)> + '_ {
        self.root_texts
            .iter()
            .map(|(text_id, created_by)| (*text_id, *created_by))
    }

    /// The operation that created `text_id` (ADR-0022 decision 2.3): the operation 36 of a root
    /// text, or the operation 129 of the component that owns it. `None` for a text that no
    /// creating operation made.
    pub fn text_creation(&self, text_id: TextId) -> Option<OperationId> {
        self.root_text_creation(text_id)
            .or_else(|| self.owned_text_creation(text_id))
    }

    /// The causal text-creator rule (ADR-0022 decision 2.3) for an operation 32 to 35 on
    /// `text_id`: the creator of the text must be in the causal past of `operation`, or earlier in
    /// the same change. A text that no creating operation made, and a text whose creator the
    /// store holds but that is concurrent, are both refused as structurally invalid: the causal
    /// past of a change is fixed by the change, and a creator that is unknown once every declared
    /// dependency is accepted is not in that past, so every receiver answers alike in every
    /// delivery order. No operation creates its text.
    pub fn require_text_creation_before<C: CausalContext>(
        &self,
        text_id: TextId,
        operation: OperationId,
        causal: &C,
    ) -> Result<()> {
        let Some(creation) = self.text_creation(text_id) else {
            return Err(collab_types::CollabError::Structural(
                "a text operation names a text that no operation 36 or 129 created in its causal \
                 past (ADR-0022 decision 2.3)"
                    .into(),
            ));
        };
        if causal.operation_happens_before(creation, operation) {
            Ok(())
        } else {
            Err(collab_types::CollabError::Structural(
                "a text operation requires the creator of its text in its causal past \
                 (ADR-0022 decision 2.3)"
                    .into(),
            ))
        }
    }

    /// Rule O1 for an operation that names `component_id`: the 129 that created it must be in the
    /// causal past of `operation`, or earlier in the same change. A component that the store does
    /// not hold, and one that the store holds but that was created concurrently, are both refused
    /// with `error`: the causal past of a change is fixed by the change, so the answer is the same
    /// on every receiver in every delivery order.
    pub fn require_creation_before<C: CausalContext>(
        &self,
        component_id: ComponentId,
        operation: OperationId,
        causal: &C,
        error: Error,
    ) -> Result<()> {
        let component = self.generic.get(&component_id).ok_or(error.clone())?;
        if causal.operation_happens_before(component.created_by, operation) {
            Ok(())
        } else {
            Err(error.into())
        }
    }

    /// Applies operation 129 (ADR-0022 decision 2, rules C1 to C7, I1, I3, I4, O1, O4). A
    /// reference names a component of this store. The whole change is refused on any failure.
    pub fn create_generic<C: CausalContext>(
        &mut self,
        create: &ComponentCreate,
        operation: OperationId,
        scope: ScopeId,
        causal: &C,
    ) -> Result<GenericCreated> {
        // Rule I1: the identity is derived from this operation.
        let component_id = component_id_for_create(operation)?;
        // Rule C1: the derived identity is not an existing identity.
        if self.generic.contains_key(&component_id) {
            return Err(Error::InvalidEnvelope.into());
        }
        // Rule C2: the pinned key names exactly one entry, and the entry satisfies rule R-h.
        let hash = create.definition.definition_hash;
        let entry = self
            .registry
            .entries
            .get(&hash)
            .ok_or(Error::UnsupportedComponentVersion)?;
        let key = ComponentDefinitionKey {
            type_id: create.definition.type_id.clone(),
            schema_version: create.definition.schema_version,
        };
        if entry.definition.key != key || !self.registry.hash_visible(&hash, operation, causal) {
            return Err(Error::UnsupportedComponentVersion.into());
        }
        let definition = entry.definition.clone();
        let fields = definition.fields();

        // Rule C3: every initial field is a profile_state field whose value validates (rule R4).
        for (name, value) in &create.initial_fields {
            match fields.get(name).map(|spec| &spec.kind) {
                Some(ComponentFieldKind::ProfileState { value_schema, .. }) => {
                    if !value_matches_schema(value, value_schema) {
                        return Err(Error::InvalidEnvelope.into());
                    }
                }
                _ => return Err(Error::InvalidEnvelope.into()),
            }
        }
        for (name, spec) in fields {
            if spec.required
                && matches!(spec.kind, ComponentFieldKind::ProfileState { .. })
                && !create.initial_fields.contains_key(name)
            {
                return Err(Error::InvalidEnvelope.into());
            }
        }

        // ADR-0023 rule D1: the columns of a dataset have unique identifiers.
        if definition.profile() == ComponentProfile::DatasetV3 {
            let columns = create
                .initial_fields
                .get(DATASET_COLUMNS)
                .ok_or(Error::InvalidEnvelope)?;
            dataset::columns_of(columns)?;
        }

        // Rule C5: the references are exactly the reference fields, each targeting a definition
        // of its field, in this scope, and each strong target satisfies rule O4.
        let mut references = BTreeMap::new();
        for (name, spec) in fields {
            let ComponentFieldKind::Reference {
                targets, integrity, ..
            } = &spec.kind
            else {
                continue;
            };
            match create.references.get(name) {
                Some(reference) => {
                    if reference.target_scope != scope {
                        return Err(Error::InvalidComponentReference.into());
                    }
                    // SPEC-003 section 5: a soft_loadable reference admits any target identifier,
                    // and its resolution is derived (ComponentState::resolve_reference). A
                    // strong_local target must exist with a target definition (rule O4).
                    if *integrity == ReferenceIntegrity::StrongLocal {
                        // Rule O4: the 129 of the target is a causal predecessor of this 129.
                        self.require_creation_before(
                            reference.target_component,
                            operation,
                            causal,
                            Error::InvalidComponentReference,
                        )?;
                        let target = self
                            .generic
                            .get(&reference.target_component)
                            .map(|component| component.definition.clone())
                            .ok_or(Error::InvalidComponentReference)?;
                        if !targets.contains(&target) {
                            return Err(Error::InvalidComponentReference.into());
                        }
                    }
                    references.insert(name.clone(), reference.clone());
                }
                None if spec.required => return Err(Error::InvalidComponentReference.into()),
                None => {}
            }
        }
        if create.references.keys().any(|name| {
            !matches!(
                fields.get(name).map(|s| &s.kind),
                Some(ComponentFieldKind::Reference { .. })
            )
        }) {
            return Err(Error::InvalidComponentReference.into());
        }

        // Rules I3 and C4: every owned field gets one fresh RText under its derived identity.
        let mut owned_resources = BTreeMap::new();
        let mut owned_texts = Vec::new();
        for (name, spec) in fields {
            if matches!(spec.kind, ComponentFieldKind::OwnedResource { .. }) {
                let text = owned_text_id_for_create(operation, name)?;
                owned_resources.insert(name.clone(), text);
                owned_texts.push((name.clone(), text));
            }
        }
        if owned_resources.len() > 64 {
            return Err(Error::LimitExceeded {
                resource: "owned resources per component",
                actual: owned_resources.len(),
                maximum: 64,
            }
            .into());
        }

        // Initial values are Set writes of the creating operation (rule R2 on an empty register).
        let mut stored = BTreeMap::new();
        for (name, value) in &create.initial_fields {
            stored.insert(
                name.clone(),
                GenericFieldState::Value(ProfileRegister::new(
                    operation,
                    MarkValue::Set(canonical_form(value)?),
                )),
            );
        }
        let mut owned_policy = Vec::new();
        for (name, text) in &owned_resources {
            if let Some(ComponentFieldKind::OwnedResource { text_policy }) =
                fields.get(name).map(|spec| &spec.kind)
            {
                owned_policy.push((*text, *text_policy));
            }
        }
        let component = GenericComponent {
            component_id,
            definition: key,
            definition_hash: hash,
            state_scope_id: scope,
            created_by: operation,
            fields: stored,
            owned_resources,
            references,
            extensions: BTreeMap::new(),
        };
        self.generic.insert(component_id, Arc::new(component));
        for (text, policy) in owned_policy {
            self.owned_texts.insert(
                text,
                OwnedTextBinding {
                    policy,
                    created_by: operation,
                },
            );
        }
        Ok(GenericCreated {
            component_id,
            owned_texts,
        })
    }

    /// Applies operation 130 (ADR-0022 decision 3, rules P1 to P7, R2, R3, R4). Returns the
    /// register outcome. `visible_changed` decides whether a `ComponentChanged` patch is emitted
    /// (rule P-C and rule R6).
    pub fn set_generic_field<C: CausalContext>(
        &mut self,
        write: &ComponentSetField,
        operation: OperationId,
        causal: &C,
    ) -> Result<RegisterApplied> {
        // Rule P1 and rule O1: the component exists through a 129 that is in the causal past of
        // this write, or earlier in the same change.
        self.require_creation_before(
            write.component_id,
            operation,
            causal,
            Error::InvalidComponentReference,
        )?;
        let component = self
            .generic
            .get(&write.component_id)
            .ok_or(Error::InvalidComponentReference)?;
        let definition = self
            .registry
            .entries
            .get(&component.definition_hash)
            .ok_or(Error::UnsupportedComponentVersion)?
            .definition
            .clone();
        let spec = definition
            .fields()
            .get(&write.field)
            .ok_or(Error::InvalidEnvelope)?;
        // Rule P2: only profile_state and profile_map fields are written by 130.
        let (immutable, required, value_schema, key_schema) = match &spec.kind {
            ComponentFieldKind::ProfileState {
                immutable,
                value_schema,
                ..
            } => (*immutable, spec.required, value_schema.clone(), None),
            ComponentFieldKind::ProfileMap {
                key_schema,
                value_schema,
            } => (false, false, value_schema.clone(), Some(key_schema.clone())),
            _ => return Err(Error::InvalidEnvelope.into()),
        };
        // Rule P3: the key is null exactly for profile_state fields.
        match (&key_schema, &write.key) {
            (None, None) | (Some(_), Some(_)) => {}
            _ => return Err(Error::InvalidEnvelope.into()),
        }
        // Rule P4: an immutable field rejects every write after creation.
        if immutable {
            return Err(Error::InvalidEnvelope.into());
        }
        // Rule P5: the key and a Set value validate against their schemas.
        if let (Some(key_schema), Some(key)) = (&key_schema, &write.key) {
            if !value_matches_schema(&CanonicalValue::Text(key.clone()), key_schema) {
                return Err(Error::InvalidEnvelope.into());
            }
        }
        if let MarkValue::Set(value) = &write.value {
            if !value_matches_schema(value, &value_schema) {
                return Err(Error::InvalidEnvelope.into());
            }
        }
        // Rule P6: Clear is valid only for an optional profile_state field or a map key.
        if required && matches!(write.value, MarkValue::Clear) {
            return Err(Error::InvalidEnvelope.into());
        }
        // ADR-0023 rules D2, D3, and D4: a dataset cell key names a column, its value has the
        // type of that column, and a cell is never cleared. The columns are immutable, so their
        // value at the causal position of the write (rule O4) is the value of the creation.
        if definition.profile() == ComponentProfile::DatasetV3 && write.field == DATASET_CELLS {
            let columns = component
                .visible_value(DATASET_COLUMNS)
                .ok_or(Error::InvalidEnvelope)?;
            let key = write.key.as_deref().ok_or(Error::InvalidEnvelope)?;
            dataset::check_cell(&dataset::columns_of(columns)?, key, &write.value)?;
        }
        // The stored value is in canonical form, so an author and a remote replica hold equal values.
        let value = match &write.value {
            MarkValue::Set(value) => MarkValue::Set(canonical_form(value)?),
            MarkValue::Clear => MarkValue::Clear,
        };
        // Rule P7: the write is applied through the register rules (R2). Lifecycle does not gate
        // it (rule O2). A register that does not exist yet starts with this write as its only
        // candidate (rule R2 on an empty register), so its visible value is the write itself.
        let component = Arc::make_mut(
            self.generic
                .get_mut(&write.component_id)
                .expect("the component was found above"),
        );
        let fields = &mut component.fields;
        let outcome = match &write.key {
            None => match fields.get_mut(&write.field) {
                None => {
                    fields.insert(
                        write.field.clone(),
                        GenericFieldState::Value(ProfileRegister::new(operation, value.clone())),
                    );
                    RegisterApplied::Applied {
                        visible_changed: matches!(write.value, MarkValue::Set(_)),
                    }
                }
                Some(GenericFieldState::Value(register)) => {
                    register.apply(operation, value.clone(), |left, right| {
                        causal.operation_happens_before(left, right)
                    })?
                }
                Some(GenericFieldState::Map(_)) => return Err(Error::InvalidEnvelope.into()),
            },
            Some(key) => match fields
                .entry(write.field.clone())
                .or_insert_with(|| GenericFieldState::Map(BTreeMap::new()))
            {
                GenericFieldState::Map(entries) => match entries.get_mut(key) {
                    None => {
                        entries.insert(key.clone(), ProfileRegister::new(operation, value.clone()));
                        RegisterApplied::Applied {
                            visible_changed: matches!(write.value, MarkValue::Set(_)),
                        }
                    }
                    Some(register) => register.apply(operation, value.clone(), |left, right| {
                        causal.operation_happens_before(left, right)
                    })?,
                },
                GenericFieldState::Value(_) => return Err(Error::InvalidEnvelope.into()),
            },
        };
        Ok(outcome)
    }

    /// The canonical durable state of every generic component (ADR-0022 decision 4): a
    /// `profile_state` field maps to its register, and a `profile_map` field maps to one register
    /// per key. Both come out in key order.
    pub(crate) fn generic_durable_state(
        component: &GenericComponent,
    ) -> BTreeMap<String, CanonicalValue> {
        component
            .fields
            .iter()
            .map(|(name, state)| {
                let value = match state {
                    GenericFieldState::Value(register) => register_canonical(register),
                    GenericFieldState::Map(entries) => CanonicalValue::Map(
                        entries
                            .iter()
                            .map(|(key, register)| {
                                (
                                    CanonicalValue::Text(key.clone()),
                                    register_canonical(register),
                                )
                            })
                            .collect(),
                    ),
                };
                (name.clone(), value)
            })
            .collect()
    }

    /// Rebuilds the generic components of a decoded canonical state (ADR-0022 decision 4 and rule
    /// R-i). Identities are checked against their creating operation (rules I1 and I3), every
    /// durable value is checked against its field kind and schema, and the registers are checked
    /// for R1 order and uniqueness. The antichain and clock coverage are checked by the builder.
    pub(crate) fn generic_from_envelope(
        envelope: &ComponentEnvelopeV1,
        definition: &ComponentDefinition,
    ) -> Result<GenericComponent> {
        if envelope.component_id != component_id_for_create(envelope.created_by)? {
            return Err(Error::InvalidEnvelope.into());
        }
        let fields = definition.fields();
        let mut stored = BTreeMap::new();
        for (name, value) in &envelope.durable_state {
            let spec = fields.get(name).ok_or(Error::InvalidEnvelope)?;
            let state = match &spec.kind {
                ComponentFieldKind::ProfileState {
                    immutable: _,
                    value_schema,
                    ..
                } => {
                    let candidates = register_from_canonical(value)?;
                    for (_, mark) in &candidates {
                        if let MarkValue::Set(item) = mark {
                            if !value_matches_schema(item, value_schema) {
                                return Err(Error::InvalidEnvelope.into());
                            }
                        } else if spec.required {
                            return Err(Error::InvalidEnvelope.into());
                        }
                    }
                    GenericFieldState::Value(build_register(candidates)?)
                }
                ComponentFieldKind::ProfileMap {
                    key_schema,
                    value_schema,
                } => {
                    let CanonicalValue::Map(entries) = value else {
                        return Err(Error::InvalidEnvelope.into());
                    };
                    if entries.is_empty() {
                        return Err(Error::InvalidEnvelope.into());
                    }
                    let mut map = BTreeMap::new();
                    for (key, register) in entries {
                        let CanonicalValue::Text(key) = key else {
                            return Err(Error::InvalidEnvelope.into());
                        };
                        if !value_matches_schema(&CanonicalValue::Text(key.clone()), key_schema) {
                            return Err(Error::InvalidEnvelope.into());
                        }
                        let candidates = register_from_canonical(register)?;
                        for (_, mark) in &candidates {
                            if let MarkValue::Set(item) = mark {
                                if !value_matches_schema(item, value_schema) {
                                    return Err(Error::InvalidEnvelope.into());
                                }
                            }
                        }
                        if map
                            .insert(key.clone(), build_register(candidates)?)
                            .is_some()
                        {
                            return Err(Error::InvalidEnvelope.into());
                        }
                    }
                    GenericFieldState::Map(map)
                }
                _ => return Err(Error::InvalidEnvelope.into()),
            };
            stored.insert(name.clone(), state);
        }
        for (name, spec) in fields {
            if spec.required
                && matches!(spec.kind, ComponentFieldKind::ProfileState { .. })
                && !stored.contains_key(name)
            {
                return Err(Error::InvalidEnvelope.into());
            }
            // Rule P4: an immutable field is written only by the creating operation, so its
            // register holds exactly that one Set candidate.
            if let (
                ComponentFieldKind::ProfileState {
                    immutable: true, ..
                },
                Some(GenericFieldState::Value(register)),
            ) = (&spec.kind, stored.get(name))
            {
                let [only] = register.candidates() else {
                    return Err(Error::InvalidEnvelope.into());
                };
                if only.operation_id() != envelope.created_by
                    || !matches!(only.value(), MarkValue::Set(_))
                {
                    return Err(Error::InvalidEnvelope.into());
                }
            }
        }
        // ADR-0023 rules D1 to D4 for the cells of a dataset.
        if definition.profile() == ComponentProfile::DatasetV3 {
            dataset::admit_dataset_state(&stored)?;
        }
        // Rule C5: the references are exactly the reference fields, and a required one is present.
        for name in envelope.references.keys() {
            if !matches!(
                fields.get(name).map(|spec| &spec.kind),
                Some(ComponentFieldKind::Reference { .. })
            ) {
                return Err(Error::InvalidComponentReference.into());
            }
        }
        for (name, spec) in fields {
            if spec.required
                && matches!(spec.kind, ComponentFieldKind::Reference { .. })
                && !envelope.references.contains_key(name)
            {
                return Err(Error::InvalidComponentReference.into());
            }
        }
        let mut owned_resources = BTreeMap::new();
        for (name, resource) in &envelope.owned_resources {
            let ResourceIdentity::Text(text) = resource;
            let spec = fields.get(name).ok_or(Error::InvalidEnvelope)?;
            if !matches!(spec.kind, ComponentFieldKind::OwnedResource { .. }) {
                return Err(Error::InvalidEnvelope.into());
            }
            if *text != owned_text_id_for_create(envelope.created_by, name)? {
                return Err(Error::InvalidEnvelope.into());
            }
            owned_resources.insert(name.clone(), *text);
        }
        for (name, spec) in fields {
            if matches!(spec.kind, ComponentFieldKind::OwnedResource { .. })
                && !owned_resources.contains_key(name)
            {
                return Err(Error::InvalidEnvelope.into());
            }
        }
        Ok(GenericComponent {
            component_id: envelope.component_id,
            definition: envelope.definition.clone(),
            definition_hash: envelope.definition_hash,
            state_scope_id: envelope.state_scope_id,
            created_by: envelope.created_by,
            fields: stored,
            owned_resources,
            references: envelope.references.clone(),
            extensions: envelope.extensions.clone(),
        })
    }

    /// The text policy of an owned text at snapshot admission (ADR-0022 decision 4; ADR-0024
    /// decision 1, rule I4, and decision 3, rule M3; ADR-0027 Tier 1):
    /// - `TextPolicy::Plain` rejects ALL marks (including suggestion marks while ADR-0024 decision
    ///   6 remains deferred) and ALL inline atoms.
    /// - `TextPolicy::Rich { marks, inlines }` enforces the allowed formatting mark bitmask and
    ///   allowed inline kind bitmask on every mark and inline atom in the snapshot text.
    ///
    /// The violation is `InvalidSnapshot` with the invariant `text_ownership`.
    pub(crate) fn check_text_policies(
        &self,
        texts: &BTreeMap<TextId, crate::TextEntry>,
    ) -> Result<()> {
        for (text_id, text) in texts {
            let Some(policy) = self.owned_text_policy(*text_id) else {
                continue;
            };
            let disallowed_mark = text
                .marks()
                .iter()
                .any(|mark| !policy.allows_mark(&mark.span.key));
            let disallowed_inline = text.inline_count() > 0
                && text
                    .inline_atoms()
                    .iter()
                    .any(|atom| !policy.allows_inline(atom.kind));
            if disallowed_mark || disallowed_inline {
                return Err(collab_types::CollabError::InvalidSnapshot {
                    invariant: collab_types::SnapshotInvariant::TextOwnership,
                });
            }
        }
        Ok(())
    }

    /// Rule O1a for texts at snapshot admission (ADR-0022 decision 2.3, RT1): every run and every
    /// mark operation recorded in a text happens after the creator of that text, the operation 36
    /// of a root text or the 129 of the component that owns it, through the actor clock of the
    /// snapshot. A text that no creating operation made has no creator to compare with; the
    /// ownership partition reports it. The violation is `InvalidSnapshot` with the invariant
    /// `text_ownership`.
    pub(crate) fn check_text_creation_precedes_uses(
        &self,
        causality: &StateCausality<'_>,
        texts: &BTreeMap<TextId, crate::TextEntry>,
    ) -> Result<()> {
        if causality.clock.is_none() {
            return Ok(());
        }
        for (text_id, text) in texts {
            let Some(creation) = self.text_creation(*text_id) else {
                continue;
            };
            for operation in text.operation_ids() {
                if !causality.creation_precedes_use(creation, operation)? {
                    return Err(collab_types::CollabError::InvalidSnapshot {
                        invariant: collab_types::SnapshotInvariant::TextOwnership,
                    });
                }
            }
        }
        Ok(())
    }

    /// The causal rules of a comment thread at snapshot admission, against the causal relation
    /// of the snapshot: the operation 80 of the thread follows the creator of the anchored text
    /// (ADR-0022 decision 2.3, rule O1a; `text_ownership`), every reply and every status
    /// candidate follows that operation 80 (ADR-0024 rule K5; `operation_identity`), and the
    /// status candidates are pairwise causally concurrent (ADR-0024 rule K7 by ADR-0022 rule R1;
    /// `operation_identity`). With `require_clock_coverage`, an operation that the clock does not
    /// hold is refused first as `operation_identity`; without it, such an operation is the local
    /// change in flight. Without a clock there is nothing to check against.
    pub(crate) fn check_comment_threads(
        &self,
        causality: &StateCausality<'_>,
        comments: &BTreeMap<collab_types::CommentId, crate::CommentEntry>,
        require_clock_coverage: bool,
    ) -> Result<()> {
        let Some(clock) = causality.clock else {
            return Ok(());
        };
        let identity = || collab_types::CollabError::InvalidSnapshot {
            invariant: collab_types::SnapshotInvariant::OperationIdentity,
        };
        for thread in comments.values() {
            let creating = thread.creating_operation();
            let operations = thread.operation_ids();
            if require_clock_coverage
                && operations.iter().any(|operation| {
                    !clock.contains_key(&(operation.actor_id, operation.actor_sequence))
                })
            {
                return Err(identity());
            }
            if let Some(text_creation) = self.text_creation(thread.anchor().start.text_id) {
                if !causality.creation_precedes_use(text_creation, creating)? {
                    return Err(collab_types::CollabError::InvalidSnapshot {
                        invariant: collab_types::SnapshotInvariant::TextOwnership,
                    });
                }
            }
            for operation in operations {
                if operation != creating && !causality.creation_precedes_use(creating, operation)? {
                    return Err(identity());
                }
            }
            let candidates = thread.status_register().candidates();
            if candidates
                .windows(2)
                .any(|pair| pair[0].operation_id().actor_id == pair[1].operation_id().actor_id)
            {
                return Err(identity());
            }
            for (index, left) in candidates.iter().enumerate() {
                for right in &candidates[index + 1..] {
                    if causality
                        .operation_happens_before(left.operation_id(), right.operation_id())?
                        || causality
                            .operation_happens_before(right.operation_id(), left.operation_id())?
                    {
                        return Err(identity());
                    }
                }
            }
        }
        Ok(())
    }

    /// The registers of every generic component pass the R1 checks against the causal relation of
    /// a derivation: every candidate is covered by the clock (when required), and the candidates
    /// of one register are pairwise concurrent. Without a clock there is nothing to check against.
    pub(crate) fn check_generic_registers(
        &self,
        causality: &StateCausality<'_>,
        require_clock_coverage: bool,
    ) -> Result<()> {
        let Some(clock) = causality.clock else {
            return Ok(());
        };
        for component in self.generic.values() {
            for state in component.fields.values() {
                let registers: Vec<&ProfileRegister> = match state {
                    GenericFieldState::Value(register) => vec![register],
                    GenericFieldState::Map(entries) => entries.values().collect(),
                };
                for register in registers {
                    if require_clock_coverage {
                        for candidate in register.candidates() {
                            let operation = candidate.operation_id();
                            if !clock.contains_key(&(operation.actor_id, operation.actor_sequence))
                            {
                                return Err(Error::InvalidEnvelope.into());
                            }
                        }
                    }
                    check_register_antichain(register.candidates(), causality)?;
                }
            }
        }
        Ok(())
    }

    /// The per-entry invariants of one generic component after a change was staged (RM4.6 P3, BK5):
    /// what the state derivation and the register checks of the full validation prove for this
    /// component, in the order they prove it. The commit runs it for the components that the change
    /// touched; every other component is unchanged, and the global invariants hold by construction.
    ///
    /// The scope of the envelope, the pinned definition, the owned texts (each exists, and each is
    /// bound to the creating operation of this component), the references (each target exists in
    /// the scope under an allowed definition), and the registers (every candidate follows the
    /// creation of the component, and the candidates of one register are pairwise concurrent under
    /// the relation of the change).
    pub fn validate_component_entry<C: CausalContext>(
        &self,
        component_id: ComponentId,
        scope: ScopeId,
        has_text: &dyn Fn(TextId) -> bool,
        causal: &C,
    ) -> Result<()> {
        let Some(component) = self.generic.get(&component_id) else {
            return Ok(());
        };
        if component.state_scope_id != scope {
            return Err(Error::InvalidEnvelope.into());
        }
        let entry = self
            .registry
            .entries
            .get(&component.definition_hash)
            .ok_or(Error::UnsupportedComponentVersion)?;
        if entry.definition.key != component.definition {
            return Err(Error::UnsupportedComponentVersion.into());
        }
        let definition = &entry.definition;
        for text in component.owned_resources.values() {
            let bound = self
                .owned_texts
                .get(text)
                .is_some_and(|binding| binding.created_by == component.created_by);
            if !has_text(*text) || !bound || self.root_texts.contains_key(text) {
                return Err(Error::OwnershipConflict.into());
            }
        }
        for (field, reference) in &component.references {
            let allowed = match definition.fields().get(field).map(|spec| &spec.kind) {
                Some(ComponentFieldKind::Reference {
                    targets,
                    integrity: ReferenceIntegrity::StrongLocal,
                    ..
                }) => targets,
                Some(ComponentFieldKind::Reference {
                    integrity: ReferenceIntegrity::SoftLoadable,
                    ..
                }) => {
                    if reference.target_scope != scope {
                        return Err(Error::InvalidComponentReference.into());
                    }
                    continue;
                }
                Some(_) | None => return Err(Error::InvalidComponentReference.into()),
            };
            let target = self
                .generic
                .get(&reference.target_component)
                .ok_or(Error::InvalidComponentReference)?;
            if reference.target_scope != scope || !allowed.contains(&target.definition) {
                return Err(Error::InvalidComponentReference.into());
            }
        }
        let mut before = |left: OperationId, right: OperationId| {
            Ok(causal.operation_happens_before(left, right))
        };
        for state in component.fields.values() {
            let registers: Vec<&ProfileRegister> = match state {
                GenericFieldState::Value(register) => vec![register],
                GenericFieldState::Map(entries) => entries.values().collect(),
            };
            for register in registers {
                check_register_antichain_by(register.candidates(), &mut before)?;
                for candidate in register.candidates() {
                    let operation = candidate.operation_id();
                    if operation != component.created_by
                        && !causal.operation_happens_before(component.created_by, operation)
                    {
                        return Err(Error::InvalidEnvelope.into());
                    }
                }
            }
        }
        Ok(())
    }

    /// Rule O1 at snapshot admission (ADR-0022 decision 1): the 129 of a component happens before
    /// every use of the component that the snapshot records. Every register candidate of a
    /// component is the creating operation itself (the initial values of the 129) or happens after
    /// it, and every placement-log entry happens after the 129 of the component that it places and
    /// of every component that its action names (the parent of a slot and the block anchors).
    /// Operations of the creating change count by their operation index, because one actor is a
    /// chain; every other operation is related through the version vectors of the snapshot actor
    /// clock, one lookup per candidate or name. A component that the snapshot does not hold has no
    /// creation to compare with, so an anchor that names one stays the diagnostic of ADR-0022
    /// decision 8.2. A register violation is `InvalidEnvelope`, a placement violation
    /// `InvalidPlacement`, as the apply path refuses the same forgeries. The decode of a snapshot
    /// runs this after the wrapper has validated the actor clock.
    pub(crate) fn check_creation_precedes_uses(
        &self,
        causality: &StateCausality<'_>,
    ) -> Result<()> {
        if causality.clock.is_none() {
            return Ok(());
        }
        for component in self.generic.values() {
            for state in component.fields.values() {
                let registers: Vec<&ProfileRegister> = match state {
                    GenericFieldState::Value(register) => vec![register],
                    GenericFieldState::Map(entries) => entries.values().collect(),
                };
                for register in registers {
                    for candidate in register.candidates() {
                        let operation = candidate.operation_id();
                        if operation != component.created_by
                            && !causality.creation_precedes_use(component.created_by, operation)?
                        {
                            return Err(Error::InvalidEnvelope.into());
                        }
                    }
                }
            }
        }
        for entry in self.placement.log().values() {
            let named = std::iter::once(entry.component_id)
                .chain(placement_named_components(&entry.action));
            for component_id in named {
                let Some(component) = self.generic.get(&component_id) else {
                    continue;
                };
                if !causality.creation_precedes_use(component.created_by, entry.operation_id)? {
                    return Err(Error::InvalidPlacement.into());
                }
            }
        }
        Ok(())
    }
}

/// Builds a register from decoded candidates. The candidates were read in canonical order; a
/// register that is not strictly ascending by OperationId is invalid (rule R1).
fn build_register(candidates: Vec<(OperationId, MarkValue)>) -> Result<ProfileRegister> {
    ProfileRegister::from_sorted_candidates(candidates, |_, _| false)
        .map_err(|_| Error::InvalidEnvelope.into())
}

#[cfg(test)]
mod predecessor_tests {
    //! RM4.5 review fix F1, item 1, at the kernel: the causal predecessor rules O1 and O4 of
    //! ADR-0022. The causal relation is given by the test, so the same function that the runtime
    //! calls decides every case.
    use super::*;
    use collab_text::NoCausalContext;
    use collab_types::{CollabError, ComponentKernelError, PinnedDefinitionKey, TextId};

    /// Operations of one actor are a chain ordered by (sequence, index); other pairs are related
    /// only when listed.
    struct Past(Vec<(OperationId, OperationId)>);

    impl CausalContext for Past {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            if candidate.actor_id == current.actor_id {
                return (candidate.actor_sequence, candidate.operation_index)
                    < (current.actor_sequence, current.operation_index);
            }
            self.0.contains(&(candidate, current))
        }
    }

    fn op(actor: u8, sequence: u64, index: u32) -> OperationId {
        OperationId::new(ActorId::from_bytes([actor; 16]), sequence, index).unwrap()
    }

    fn pinned(type_id: &str) -> PinnedDefinitionKey {
        let key = ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
        };
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: ComponentRegistry::official()
                .definition(&key)
                .unwrap()
                .hash(),
        }
    }

    fn heading(kernel: &mut ComponentKernelMetadata, at: OperationId) -> ComponentId {
        kernel
            .create_generic(
                &ComponentCreate {
                    definition: pinned("core.heading"),
                    initial_fields: BTreeMap::from([("level".to_owned(), CanonicalValue::Int(1))]),
                    references: BTreeMap::new(),
                },
                at,
                ScopeId::default(),
                &NoCausalContext,
            )
            .unwrap()
            .component_id
    }

    fn set_level(component_id: ComponentId) -> ComponentSetField {
        ComponentSetField {
            component_id,
            field: "level".into(),
            key: None,
            value: MarkValue::Set(CanonicalValue::Int(2)),
        }
    }

    #[test]
    fn set_generic_field_requires_the_creation_in_the_causal_past() {
        // Rule O1: the 129 of the component is in the causal past of the 130, or earlier in the
        // same change. A component that exists in the store but was created concurrently is not
        // enough, and a refused write leaves the store unchanged.
        let mut kernel = ComponentKernelMetadata::default();
        let created = op(1, 1, 0);
        let component = heading(&mut kernel, created);
        let before = kernel.clone();
        let concurrent = op(2, 1, 0);
        assert_eq!(
            kernel
                .set_generic_field(&set_level(component), concurrent, &Past(Vec::new()))
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidComponentReference),
            "a concurrent write is refused"
        );
        assert_eq!(kernel, before, "a refused write changes nothing");
        kernel
            .set_generic_field(
                &set_level(component),
                concurrent,
                &Past(vec![(created, concurrent)]),
            )
            .expect("the creation is in the causal past");
        // The same change: a lower operation index counts, an equal or higher one does not.
        let mut same_change = ComponentKernelMetadata::default();
        let component = heading(&mut same_change, op(3, 1, 0));
        same_change
            .set_generic_field(&set_level(component), op(3, 1, 1), &NoCausalContext)
            .expect("an earlier operation of the same change counts");
        let mut same_index = ComponentKernelMetadata::default();
        let component = heading(&mut same_index, op(3, 1, 1));
        assert!(same_index
            .set_generic_field(&set_level(component), op(3, 1, 0), &NoCausalContext)
            .is_err());
    }

    #[test]
    fn the_live_component_budget_is_an_admission_rule_and_not_a_commit_rule() {
        // RM4.6 P4 (rule B-1 and rule B-4): a kernel takes the 65,537th live component (a replicated
        // change is never refused for a budget), and the admission of its state, which is what a
        // snapshot meets, refuses it. This replaces the O(1) component check that RM4.6 P3 added
        // to every commit, which is gone.
        let mut kernel = ComponentKernelMetadata::default();
        for index in 0..MAX_LIVE_COMPONENTS {
            heading(&mut kernel, op(1, index as u64 + 1, 0));
        }
        assert_eq!(kernel.lifecycle_counts(), Some((MAX_LIVE_COMPONENTS, 0)));
        heading(&mut kernel, op(1, MAX_LIVE_COMPONENTS as u64 + 1, 0));
        assert_eq!(
            kernel.lifecycle_counts(),
            Some((MAX_LIVE_COMPONENTS + 1, 0)),
            "creating past the budget is admitted"
        );
        let texts = BTreeMap::new();
        let comments = BTreeMap::new();
        let refs = || crate::SnapshotMaterializedRefs {
            texts: &texts,
            comments: &comments,
        };
        assert_eq!(
            kernel
                .validated_state_with_causal(ScopeId::default(), refs(), None, None)
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::LimitExceeded {
                resource: "live components per scope",
                actual: MAX_LIVE_COMPONENTS + 1,
                maximum: MAX_LIVE_COMPONENTS,
            }),
            "the admission refuses it, before anything else is derived"
        );
    }

    #[test]
    fn root_text_creation_derives_its_identity_and_refuses_a_second_creation() {
        // ADR-0022 decision 2.3 (RT1): operation 36 records one root text under the identity that
        // its OperationId derives, and the identity is a pure function of that OperationId.
        let mut kernel = ComponentKernelMetadata::default();
        let created = op(1, 1, 0);
        let text = kernel.create_root_text(created).unwrap();
        assert_eq!(
            text,
            collab_history::root_text_id_for_create(created).unwrap()
        );
        assert_eq!(kernel.root_text_creation(text), Some(created));
        assert_eq!(kernel.text_creation(text), Some(created));
        assert_eq!(
            kernel.root_texts().collect::<Vec<_>>(),
            vec![(text, created)]
        );
        // The same operation cannot create twice: a derived identity that names a text is a
        // conflict (rule I2), and a refused creation changes nothing.
        let before = kernel.clone();
        assert_eq!(
            kernel.create_root_text(created).unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::OwnershipConflict)
        );
        assert_eq!(kernel, before);
        // A second operation derives a second text.
        let other = kernel.create_root_text(op(1, 2, 0)).unwrap();
        assert_ne!(other, text);
        assert_eq!(kernel.root_texts().count(), 2);
        // An owned text is not a root text, and a root text is not an owned text.
        let component = heading(&mut kernel, op(2, 1, 0));
        let owned = kernel
            .generic_component(component)
            .unwrap()
            .owned_resources()["text"];
        assert_eq!(kernel.root_text_creation(owned), None);
        assert_eq!(kernel.text_creation(owned), Some(op(2, 1, 0)));
        assert_eq!(kernel.owned_text_creation(text), None);
        assert_eq!(kernel.text_creation(TextId::from_bytes([9; 16])), None);
    }

    #[test]
    fn text_creation_must_precede_text_operations_in_the_causal_past() {
        // ADR-0022 decision 2.3: the creator of a text, the 36 of a root text or the 129 of its
        // owner, is in the causal past of every operation 32 to 35 on the text, or earlier in the
        // same change. A text that no creator made is refused, a concurrent creator is refused
        // with the same class, and the answer never depends on what the receiver holds.
        let mut kernel = ComponentKernelMetadata::default();
        let root_created = op(1, 1, 0);
        let root = kernel.create_root_text(root_created).unwrap();
        let component = heading(&mut kernel, op(1, 2, 0));
        let owned = kernel
            .generic_component(component)
            .unwrap()
            .owned_resources()["text"];
        let structural =
            |result: collab_types::Result<()>| matches!(result, Err(CollabError::Structural(_)));
        for (text, creation) in [(root, root_created), (owned, op(1, 2, 0))] {
            // Concurrent: refused.
            let concurrent = op(2, 1, 0);
            assert!(structural(kernel.require_text_creation_before(
                text,
                concurrent,
                &Past(Vec::new())
            )));
            // In the causal past: accepted.
            kernel
                .require_text_creation_before(text, concurrent, &Past(vec![(creation, concurrent)]))
                .expect("the creator is in the causal past");
            // The same change: a lower index counts, an equal or a higher one does not.
            kernel
                .require_text_creation_before(text, op(1, 3, 5), &Past(Vec::new()))
                .expect("a later operation of the same actor chain counts");
        }
        // The same change, exactly: the 36 at index 0 and an insert at index 1 of one change.
        let mut same = ComponentKernelMetadata::default();
        let text = same.create_root_text(op(3, 1, 0)).unwrap();
        same.require_text_creation_before(text, op(3, 1, 1), &NoCausalContext)
            .expect("an earlier operation of the same change counts");
        assert!(structural(same.require_text_creation_before(
            text,
            op(3, 1, 0),
            &NoCausalContext
        )));
        // An unknown text is refused whatever the causal context says.
        assert!(structural(kernel.require_text_creation_before(
            TextId::from_bytes([9; 16]),
            op(2, 1, 0),
            &Past(vec![(root_created, op(2, 1, 0))])
        )));
    }

    #[test]
    fn create_generic_requires_the_strong_target_in_the_causal_past() {
        // Rule O4: the 129 of a strong_local target is a causal predecessor of the creating 129.
        let mut kernel = ComponentKernelMetadata::default();
        let dataset_at = op(1, 1, 0);
        let dataset = kernel
            .create_generic(
                &ComponentCreate {
                    definition: pinned("core.dataset"),
                    initial_fields: BTreeMap::from([(
                        "columns".to_owned(),
                        CanonicalValue::Array(Vec::new()),
                    )]),
                    references: BTreeMap::new(),
                },
                dataset_at,
                ScopeId::default(),
                &NoCausalContext,
            )
            .unwrap()
            .component_id;
        let view = ComponentCreate {
            definition: pinned("core.table-view"),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::from([(
                "source".to_owned(),
                ComponentReference {
                    target_scope: ScopeId::default(),
                    target_component: dataset,
                },
            )]),
        };
        let view_at = op(2, 1, 0);
        let before = kernel.clone();
        assert_eq!(
            kernel
                .create_generic(&view, view_at, ScopeId::default(), &Past(Vec::new()))
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::InvalidComponentReference),
            "a target created concurrently is refused"
        );
        assert_eq!(kernel, before, "a refused creation changes nothing");
        kernel
            .create_generic(
                &view,
                view_at,
                ScopeId::default(),
                &Past(vec![(dataset_at, view_at)]),
            )
            .expect("the target is in the causal past");
    }

    #[test]
    fn owned_text_binding_names_the_owner_creation_and_the_policy() {
        // The text policy and the creating operation of an owner are reachable from the text, so
        // an operation 34 can be checked against rule O4 without scanning the components.
        let mut kernel = ComponentKernelMetadata::default();
        let created = op(4, 1, 0);
        let component = heading(&mut kernel, created);
        let text: TextId = kernel
            .generic_component(component)
            .unwrap()
            .owned_resources()["text"];
        assert_eq!(kernel.owned_text_policy(text), Some(TextPolicy::rich_all()));
        assert_eq!(kernel.owned_text_creation(text), Some(created));
        assert_eq!(
            kernel.owned_text_creation(TextId::from_bytes([9; 16])),
            None
        );
    }
}

#[cfg(test)]
mod antichain_tests {
    //! RM4.5 review fix F1, item 3: the register antichain check answers happens-before from
    //! per-change version vectors built once (ADR-0022 decision 8.6), refuses two candidates of
    //! one actor before any causal query, and reads no dependency set per pair. The counters are
    //! deterministic operation counts, never timings.
    use super::*;
    use collab_text::NoCausalContext;
    use collab_types::{CollabError, ComponentKernelError, PinnedDefinitionKey};

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn op(byte: u8, sequence: u64, index: u32) -> OperationId {
        OperationId::new(actor(byte), sequence, index).unwrap()
    }

    fn change_id(number: u32) -> ChangeId {
        let mut bytes = [0u8; 32];
        bytes[..4].copy_from_slice(&number.to_be_bytes());
        bytes[31] = 1;
        ChangeId::from_bytes(bytes)
    }

    /// The causal relation of the writers: each observed the creation of the component.
    struct ObservesCreation(OperationId);

    impl CausalContext for ObservesCreation {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            candidate == self.0 || NoCausalContext.operation_happens_before(candidate, current)
        }
    }

    fn heading_key() -> PinnedDefinitionKey {
        let key = ComponentDefinitionKey {
            type_id: "core.heading".into(),
            schema_version: 1,
        };
        PinnedDefinitionKey {
            type_id: "core.heading".into(),
            schema_version: 1,
            definition_hash: ComponentRegistry::official()
                .definition(&key)
                .unwrap()
                .hash(),
        }
    }

    /// A heading created at `(1, 1, 0)` whose level register holds one candidate from each of
    /// `writers` concurrent actors. The history is a chain of `length` changes of actor 1 (the
    /// first holds the creation) and one change of each writer, which depends on the end of the
    /// chain, so the causal past of every writer is `length` changes deep. Returns the kernel,
    /// the clock, and the dependency sets.
    #[allow(clippy::type_complexity)]
    fn concurrent_writers(
        length: u32,
        writers: u8,
    ) -> (
        ComponentKernelMetadata,
        BTreeMap<(ActorId, u64), ChangeId>,
        BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    ) {
        let mut kernel = ComponentKernelMetadata::default();
        let created = op(1, 1, 0);
        let component = kernel
            .create_generic(
                &ComponentCreate {
                    definition: heading_key(),
                    initial_fields: BTreeMap::from([("level".to_owned(), CanonicalValue::Int(1))]),
                    references: BTreeMap::new(),
                },
                created,
                ScopeId::default(),
                &NoCausalContext,
            )
            .unwrap()
            .component_id;
        let mut clock = BTreeMap::new();
        let mut dependencies = BTreeMap::new();
        for sequence in 1..=u64::from(length) {
            let id = change_id(sequence as u32);
            clock.insert((actor(1), sequence), id);
            dependencies.insert(
                id,
                if sequence == 1 {
                    BTreeSet::new()
                } else {
                    BTreeSet::from([change_id(sequence as u32 - 1)])
                },
            );
        }
        for writer in 0..writers {
            let byte = 10 + writer;
            let id = change_id(1_000 + u32::from(writer));
            clock.insert((actor(byte), 1), id);
            dependencies.insert(id, BTreeSet::from([change_id(length)]));
            kernel
                .set_generic_field(
                    &ComponentSetField {
                        component_id: component,
                        field: "level".into(),
                        key: None,
                        value: MarkValue::Set(CanonicalValue::Int(2 + i128::from(writer % 4))),
                    },
                    op(byte, 1, 0),
                    &ObservesCreation(created),
                )
                .unwrap();
        }
        (kernel, clock, dependencies)
    }

    /// How many changes the retired per-pair walk visited for one pair: the breadth-first search
    /// backwards from the later change over the direct dependencies, as
    /// `snapshot_happens_before` does.
    fn walk_visits(
        clock: &BTreeMap<(ActorId, u64), ChangeId>,
        dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>,
        candidate: OperationId,
        current: OperationId,
    ) -> usize {
        let (Some(from), Some(to)) = (
            clock.get(&(candidate.actor_id, candidate.actor_sequence)),
            clock.get(&(current.actor_id, current.actor_sequence)),
        ) else {
            return 0;
        };
        let mut seen = BTreeSet::new();
        let mut frontier = vec![*to];
        while let Some(change) = frontier.pop() {
            for dependency in dependencies.get(&change).into_iter().flatten() {
                if dependency == from {
                    return seen.len();
                }
                if seen.insert(*dependency) {
                    frontier.push(*dependency);
                }
            }
        }
        seen.len()
    }

    #[test]
    fn register_antichain_uses_version_vectors_built_once() {
        // The level register holds `writers` pairwise concurrent candidates. The check builds the
        // version vectors once (one unit per change of the clock, whatever the number of pairs)
        // and answers each ordered pair with one lookup: the count of queries depends on the
        // number of candidates only, never on the length of the history, so no pair walks a
        // dependency set.
        let writers = 8u8;
        let pairs = usize::from(writers) * (usize::from(writers) - 1);
        let mut observed = Vec::new();
        for length in [50u32, 500] {
            let (kernel, clock, dependencies) = concurrent_writers(length, writers);
            let component = kernel.generic_components().next().unwrap();
            assert_eq!(
                match component.fields().get("level").unwrap() {
                    GenericFieldState::Value(register) => register.candidate_count(),
                    GenericFieldState::Map(_) => unreachable!(),
                },
                usize::from(writers),
                "the register holds one candidate per writer"
            );
            reset_placement_graph_changes();
            reset_register_pair_queries();
            let causality = StateCausality::from_maps(Some(&clock), Some(&dependencies));
            kernel.check_generic_registers(&causality, true).unwrap();
            observed.push((
                clock.len(),
                placement_graph_changes(),
                register_pair_queries(),
            ));
            // The retired walk would have visited about `length` changes for each ordered pair.
            let mut walked = 0;
            for left in 0..writers {
                for right in 0..writers {
                    if left != right {
                        walked += walk_visits(
                            &clock,
                            &dependencies,
                            op(10 + left, 1, 0),
                            op(10 + right, 1, 0),
                        );
                    }
                }
            }
            assert!(
                walked >= pairs * (length as usize - 1),
                "the retired walk read {walked} dependency sets for {pairs} pairs"
            );
        }
        for (clock_len, graph_changes, queries) in &observed {
            assert_eq!(
                graph_changes, clock_len,
                "the vectors are built once: one unit per change of the clock"
            );
            assert_eq!(*queries, pairs, "one lookup per ordered pair of candidates");
        }
        assert_ne!(
            observed[0].0, observed[1].0,
            "the two histories differ in length"
        );
        assert_eq!(
            observed[0].2, observed[1].2,
            "the queries do not grow with the history"
        );
    }

    #[test]
    fn register_check_builds_no_vector_for_singleton_registers() {
        // A register with one candidate needs no causal relation, so a document without
        // concurrent writes pays for no construction at all.
        let (kernel, clock, dependencies) = concurrent_writers(200, 1);
        reset_placement_graph_changes();
        reset_register_pair_queries();
        let causality = StateCausality::from_maps(Some(&clock), Some(&dependencies));
        kernel.check_generic_registers(&causality, true).unwrap();
        assert_eq!(placement_graph_changes(), 0, "no version vector was built");
        assert_eq!(register_pair_queries(), 0);
    }

    #[test]
    fn register_candidates_of_one_actor_are_refused_without_a_causal_query() {
        // Two candidates of one actor are comparable by construction, so the single pass over the
        // sorted candidates refuses them before any pair is asked and before any vector is built.
        let (mut kernel, clock, dependencies) = concurrent_writers(20, 3);
        let component_id = kernel.generic_components().next().unwrap().component_id();
        let register = ProfileRegister::from_sorted_candidates(
            vec![
                (op(10, 1, 0), MarkValue::Set(CanonicalValue::Int(2))),
                (op(11, 1, 0), MarkValue::Set(CanonicalValue::Int(3))),
                (op(11, 2, 0), MarkValue::Set(CanonicalValue::Int(4))),
            ],
            |_, _| false,
        )
        .unwrap();
        Arc::make_mut(kernel.generic.get_mut(&component_id).unwrap())
            .fields
            .insert("level".into(), GenericFieldState::Value(register));
        reset_placement_graph_changes();
        reset_register_pair_queries();
        let causality = StateCausality::from_maps(Some(&clock), Some(&dependencies));
        assert_eq!(
            kernel.check_generic_registers(&causality, false),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::InvalidEnvelope
            ))
        );
        assert_eq!(register_pair_queries(), 0, "no causal query was made");
        assert_eq!(placement_graph_changes(), 0, "no vector was built");
    }

    /// A small deterministic generator.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, bound: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) % bound
        }
    }

    #[test]
    fn version_vectors_answer_like_the_dependency_walk_on_random_histories() {
        // The register checks used a breadth-first walk of the dependency sets for every pair. The
        // walk survives as the test reference, and the vectors must give its answer for every
        // pair of operations of random histories: several actors, each change depending on its
        // actor's previous change and on a random subset of earlier changes.
        let mut generator = Lcg(7);
        for _ in 0..20 {
            let actors = 2 + generator.next(5) as u8;
            let mut clock = BTreeMap::new();
            let mut dependencies = BTreeMap::new();
            let mut next_sequence = vec![1u64; usize::from(actors)];
            let mut ids: Vec<ChangeId> = Vec::new();
            for number in 0..(10 + generator.next(30)) as u32 {
                let who = generator.next(u64::from(actors)) as usize;
                let sequence = next_sequence[who];
                next_sequence[who] += 1;
                let id = change_id(number + 1);
                let mut deps = BTreeSet::new();
                if sequence > 1 {
                    deps.insert(clock[&(actor(who as u8), sequence - 1)]);
                }
                for _ in 0..generator.next(3) {
                    if !ids.is_empty() {
                        deps.insert(ids[generator.next(ids.len() as u64) as usize]);
                    }
                }
                clock.insert((actor(who as u8), sequence), id);
                dependencies.insert(id, deps);
                ids.push(id);
            }
            let causality = StateCausality::from_maps(Some(&clock), Some(&dependencies));
            let operations: Vec<OperationId> = clock
                .keys()
                .map(|(who, sequence)| OperationId::new(*who, *sequence, 0).unwrap())
                .collect();
            for &left in &operations {
                for &right in &operations {
                    assert_eq!(
                        causality.operation_happens_before(left, right).unwrap(),
                        snapshot_happens_before(&clock, &dependencies, left, right),
                        "{left:?} before {right:?}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod creation_precedence_tests {
    //! RM4.5 review fix F2, item 5: snapshot admission mirrors rule O1 of ADR-0022. A register
    //! candidate must be the creating operation itself or happen after the 129 of its component,
    //! and a placement-log entry must happen after the 129 of every component that it names. The
    //! apply path refuses a forged history since F1, so each test builds an honest store and then
    //! asks the admission check with a causal relation of its own, in which the writer does or does
    //! not observe the creation. The relation is the snapshot actor clock through the version
    //! vectors of F1 (`StateCausality`), and each candidate or name costs one lookup.
    use super::*;
    use collab_text::NoCausalContext;
    use collab_types::{
        BlockRef, CollabError, ComponentKernelError, PinnedDefinitionKey, PlacementAction,
        PlacementTarget,
    };

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn op(byte: u8, sequence: u64, index: u32) -> OperationId {
        OperationId::new(actor(byte), sequence, index).unwrap()
    }

    fn change_id(number: u8) -> ChangeId {
        let mut bytes = [0u8; 32];
        bytes[0] = number;
        bytes[31] = 1;
        ChangeId::from_bytes(bytes)
    }

    /// The writers observed the creation, so the apply path admits their writes.
    struct ObservesCreation(OperationId);

    impl CausalContext for ObservesCreation {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            candidate == self.0 || NoCausalContext.operation_happens_before(candidate, current)
        }
    }

    fn heading_key() -> PinnedDefinitionKey {
        let key = ComponentDefinitionKey {
            type_id: "core.heading".into(),
            schema_version: 1,
        };
        PinnedDefinitionKey {
            type_id: "core.heading".into(),
            schema_version: 1,
            definition_hash: ComponentRegistry::official()
                .definition(&key)
                .unwrap()
                .hash(),
        }
    }

    fn create_heading(kernel: &mut ComponentKernelMetadata, at: OperationId) -> ComponentId {
        kernel
            .create_generic(
                &ComponentCreate {
                    definition: heading_key(),
                    initial_fields: BTreeMap::from([("level".to_owned(), CanonicalValue::Int(1))]),
                    references: BTreeMap::new(),
                },
                at,
                ScopeId::default(),
                &NoCausalContext,
            )
            .unwrap()
            .component_id
    }

    fn write_level(
        kernel: &mut ComponentKernelMetadata,
        component_id: ComponentId,
        at: OperationId,
        creation: OperationId,
    ) {
        kernel
            .set_generic_field(
                &ComponentSetField {
                    component_id,
                    field: "level".into(),
                    key: None,
                    value: MarkValue::Set(CanonicalValue::Int(3)),
                },
                at,
                &ObservesCreation(creation),
            )
            .unwrap();
    }

    type Clock = BTreeMap<(ActorId, u64), ChangeId>;
    type Dependencies = BTreeMap<ChangeId, BTreeSet<ChangeId>>;

    /// Changes `(actor, 1)` for each listed actor byte; `edges` lists `(from, to)`: the change of
    /// `to` depends on the change of `from`.
    fn history(actors: &[u8], edges: &[(u8, u8)]) -> (Clock, Dependencies) {
        let mut clock = Clock::new();
        let mut dependencies = Dependencies::new();
        for &byte in actors {
            clock.insert((actor(byte), 1), change_id(byte));
            dependencies.insert(change_id(byte), BTreeSet::new());
        }
        for &(from, to) in edges {
            dependencies
                .get_mut(&change_id(to))
                .unwrap()
                .insert(change_id(from));
        }
        (clock, dependencies)
    }

    fn check(
        kernel: &ComponentKernelMetadata,
        clock: &Clock,
        dependencies: &Dependencies,
    ) -> Result<()> {
        kernel.check_creation_precedes_uses(&StateCausality::from_maps(
            Some(clock),
            Some(dependencies),
        ))
    }

    #[test]
    fn a_register_candidate_after_the_creation_is_admitted() {
        let mut kernel = ComponentKernelMetadata::default();
        let created = op(1, 1, 0);
        let component = create_heading(&mut kernel, created);
        write_level(&mut kernel, component, op(2, 1, 0), created);
        let (clock, dependencies) = history(&[1, 2], &[(1, 2)]);
        check(&kernel, &clock, &dependencies).expect("the writer observed the creation");
    }

    #[test]
    fn a_register_candidate_concurrent_with_the_creation_is_refused() {
        let mut kernel = ComponentKernelMetadata::default();
        let created = op(1, 1, 0);
        let component = create_heading(&mut kernel, created);
        write_level(&mut kernel, component, op(2, 1, 0), created);
        // The same store under a clock in which actor 2 never saw actor 1.
        let (clock, dependencies) = history(&[1, 2], &[]);
        assert_eq!(
            check(&kernel, &clock, &dependencies),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::InvalidEnvelope
            ))
        );
    }

    #[test]
    fn the_creating_operation_and_its_initial_values_need_no_causal_query() {
        // The initial value of a 129 is a candidate whose OperationId is the creation itself.
        let mut kernel = ComponentKernelMetadata::default();
        create_heading(&mut kernel, op(1, 1, 0));
        let (clock, dependencies) = history(&[1], &[]);
        reset_register_pair_queries();
        check(&kernel, &clock, &dependencies).expect("the creation is not after itself");
        assert_eq!(register_pair_queries(), 0);
    }

    #[test]
    fn a_write_of_the_same_change_counts_only_at_a_higher_operation_index() {
        // Rule O1: an earlier operation of the same change counts. A candidate at a lower index of
        // the creating change, or one that is not after the creation, does not.
        let mut kernel = ComponentKernelMetadata::default();
        let created = op(1, 1, 0);
        let component = create_heading(&mut kernel, created);
        write_level(&mut kernel, component, op(1, 1, 1), created);
        let (clock, dependencies) = history(&[1], &[]);
        check(&kernel, &clock, &dependencies).expect("index 1 follows the creation at index 0");

        let mut forged = ComponentKernelMetadata::default();
        let component = create_heading(&mut forged, op(1, 1, 1));
        let register = ProfileRegister::from_sorted_candidates(
            vec![(op(1, 1, 0), MarkValue::Set(CanonicalValue::Int(2)))],
            |_, _| false,
        )
        .unwrap();
        Arc::make_mut(forged.generic.get_mut(&component).unwrap())
            .fields
            .insert("level".into(), GenericFieldState::Value(register));
        assert_eq!(
            check(&forged, &clock, &dependencies),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::InvalidEnvelope
            )),
            "a candidate at index 0 precedes the creation at index 1"
        );
    }

    #[test]
    fn each_cross_actor_candidate_costs_one_relation_lookup() {
        // Three writers, each after the creation and concurrent with each other.
        let mut kernel = ComponentKernelMetadata::default();
        let created = op(1, 1, 0);
        let component = create_heading(&mut kernel, created);
        for writer in [2u8, 3, 4] {
            write_level(&mut kernel, component, op(writer, 1, 0), created);
        }
        let (clock, dependencies) = history(&[1, 2, 3, 4], &[(1, 2), (1, 3), (1, 4)]);
        reset_register_pair_queries();
        check(&kernel, &clock, &dependencies).unwrap();
        assert_eq!(register_pair_queries(), 3, "one lookup per candidate");
    }

    fn placement_entry(
        component_id: ComponentId,
        at: OperationId,
        action: PlacementAction,
    ) -> PlacementLogEntry {
        PlacementLogEntry {
            operation_id: at,
            component_id,
            action,
        }
    }

    #[test]
    fn a_placement_entry_must_happen_after_the_creation_of_every_component_it_names() {
        let mut kernel = ComponentKernelMetadata::default();
        let placed = create_heading(&mut kernel, op(1, 1, 0));
        let anchor = create_heading(&mut kernel, op(1, 1, 1));
        let attach = PlacementAction::Attach {
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(anchor),
            after: BlockRef::End,
        };
        kernel.record_placement(placement_entry(placed, op(2, 1, 0), attach));
        let (observing, observing_deps) = history(&[1, 2], &[(1, 2)]);
        check(&kernel, &observing, &observing_deps).expect("the placing change observed both");
        let (concurrent, concurrent_deps) = history(&[1, 2], &[]);
        assert_eq!(
            check(&kernel, &concurrent, &concurrent_deps),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::InvalidPlacement
            )),
            "the placed component and its anchor were created concurrently"
        );

        // The slot parent is named too: an entry whose placed component and anchor are fine
        // (created by the placing actor itself) but whose parent was created concurrently.
        let mut by_parent = ComponentKernelMetadata::default();
        let child = create_heading(&mut by_parent, op(2, 1, 0));
        let slot_parent = create_heading(&mut by_parent, op(1, 1, 0));
        by_parent.record_placement(placement_entry(
            child,
            op(2, 1, 1),
            PlacementAction::Attach {
                target: PlacementTarget::ComponentSlot {
                    parent: slot_parent,
                    slot: "children".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        ));
        check(&by_parent, &observing, &observing_deps).expect("the parent was observed");
        assert_eq!(
            check(&by_parent, &concurrent, &concurrent_deps),
            Err(CollabError::ComponentKernel(
                ComponentKernelError::InvalidPlacement
            )),
            "the slot parent was created concurrently"
        );
    }

    #[test]
    fn a_name_that_the_snapshot_does_not_hold_is_a_diagnostic_and_not_a_refusal() {
        // ADR-0022 decision 8.2: an anchor that names no placed component is a skipped step with a
        // recorded diagnostic, so the creation check does not refuse a component that is absent.
        let mut kernel = ComponentKernelMetadata::default();
        let placed = create_heading(&mut kernel, op(1, 1, 0));
        kernel.record_placement(placement_entry(
            placed,
            op(2, 1, 0),
            PlacementAction::Attach {
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(ComponentId::from_bytes([0x77; 16])),
                after: BlockRef::End,
            },
        ));
        let (clock, dependencies) = history(&[1, 2], &[(1, 2)]);
        check(&kernel, &clock, &dependencies).expect("an absent anchor is not a creation failure");
    }
}

#[cfg(test)]
mod incremental_validation_tests {
    //! RM4.6 P3 (BK5): the per-entry validation of a staged change reports the class that the full
    //! validation of a snapshot reports for the same entry, for each invariant of an entry: the scope
    //! of the envelope, the owned texts, the references, and the registers. The full validation is the
    //! derivation of the component state and the register checks against the actor clock of a
    //! snapshot; the incremental validation is `validate_component_entry` over the causal relation of
    //! the change. A corrupt entry is forged through the private fields, as the forged-register tests
    //! of this file do.
    use super::*;
    use collab_text::{NoCausalContext, ProductionTextState};
    use collab_types::{
        CollabError, ComponentKernelError, ComponentReference, PinnedDefinitionKey,
    };

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn op(byte: u8, sequence: u64, index: u32) -> OperationId {
        OperationId::new(actor(byte), sequence, index).unwrap()
    }

    fn change_id(number: u32) -> ChangeId {
        let mut bytes = [0u8; 32];
        bytes[..4].copy_from_slice(&number.to_be_bytes());
        bytes[31] = 2;
        ChangeId::from_bytes(bytes)
    }

    fn pinned(type_id: &str) -> PinnedDefinitionKey {
        let key = ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
        };
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: ComponentRegistry::official()
                .definition(&key)
                .unwrap()
                .hash(),
        }
    }

    /// A heading created at `(1, 1, 0)` in `scope`, and the text that it owns.
    fn heading(kernel: &mut ComponentKernelMetadata, scope: ScopeId) -> (ComponentId, TextId) {
        let created = kernel
            .create_generic(
                &ComponentCreate {
                    definition: pinned("core.heading"),
                    initial_fields: BTreeMap::from([("level".to_owned(), CanonicalValue::Int(1))]),
                    references: BTreeMap::new(),
                },
                op(1, 1, 0),
                scope,
                &NoCausalContext,
            )
            .unwrap();
        (created.component_id, created.owned_texts[0].1)
    }

    /// Operations of one actor are a chain; other pairs are related only when listed.
    struct Past(Vec<(OperationId, OperationId)>);

    impl CausalContext for Past {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            if candidate.actor_id == current.actor_id {
                return (candidate.actor_sequence, candidate.operation_index)
                    < (current.actor_sequence, current.operation_index);
            }
            self.0.contains(&(candidate, current))
        }
    }

    /// A chain of changes by actors 1, 2, and 3: change 2 depends on 1 and change 3 on 2, so the
    /// operations of the three actors are totally ordered.
    #[allow(clippy::type_complexity)]
    fn chain() -> (
        BTreeMap<(ActorId, u64), ChangeId>,
        BTreeMap<ChangeId, BTreeSet<ChangeId>>,
        Past,
    ) {
        let clock = BTreeMap::from([
            ((actor(1), 1), change_id(1)),
            ((actor(2), 1), change_id(2)),
            ((actor(3), 1), change_id(3)),
        ]);
        let dependencies = BTreeMap::from([
            (change_id(1), BTreeSet::new()),
            (change_id(2), BTreeSet::from([change_id(1)])),
            (change_id(3), BTreeSet::from([change_id(2)])),
        ]);
        let past = Past(vec![
            (op(1, 1, 0), op(2, 1, 0)),
            (op(1, 1, 0), op(3, 1, 0)),
            (op(2, 1, 0), op(3, 1, 0)),
        ]);
        (clock, dependencies, past)
    }

    /// The full validation of the kernel against `clock` and `dependencies`: the state derivation,
    /// then the register checks of a decoded snapshot.
    fn full(
        kernel: &ComponentKernelMetadata,
        scope: ScopeId,
        texts: &BTreeMap<TextId, crate::TextEntry>,
        clock: &BTreeMap<(ActorId, u64), ChangeId>,
        dependencies: &BTreeMap<ChangeId, BTreeSet<ChangeId>>,
    ) -> Result<()> {
        let comments = BTreeMap::new();
        kernel.state_with_causal(
            scope,
            crate::SnapshotMaterializedRefs {
                texts,
                comments: &comments,
            },
            Some(clock),
            Some(dependencies),
        )?;
        kernel.check_registers_against_clock(clock, dependencies, texts, &comments)
    }

    fn texts_of(held: &[TextId]) -> BTreeMap<TextId, crate::TextEntry> {
        held.iter()
            .map(|id| (*id, std::sync::Arc::new(ProductionTextState::new(*id))))
            .collect()
    }

    fn register(candidates: Vec<(OperationId, MarkValue)>) -> ProfileRegister {
        ProfileRegister::from_sorted_candidates(candidates, |_, _| false).unwrap()
    }

    #[test]
    fn an_entry_is_valid_on_both_paths_and_each_corruption_has_one_class_on_both() {
        let scope = ScopeId::default();
        let (clock, dependencies, past) = chain();

        // The control: a heading whose text is held.
        let mut kernel = ComponentKernelMetadata::default();
        let (heading_id, text) = heading(&mut kernel, scope);
        let held = texts_of(&[text]);
        full(&kernel, scope, &held, &clock, &dependencies).expect("the full validation admits it");
        kernel
            .validate_component_entry(heading_id, scope, &|id| held.contains_key(&id), &past)
            .expect("the incremental validation admits it");
        assert_eq!(kernel.lifecycle_counts(), Some((1, 0)));

        let same_class = |name: &str,
                          kernel: &ComponentKernelMetadata,
                          held: &BTreeMap<TextId, crate::TextEntry>,
                          scope: ScopeId,
                          expected: ComponentKernelError| {
            let expected = CollabError::ComponentKernel(expected);
            assert_eq!(
                full(kernel, scope, held, &clock, &dependencies).unwrap_err(),
                expected,
                "{name}: the full validation"
            );
            assert_eq!(
                kernel
                    .validate_component_entry(
                        heading_id,
                        scope,
                        &|id| held.contains_key(&id),
                        &past
                    )
                    .unwrap_err(),
                expected,
                "{name}: the incremental validation"
            );
        };

        // The owned text of the component is not in the store.
        same_class(
            "owned text missing",
            &kernel,
            &BTreeMap::new(),
            scope,
            ComponentKernelError::OwnershipConflict,
        );

        // The envelope names another scope than the document's.
        let mut other_scope = ComponentKernelMetadata::default();
        let (other_id, other_text) = heading(&mut other_scope, ScopeId::from_bytes([9; 16]));
        assert_eq!(
            other_id, heading_id,
            "the identity is derived from the operation"
        );
        same_class(
            "scope of the envelope",
            &other_scope,
            &texts_of(&[other_text]),
            scope,
            ComponentKernelError::InvalidEnvelope,
        );

        // A register whose candidates are comparable (the second follows the first).
        let mut comparable = kernel.clone();
        comparable
            .generic
            .get_mut(&heading_id)
            .map(|entry| {
                std::sync::Arc::make_mut(entry).fields.insert(
                    "level".into(),
                    GenericFieldState::Value(register(vec![
                        (op(2, 1, 0), MarkValue::Set(CanonicalValue::Int(2))),
                        (op(3, 1, 0), MarkValue::Set(CanonicalValue::Int(3))),
                    ])),
                );
            })
            .unwrap();
        same_class(
            "comparable register candidates",
            &comparable,
            &held,
            scope,
            ComponentKernelError::InvalidEnvelope,
        );

        // A candidate that is concurrent with the creation of the component (O1).
        let mut before_creation = kernel.clone();
        before_creation
            .generic
            .get_mut(&heading_id)
            .map(|entry| {
                std::sync::Arc::make_mut(entry).fields.insert(
                    "level".into(),
                    GenericFieldState::Value(register(vec![(
                        op(4, 1, 0),
                        MarkValue::Set(CanonicalValue::Int(2)),
                    )])),
                );
            })
            .unwrap();
        let mut clock_with_stranger = clock.clone();
        clock_with_stranger.insert((actor(4), 1), change_id(4));
        let mut dependencies_with_stranger = dependencies.clone();
        dependencies_with_stranger.insert(change_id(4), BTreeSet::new());
        let expected = CollabError::ComponentKernel(ComponentKernelError::InvalidEnvelope);
        assert_eq!(
            full(
                &before_creation,
                scope,
                &held,
                &clock_with_stranger,
                &dependencies_with_stranger
            )
            .unwrap_err(),
            expected,
            "a candidate concurrent with the creation: the full validation"
        );
        assert_eq!(
            before_creation
                .validate_component_entry(heading_id, scope, &|id| held.contains_key(&id), &past)
                .unwrap_err(),
            expected,
            "a candidate concurrent with the creation: the incremental validation"
        );

        // A reference to a component that the store does not hold.
        let mut dangling = ComponentKernelMetadata::default();
        let view = dangling
            .create_generic(
                &ComponentCreate {
                    definition: pinned("core.dataset"),
                    initial_fields: BTreeMap::from([(
                        "columns".to_owned(),
                        CanonicalValue::Array(vec![]),
                    )]),
                    references: BTreeMap::new(),
                },
                op(1, 1, 0),
                scope,
                &NoCausalContext,
            )
            .unwrap()
            .component_id;
        let table = dangling
            .create_generic(
                &ComponentCreate {
                    definition: pinned("core.table-view"),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::from([(
                        "source".to_owned(),
                        ComponentReference {
                            target_scope: scope,
                            target_component: view,
                        },
                    )]),
                },
                op(1, 1, 1),
                scope,
                &NoCausalContext,
            )
            .unwrap()
            .component_id;
        dangling
            .generic
            .get_mut(&table)
            .map(|entry| {
                std::sync::Arc::make_mut(entry)
                    .references
                    .get_mut("source")
                    .unwrap()
                    .target_component = ComponentId::from_bytes([0x7e; 16]);
            })
            .unwrap();
        let expected =
            CollabError::ComponentKernel(ComponentKernelError::InvalidComponentReference);
        assert_eq!(
            full(&dangling, scope, &BTreeMap::new(), &clock, &dependencies).unwrap_err(),
            expected,
            "a dangling reference: the full validation"
        );
        assert_eq!(
            dangling
                .validate_component_entry(table, scope, &|_| true, &past)
                .unwrap_err(),
            expected,
            "a dangling reference: the incremental validation"
        );
    }
}
