//! Canonical document scope-policy types and authoring privilege flags (ADR-0027).
//!
//! Operation 132 (`Operation::ScopePolicySet`) attaches a [`ScopePolicyV1`] at scope
//! genesis. Concurrent genesis operations from distinct actors are retained in ascending
//! [`OperationId`] order inside [`ScopePolicyState`], and the entry with the smallest
//! [`OperationId`] is the deterministic effective policy.

use core::fmt;
use core::str::FromStr;
use std::collections::{BTreeMap, BTreeSet};

use crate::inline_catalog::InlineMask;
use crate::mark_catalog::MarkMask;
use crate::{CanonicalValue, CollabError, DefinitionKey, OperationId, Result};

/// Component authoring action guarded by [`ProtectedDefinitionRule`] (ADR-0027 / SPEC-013).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProtectedAction {
    Create,
    Attach,
    Move,
    Detach,
    Tombstone,
    Restore,
    SetField,
}

impl ProtectedAction {
    /// All seven closed protected actions in canonical declaration order.
    pub const ALL: [Self; 7] = [
        Self::Create,
        Self::Attach,
        Self::Move,
        Self::Detach,
        Self::Tombstone,
        Self::Restore,
        Self::SetField,
    ];

    /// Canonical wire string for this action.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Attach => "attach",
            Self::Move => "move",
            Self::Detach => "detach",
            Self::Tombstone => "tombstone",
            Self::Restore => "restore",
            Self::SetField => "set_field",
        }
    }

    /// Parses a canonical wire string into a [`ProtectedAction`], returning `None` if unknown.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        parse_protected_action(value)
    }
}

fn parse_protected_action(value: &str) -> Option<ProtectedAction> {
    match value {
        "create" => Some(ProtectedAction::Create),
        "attach" => Some(ProtectedAction::Attach),
        "move" => Some(ProtectedAction::Move),
        "detach" => Some(ProtectedAction::Detach),
        "tombstone" => Some(ProtectedAction::Tombstone),
        "restore" => Some(ProtectedAction::Restore),
        "set_field" => Some(ProtectedAction::SetField),
        _ => None,
    }
}

impl fmt::Display for ProtectedAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProtectedAction {
    type Err = CollabError;

    fn from_str(value: &str) -> Result<Self> {
        parse_protected_action(value)
            .ok_or_else(|| CollabError::Structural(format!("unknown protected action: {value}")))
    }
}

/// One permitted leading-area entry inside [`ScopeRootLeading`] (ADR-0027 Addition B).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeRootLeadingEntry {
    pub definition: DefinitionKey,
    pub field_equals: BTreeMap<String, CanonicalValue>,
    pub empty_texts: BTreeSet<String>,
}

/// Leading-prefix rules for `PlacementTarget::ScopeRoot` (ADR-0027 Addition B).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeRootLeading {
    pub entries: Vec<ScopeRootLeadingEntry>,
    pub max: u64,
}

/// Scope-root placement admission rules (ADR-0027).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopeRootPolicy {
    pub allowed_definitions: Vec<DefinitionKey>,
    pub allowed_capabilities: Vec<String>,
    pub max: Option<u64>,
    pub leading: Option<ScopeRootLeading>,
}

/// Structural-privilege protection rule for one component definition (ADR-0027 Tier 3).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProtectedDefinitionRule {
    pub definition: DefinitionKey,
    pub protected_actions: BTreeSet<ProtectedAction>,
    pub protected_fields: BTreeSet<String>,
}

impl ProtectedDefinitionRule {
    /// Whether `action` is explicitly listed in `protected_actions`.
    pub fn protects_action(&self, action: ProtectedAction) -> bool {
        self.protected_actions.contains(&action)
    }

    /// Whether writing `field` via `CreateComponent` (`initial_fields`) or `SetField` requires
    /// structural authoring privileges.
    ///
    /// When `protected_fields` is non-empty, only the listed fields are protected; when
    /// `protected_fields` is empty, all fields are protected iff `ProtectedAction::SetField`
    /// is listed in `protected_actions`.
    pub fn protects_field(&self, field: &str) -> bool {
        if !self.protected_fields.is_empty() {
            self.protected_fields.contains(field)
        } else {
            self.protected_actions.contains(&ProtectedAction::SetField)
        }
    }
}

/// Document-scoped mark/inline allowlist override for an owned RText field (ADR-0027).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPolicyOverride {
    pub definition: DefinitionKey,
    pub field: String,
    pub allowed_marks: Option<BTreeSet<String>>,
    pub allowed_inlines: Option<BTreeSet<String>>,
}

impl TextPolicyOverride {
    /// Converts `allowed_marks` into a validated [`MarkMask`], returning `Ok(None)` when unset.
    pub fn allowed_marks_mask(&self) -> Result<Option<MarkMask>> {
        self.allowed_marks
            .as_ref()
            .map(MarkMask::from_mark_keys)
            .transpose()
    }

    /// Converts `allowed_inlines` into a validated [`InlineMask`], returning `Ok(None)` when unset.
    pub fn allowed_inlines_mask(&self) -> Result<Option<InlineMask>> {
        self.allowed_inlines
            .as_ref()
            .map(InlineMask::from_inline_kinds)
            .transpose()
    }
}

/// Document scope policy carried by operation 132 (`Operation::ScopePolicySet`, ADR-0027).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopePolicyV1 {
    pub scope_root: Option<ScopeRootPolicy>,
    pub protected_definitions: Vec<ProtectedDefinitionRule>,
    pub text_policy_overrides: Vec<TextPolicyOverride>,
}

/// Maximum entries in bounded lists and maps inside [`ScopePolicyV1`] (ADR-0027 SP1).
pub const MAX_SCOPE_POLICY_LIST_ENTRIES: usize = 64;
/// Maximum allowed value for `scope_root.max` and `scope_root.leading.max` (ADR-0027 SP1).
pub const MAX_SCOPE_POLICY_MAX_CHILDREN: u64 = 65_536;

fn is_valid_type_or_capability_id(value: &str) -> bool {
    if value.is_empty() || value.len() > 128 || !value.is_ascii() {
        return false;
    }
    let mut segment_count = 0usize;
    for segment in value.split('.') {
        let mut bytes = segment.bytes();
        let Some(first) = bytes.next() else {
            return false;
        };
        if !first.is_ascii_lowercase() {
            return false;
        }
        if !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return false;
        }
        segment_count += 1;
    }
    segment_count >= 2
}

fn is_valid_field_name(value: &str) -> bool {
    if value.is_empty() || value.len() > 64 || !value.is_ascii() {
        return false;
    }
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn validate_identifier_bytes(value: &str, label: &'static str) -> Result<()> {
    if !is_valid_type_or_capability_id(value) {
        return Err(CollabError::Structural(format!(
            "{label} is outside the identifier grammar"
        )));
    }
    Ok(())
}

fn validate_field_name(value: &str) -> Result<()> {
    if !is_valid_field_name(value) {
        return Err(CollabError::Structural(
            "field-name is outside the identifier grammar".into(),
        ));
    }
    Ok(())
}

fn validate_definition_key(key: &DefinitionKey) -> Result<()> {
    validate_identifier_bytes(&key.type_id, "type-id")?;
    if key.schema_version == 0 {
        return Err(CollabError::Structural(
            "component-schema-version must be at least 1".into(),
        ));
    }
    Ok(())
}

impl ScopePolicyV1 {
    /// Whether this policy declares no scope-root rules, protected definitions, or text overrides.
    pub fn is_empty(&self) -> bool {
        self.scope_root.is_none()
            && self.protected_definitions.is_empty()
            && self.text_policy_overrides.is_empty()
    }

    /// Validates all structural, identifier, catalog, bound, and uniqueness invariants of this
    /// policy per ADR-0027 SP1.
    pub fn validate(&self) -> Result<()> {
        if self.is_empty() {
            return Err(CollabError::Structural(
                "scope-policy-v1 must declare at least one rule".into(),
            ));
        }
        if let Some(scope_root) = &self.scope_root {
            if scope_root.allowed_definitions.len() > MAX_SCOPE_POLICY_LIST_ENTRIES {
                return Err(CollabError::Structural(
                    "scope_root.allowed_definitions exceeds 64 entries".into(),
                ));
            }
            let mut seen_defs = BTreeSet::new();
            for def in &scope_root.allowed_definitions {
                validate_definition_key(def)?;
                if !seen_defs.insert(def) {
                    return Err(CollabError::Structural(
                        "duplicate definition in scope_root.allowed_definitions".into(),
                    ));
                }
            }
            if scope_root.allowed_capabilities.len() > MAX_SCOPE_POLICY_LIST_ENTRIES {
                return Err(CollabError::Structural(
                    "scope_root.allowed_capabilities exceeds 64 entries".into(),
                ));
            }
            let mut seen_caps = BTreeSet::new();
            for cap in &scope_root.allowed_capabilities {
                validate_identifier_bytes(cap, "capability-id")?;
                if !seen_caps.insert(cap.as_str()) {
                    return Err(CollabError::Structural(
                        "duplicate capability in scope_root.allowed_capabilities".into(),
                    ));
                }
            }
            if let Some(max) = scope_root.max {
                if max > MAX_SCOPE_POLICY_MAX_CHILDREN {
                    return Err(CollabError::Structural(
                        "scope_root.max exceeds 65536".into(),
                    ));
                }
            }
            if let Some(leading) = &scope_root.leading {
                if leading.entries.is_empty()
                    || leading.entries.len() > MAX_SCOPE_POLICY_LIST_ENTRIES
                {
                    return Err(CollabError::Structural(
                        "scope_root.leading.entries must have 1 to 64 entries".into(),
                    ));
                }
                if leading.max == 0 || leading.max > MAX_SCOPE_POLICY_MAX_CHILDREN {
                    return Err(CollabError::Structural(
                        "scope_root.leading.max must be in 1..=65536".into(),
                    ));
                }
                for (index, entry) in leading.entries.iter().enumerate() {
                    validate_definition_key(&entry.definition)?;
                    if entry.field_equals.len() > MAX_SCOPE_POLICY_LIST_ENTRIES {
                        return Err(CollabError::Structural(
                            "scope_root.leading entry field_equals exceeds 64 entries".into(),
                        ));
                    }
                    if entry.empty_texts.len() > MAX_SCOPE_POLICY_LIST_ENTRIES {
                        return Err(CollabError::Structural(
                            "scope_root.leading entry empty_texts exceeds 64 entries".into(),
                        ));
                    }
                    for field in entry.field_equals.keys() {
                        validate_field_name(field)?;
                    }
                    for field in &entry.empty_texts {
                        validate_field_name(field)?;
                        if entry.field_equals.contains_key(field) {
                            return Err(CollabError::Structural(
                                "scope_root.leading entry field cannot appear in both field_equals and empty_texts"
                                    .into(),
                            ));
                        }
                    }
                    if leading.entries[..index].iter().any(|prev| prev == entry) {
                        return Err(CollabError::Structural(
                            "duplicate entry in scope_root.leading.entries".into(),
                        ));
                    }
                }
            }
        }

        if self.protected_definitions.len() > MAX_SCOPE_POLICY_LIST_ENTRIES {
            return Err(CollabError::Structural(
                "protected_definitions exceeds 64 entries".into(),
            ));
        }
        let mut seen_protected = BTreeSet::new();
        for rule in &self.protected_definitions {
            validate_definition_key(&rule.definition)?;
            if !seen_protected.insert(&rule.definition) {
                return Err(CollabError::Structural(
                    "duplicate definition in protected_definitions".into(),
                ));
            }
            if rule.protected_actions.is_empty() && rule.protected_fields.is_empty() {
                return Err(CollabError::Structural(
                    "protected definition rule must declare at least one action or field".into(),
                ));
            }
            if rule.protected_fields.len() > MAX_SCOPE_POLICY_LIST_ENTRIES {
                return Err(CollabError::Structural(
                    "protected_fields exceeds 64 entries".into(),
                ));
            }
            for field in &rule.protected_fields {
                validate_field_name(field)?;
            }
        }

        if self.text_policy_overrides.len() > MAX_SCOPE_POLICY_LIST_ENTRIES {
            return Err(CollabError::Structural(
                "text_policy_overrides exceeds 64 entries".into(),
            ));
        }
        let mut seen_overrides = BTreeSet::new();
        for override_rule in &self.text_policy_overrides {
            validate_definition_key(&override_rule.definition)?;
            validate_field_name(&override_rule.field)?;
            if !seen_overrides.insert((&override_rule.definition, override_rule.field.as_str())) {
                return Err(CollabError::Structural(
                    "duplicate target in text_policy_overrides".into(),
                ));
            }
            if override_rule.allowed_marks.is_none() && override_rule.allowed_inlines.is_none() {
                return Err(CollabError::Structural(
                    "text policy override must specify allowed_marks or allowed_inlines".into(),
                ));
            }
            if let Some(marks) = &override_rule.allowed_marks {
                MarkMask::from_mark_keys(marks).map_err(|_| {
                    CollabError::Structural("invalid mark key in text_policy_overrides".into())
                })?;
            }
            if let Some(inlines) = &override_rule.allowed_inlines {
                InlineMask::from_inline_kinds(inlines).map_err(|_| {
                    CollabError::Structural("invalid inline kind in text_policy_overrides".into())
                })?;
            }
        }

        Ok(())
    }

    /// Validates this policy and sorts all order-independent lists into deterministic canonical
    /// order.
    pub fn normalize(&mut self) -> Result<()> {
        self.validate()?;
        if let Some(scope_root) = &mut self.scope_root {
            scope_root.allowed_definitions.sort();
            scope_root.allowed_capabilities.sort();
        }
        self.protected_definitions
            .sort_by(|left, right| left.definition.cmp(&right.definition));
        self.text_policy_overrides.sort_by(|left, right| {
            (&left.definition, &left.field).cmp(&(&right.definition, &right.field))
        });
        Ok(())
    }

    /// Consuming counterpart to [`Self::normalize`].
    pub fn normalized(mut self) -> Result<Self> {
        self.normalize()?;
        Ok(self)
    }

    /// Whether all order-independent lists are strictly ascending in canonical order.
    pub fn is_canonical_order(&self) -> bool {
        let root_ok = self.scope_root.as_ref().is_none_or(|root| {
            root.allowed_definitions.windows(2).all(|w| w[0] < w[1])
                && root.allowed_capabilities.windows(2).all(|w| w[0] < w[1])
        });
        let protected_ok = self
            .protected_definitions
            .windows(2)
            .all(|w| w[0].definition < w[1].definition);
        let overrides_ok = self
            .text_policy_overrides
            .windows(2)
            .all(|w| (&w[0].definition, &w[0].field) < (&w[1].definition, &w[1].field));
        root_ok && protected_ok && overrides_ok
    }

    /// Returns the protected-definition rule for `definition`, if any.
    pub fn protected_rule_for(
        &self,
        definition: &DefinitionKey,
    ) -> Option<&ProtectedDefinitionRule> {
        self.protected_definitions
            .iter()
            .find(|rule| &rule.definition == definition)
    }

    /// Whether `action` on `definition` requires structural authoring privilege.
    pub fn is_action_protected(&self, definition: &DefinitionKey, action: ProtectedAction) -> bool {
        self.protected_rule_for(definition)
            .is_some_and(|rule| rule.protects_action(action))
    }

    /// Whether writing `field` on `definition` (via `CreateComponent` `initial_fields` or
    /// `SetField`) requires structural authoring privilege.
    pub fn is_field_protected(&self, definition: &DefinitionKey, field: &str) -> bool {
        self.protected_rule_for(definition)
            .is_some_and(|rule| rule.protects_field(field))
    }

    /// Returns the text-policy override for `(definition, field)`, if any.
    pub fn text_policy_override_for(
        &self,
        definition: &DefinitionKey,
        field: &str,
    ) -> Option<&TextPolicyOverride> {
        self.text_policy_overrides
            .iter()
            .find(|entry| &entry.definition == definition && entry.field == field)
    }
}

/// One admitted operation 132 entry inside [`ScopePolicyState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopePolicyEntry {
    pub operation_id: OperationId,
    pub policy: ScopePolicyV1,
}

/// Canonical scope-policy state stored in `canonical-state` (ADR-0027).
///
/// Entries are strictly ascending by `OperationId` (unique). When concurrent genesis
/// `ScopePolicySet` operations arrive from different actors, every entry is preserved
/// in canonical order and `entries.first()` (minimum `OperationId`) is the effective policy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopePolicyState {
    pub entries: Vec<ScopePolicyEntry>,
}

impl ScopePolicyState {
    /// Empty scope-policy state (no policy set).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a validated `ScopePolicyState` from entries that must be strictly ascending by
    /// `OperationId`, each carrying a valid [`ScopePolicyV1`].
    pub fn from_sorted_entries(entries: Vec<ScopePolicyEntry>) -> Result<Self> {
        if entries
            .windows(2)
            .any(|pair| pair[0].operation_id >= pair[1].operation_id)
        {
            return Err(CollabError::Structural(
                "scope policy entries must be strictly ascending by OperationId".into(),
            ));
        }
        for entry in &entries {
            entry.policy.validate()?;
        }
        Ok(Self { entries })
    }

    /// Returns the effective scope policy (the entry with the smallest `OperationId`), if set.
    pub fn effective(&self) -> Option<&ScopePolicyV1> {
        self.entries.first().map(|entry| &entry.policy)
    }

    /// Returns the effective entry with its introducing `OperationId`, if set.
    pub fn effective_entry(&self) -> Option<&ScopePolicyEntry> {
        self.entries.first()
    }

    /// Whether no scope policy has been recorded.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether more than one concurrent genesis `ScopePolicySet` entry is recorded.
    pub fn has_conflict(&self) -> bool {
        self.entries.len() > 1
    }

    /// Inserts an admitted operation 132 entry in ascending `OperationId` order.
    ///
    /// Returns `Ok(false)` on idempotent redelivery of the identical `(operation_id, policy)`,
    /// `Ok(true)` when newly inserted, and `Err(CollabError::Structural)` on conflicting payloads
    /// for the same `OperationId` or invalid policy contents.
    pub fn insert(&mut self, operation_id: OperationId, policy: ScopePolicyV1) -> Result<bool> {
        policy.validate()?;
        match self
            .entries
            .binary_search_by(|entry| entry.operation_id.cmp(&operation_id))
        {
            Ok(index) => {
                if self.entries[index].policy == policy {
                    Ok(false)
                } else {
                    Err(CollabError::Structural(
                        "scope policy operation identity has conflicting values".into(),
                    ))
                }
            }
            Err(index) => {
                self.entries.insert(
                    index,
                    ScopePolicyEntry {
                        operation_id,
                        policy,
                    },
                );
                Ok(true)
            }
        }
    }
}

/// Authoring privileges evaluated for Tier 3 protected operations (ADR-0027 / SPEC-013).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AuthoringPrivileges {
    pub structural: bool,
}

impl AuthoringPrivileges {
    /// Ordinary authoring privileges (`structural: false`).
    pub const fn standard() -> Self {
        Self { structural: false }
    }

    /// Elevated structural authoring privileges (`structural: true`).
    pub const fn structural() -> Self {
        Self { structural: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ActorId;

    fn def(type_id: &str, schema_version: u32) -> DefinitionKey {
        DefinitionKey::new(type_id, schema_version)
    }

    fn op(actor: u8, seq: u64, index: u32) -> OperationId {
        OperationId::new(ActorId::from_bytes([actor; 16]), seq, index).unwrap()
    }

    fn sample_irrumpe_policy() -> ScopePolicyV1 {
        ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![def("com.irrumpe.section", 1)],
                allowed_capabilities: vec![],
                max: None,
                leading: Some(ScopeRootLeading {
                    entries: vec![
                        ScopeRootLeadingEntry {
                            definition: def("core.heading", 1),
                            field_equals: BTreeMap::from([(
                                "level".to_string(),
                                CanonicalValue::Int(1),
                            )]),
                            empty_texts: BTreeSet::new(),
                        },
                        ScopeRootLeadingEntry {
                            definition: def("core.paragraph", 1),
                            field_equals: BTreeMap::new(),
                            empty_texts: BTreeSet::from(["text".to_string()]),
                        },
                    ],
                    max: 16,
                }),
            }),
            protected_definitions: vec![ProtectedDefinitionRule {
                definition: def("com.irrumpe.section", 1),
                protected_actions: BTreeSet::from([
                    ProtectedAction::Create,
                    ProtectedAction::Attach,
                    ProtectedAction::Move,
                    ProtectedAction::Detach,
                    ProtectedAction::Tombstone,
                    ProtectedAction::Restore,
                ]),
                protected_fields: BTreeSet::from(["section_key".to_string()]),
            }],
            text_policy_overrides: vec![TextPolicyOverride {
                definition: def("core.heading", 1),
                field: "text".to_string(),
                allowed_marks: Some(BTreeSet::from([
                    "core.bold".to_string(),
                    "core.italic".to_string(),
                ])),
                allowed_inlines: Some(BTreeSet::new()),
            }],
        }
    }

    #[test]
    fn protected_action_round_trips_canonical_strings() {
        let expected = [
            (ProtectedAction::Create, "create"),
            (ProtectedAction::Attach, "attach"),
            (ProtectedAction::Move, "move"),
            (ProtectedAction::Detach, "detach"),
            (ProtectedAction::Tombstone, "tombstone"),
            (ProtectedAction::Restore, "restore"),
            (ProtectedAction::SetField, "set_field"),
        ];
        assert_eq!(ProtectedAction::ALL.len(), expected.len());
        for (action, text) in expected {
            assert_eq!(action.as_str(), text);
            assert_eq!(action.to_string(), text);
            assert_eq!(ProtectedAction::from_str(text), Some(action));
            assert_eq!(text.parse::<ProtectedAction>(), Ok(action));
        }
        for unknown in ["", "CREATE", "set-field", "delete", "rename"] {
            assert_eq!(ProtectedAction::from_str(unknown), None);
            assert!(unknown.parse::<ProtectedAction>().is_err());
        }
    }

    #[test]
    fn protected_definition_rule_field_scoping() {
        let all_fields = ProtectedDefinitionRule {
            definition: def("com.example.card", 1),
            protected_actions: BTreeSet::from([ProtectedAction::SetField]),
            protected_fields: BTreeSet::new(),
        };
        assert!(all_fields.protects_action(ProtectedAction::SetField));
        assert!(all_fields.protects_field("anything"));

        let scoped_with_action = ProtectedDefinitionRule {
            definition: def("com.example.card", 1),
            protected_actions: BTreeSet::from([ProtectedAction::SetField]),
            protected_fields: BTreeSet::from(["key".to_string()]),
        };
        assert!(scoped_with_action.protects_field("key"));
        assert!(!scoped_with_action.protects_field("other"));

        let scoped_with_move = ProtectedDefinitionRule {
            definition: def("com.example.card", 1),
            protected_actions: BTreeSet::from([ProtectedAction::Move]),
            protected_fields: BTreeSet::from(["key".to_string()]),
        };
        assert!(scoped_with_move.protects_action(ProtectedAction::Move));
        assert!(scoped_with_move.protects_field("key"));
        assert!(!scoped_with_move.protects_field("other"));

        let no_fields = ProtectedDefinitionRule {
            definition: def("com.example.card", 1),
            protected_actions: BTreeSet::from([ProtectedAction::Detach]),
            protected_fields: BTreeSet::new(),
        };
        assert!(no_fields.protects_action(ProtectedAction::Detach));
        assert!(!no_fields.protects_field("key"));
    }

    #[test]
    fn scope_policy_validates_normalizes_and_queries_cleanly() {
        let empty = ScopePolicyV1::default();
        assert!(empty.is_empty());
        assert!(matches!(empty.validate(), Err(CollabError::Structural(_))));
        assert!(empty.is_canonical_order());

        let policy = sample_irrumpe_policy();
        assert!(!policy.is_empty());
        assert!(policy.validate().is_ok());
        assert!(policy.is_canonical_order());
        assert!(policy.is_action_protected(&def("com.irrumpe.section", 1), ProtectedAction::Move));
        assert!(!policy.is_action_protected(&def("core.paragraph", 1), ProtectedAction::Move));
        assert!(policy.is_field_protected(&def("com.irrumpe.section", 1), "section_key"));
        assert!(!policy.is_field_protected(&def("com.irrumpe.section", 1), "title"));

        let ov = policy
            .text_policy_override_for(&def("core.heading", 1), "text")
            .unwrap();
        assert_eq!(
            ov.allowed_marks_mask().unwrap(),
            Some(MarkMask::from_mark_keys(["core.bold", "core.italic"]).unwrap())
        );
        assert_eq!(ov.allowed_inlines_mask().unwrap(), Some(InlineMask::NONE));

        let mut unsorted = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![def("core.paragraph", 1), def("com.irrumpe.section", 1)],
                allowed_capabilities: vec!["z.cap".into(), "a.cap".into()],
                max: Some(100),
                leading: None,
            }),
            protected_definitions: vec![
                ProtectedDefinitionRule {
                    definition: def("core.heading", 1),
                    protected_actions: BTreeSet::from([ProtectedAction::Detach]),
                    protected_fields: BTreeSet::new(),
                },
                ProtectedDefinitionRule {
                    definition: def("com.irrumpe.section", 1),
                    protected_actions: BTreeSet::from([ProtectedAction::Move]),
                    protected_fields: BTreeSet::new(),
                },
            ],
            text_policy_overrides: vec![
                TextPolicyOverride {
                    definition: def("core.paragraph", 1),
                    field: "text".into(),
                    allowed_marks: Some(BTreeSet::from(["core.bold".into()])),
                    allowed_inlines: None,
                },
                TextPolicyOverride {
                    definition: def("core.heading", 1),
                    field: "text".into(),
                    allowed_marks: None,
                    allowed_inlines: Some(BTreeSet::from(["core.mention".into()])),
                },
            ],
        };
        assert!(!unsorted.is_canonical_order());
        unsorted.normalize().unwrap();
        assert!(unsorted.is_canonical_order());
        assert_eq!(
            unsorted.scope_root.as_ref().unwrap().allowed_definitions,
            vec![def("com.irrumpe.section", 1), def("core.paragraph", 1)]
        );
        assert_eq!(
            unsorted.scope_root.as_ref().unwrap().allowed_capabilities,
            vec!["a.cap".to_string(), "z.cap".to_string()]
        );
        assert_eq!(
            unsorted.protected_definitions[0].definition,
            def("com.irrumpe.section", 1)
        );
        assert_eq!(
            unsorted.text_policy_overrides[0].definition,
            def("core.heading", 1)
        );
    }

    #[test]
    fn scope_policy_validation_rejects_malformed_inputs() {
        // Zero schema_version
        let mut p = sample_irrumpe_policy();
        p.scope_root.as_mut().unwrap().allowed_definitions = vec![def("core.paragraph", 0)];
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        // Duplicate allowed_definitions
        let mut p = sample_irrumpe_policy();
        p.scope_root.as_mut().unwrap().allowed_definitions =
            vec![def("core.paragraph", 1), def("core.paragraph", 1)];
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        // Duplicate allowed_capabilities
        let mut p = sample_irrumpe_policy();
        p.scope_root.as_mut().unwrap().allowed_capabilities =
            vec!["core.flow-block".into(), "core.flow-block".into()];
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        // Empty leading entries or max == 0
        let mut p = sample_irrumpe_policy();
        p.scope_root.as_mut().unwrap().leading = Some(ScopeRootLeading {
            entries: vec![],
            max: 1,
        });
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        let mut p = sample_irrumpe_policy();
        p.scope_root.as_mut().unwrap().leading.as_mut().unwrap().max = 0;
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        // Overlapping field_equals and empty_texts
        let mut p = sample_irrumpe_policy();
        p.scope_root.as_mut().unwrap().leading = Some(ScopeRootLeading {
            entries: vec![ScopeRootLeadingEntry {
                definition: def("core.paragraph", 1),
                field_equals: BTreeMap::from([("text".into(), CanonicalValue::Null)]),
                empty_texts: BTreeSet::from(["text".into()]),
            }],
            max: 1,
        });
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        // Empty protected rule
        let mut p = ScopePolicyV1::default();
        p.protected_definitions.push(ProtectedDefinitionRule {
            definition: def("core.paragraph", 1),
            protected_actions: BTreeSet::new(),
            protected_fields: BTreeSet::new(),
        });
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        // Empty text override (both None)
        let mut p = ScopePolicyV1::default();
        p.text_policy_overrides.push(TextPolicyOverride {
            definition: def("core.paragraph", 1),
            field: "text".into(),
            allowed_marks: None,
            allowed_inlines: None,
        });
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        // Invalid mark key or suggestion key in override
        let mut p = ScopePolicyV1::default();
        p.text_policy_overrides.push(TextPolicyOverride {
            definition: def("core.paragraph", 1),
            field: "text".into(),
            allowed_marks: Some(BTreeSet::from([
                "core.suggestion:0123456789abcdef0123456789abcdef".into(),
            ])),
            allowed_inlines: None,
        });
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));

        // Invalid inline kind in override
        let mut p = ScopePolicyV1::default();
        p.text_policy_overrides.push(TextPolicyOverride {
            definition: def("core.paragraph", 1),
            field: "text".into(),
            allowed_marks: None,
            allowed_inlines: Some(BTreeSet::from(["core.bogus".into()])),
        });
        assert!(matches!(p.validate(), Err(CollabError::Structural(_))));
    }

    #[test]
    fn scope_policy_state_orders_by_operation_id_and_selects_min_effective() {
        let mut state = ScopePolicyState::new();
        assert!(state.is_empty());
        assert!(!state.has_conflict());
        assert_eq!(state.effective(), None);

        let p_low = sample_irrumpe_policy();
        let p_high = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![def("core.paragraph", 1)],
                allowed_capabilities: vec![],
                max: Some(10),
                leading: None,
            }),
            protected_definitions: vec![],
            text_policy_overrides: vec![],
        };

        // Insert higher OperationId first, then lower OperationId: min OperationId must win.
        assert_eq!(state.insert(op(2, 1, 0), p_high.clone()), Ok(true));
        assert!(!state.is_empty());
        assert!(!state.has_conflict());
        assert_eq!(state.effective(), Some(&p_high));

        assert_eq!(state.insert(op(1, 1, 0), p_low.clone()), Ok(true));
        assert!(state.has_conflict());
        assert_eq!(state.effective(), Some(&p_low));
        assert_eq!(state.effective_entry().unwrap().operation_id, op(1, 1, 0));

        // Idempotent redelivery is Ok(false); conflicting payload for same OperationId is Err.
        assert_eq!(state.insert(op(1, 1, 0), p_low.clone()), Ok(false));
        assert!(matches!(
            state.insert(op(1, 1, 0), p_high.clone()),
            Err(CollabError::Structural(_))
        ));

        // from_sorted_entries rejects unsorted or duplicate OperationIds.
        assert!(ScopePolicyState::from_sorted_entries(vec![
            ScopePolicyEntry {
                operation_id: op(2, 1, 0),
                policy: p_high.clone(),
            },
            ScopePolicyEntry {
                operation_id: op(1, 1, 0),
                policy: p_low.clone(),
            },
        ])
        .is_err());
        assert!(ScopePolicyState::from_sorted_entries(vec![
            ScopePolicyEntry {
                operation_id: op(1, 1, 0),
                policy: p_low.clone(),
            },
            ScopePolicyEntry {
                operation_id: op(1, 1, 0),
                policy: p_low,
            },
        ])
        .is_err());
    }

    #[test]
    fn authoring_privileges_defaults_to_non_structural() {
        assert!(!AuthoringPrivileges::default().structural);
        assert!(!AuthoringPrivileges::standard().structural);
        assert!(AuthoringPrivileges::structural().structural);
    }
}
