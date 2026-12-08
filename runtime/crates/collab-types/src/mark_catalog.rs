//! The mark key catalog and the value schemas of operation 34 (ADR-0024 decisions 2 and 3, rules M1
//! and M2; SPEC-005 sections 13 and 18).
//!
//! Admission of a mark is a property of the change alone: it reads the key and the value and nothing
//! of the receiving state, so every replica gives one verdict in every delivery order. Every failure
//! has one error class, `CollabError::InvalidRange`, the class that the empty-key check of operation
//! 34 and the snapshot text decoder use for an invalid mark field. The catalog is used by the change
//! admission of `collab-history`, the snapshot text decoder of `collab-text`, and the command
//! lowering of `collab-runtime`.

use crate::{CanonicalValue, CollabError, MarkValue, Result};

/// The longest mark key, in bytes (SPEC-005 section 18).
pub const MAX_MARK_KEY_BYTES: usize = 128;
/// The longest canonical CBOR encoding of the value of a Set, in bytes (SPEC-005 section 18).
pub const MAX_MARK_VALUE_BYTES: usize = 16 * 1024;

const SUGGESTION_PREFIX: &str = "core.suggestion:";
const SUGGESTION_FORMAT_PREFIX: &str = "core.suggestion-format:";
/// The number of lowercase hexadecimal digits after the prefix of a suggestion key.
const SUGGESTION_HEX_DIGITS: usize = 32;

const FLAG_KEYS: [&str; 9] = [
    "core.bold",
    "core.italic",
    "core.underline",
    "core.strikethrough",
    "core.code",
    "core.subscript",
    "core.superscript",
    "core.highlight",
    "core.kbd",
];
const LINK_KEY: &str = "core.link";
const LINK_URL_MAX_BYTES: usize = 2048;
const LINK_TARGET_MAX_BYTES: usize = 64;

/// The 14 active formatting mark keys of the closed catalog (ADR-0024 decision 3; ADR-0027).
/// Suggestion families are excluded because they are deferred and never admitted as allowed marks.
pub const ACTIVE_MARK_KEYS: [&str; 14] = [
    "core.bold",
    "core.italic",
    "core.underline",
    "core.strikethrough",
    "core.code",
    "core.subscript",
    "core.superscript",
    "core.highlight",
    "core.kbd",
    "core.color",
    "core.background-color",
    "core.font-size",
    "core.font-family",
    "core.link",
];

/// Zero-allocation bitmask over the 14 active formatting mark keys ([`ACTIVE_MARK_KEYS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MarkMask(u16);

impl MarkMask {
    /// Empty mask permitting no formatting marks.
    pub const NONE: Self = Self(0);
    /// Full mask permitting all 14 active formatting mark keys.
    pub const ALL: Self = Self((1u16 << 14) - 1);

    /// Returns the raw bit representation (only the low 14 bits are ever set).
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Constructs a mask from raw bits, returning `None` if any bit above bit 13 is set.
    pub const fn from_bits(bits: u16) -> Option<Self> {
        if (bits & !Self::ALL.0) == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    /// Whether no formatting marks are permitted.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether all 14 active formatting marks are permitted.
    pub const fn is_all(self) -> bool {
        self.0 == Self::ALL.0
    }

    /// Number of permitted formatting mark keys.
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Bitwise intersection of two mark masks.
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Bitwise union of two mark masks.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether every mark permitted by `self` is also permitted by `other`.
    pub const fn is_subset_of(self, other: Self) -> bool {
        (self.0 & !other.0) == 0
    }

    /// Returns the bit for an active formatting mark key, or `None` for unknown or suggestion keys.
    pub fn bit_for_mark_key(key: &str) -> Option<u16> {
        match key {
            "core.bold" => Some(1 << 0),
            "core.italic" => Some(1 << 1),
            "core.underline" => Some(1 << 2),
            "core.strikethrough" => Some(1 << 3),
            "core.code" => Some(1 << 4),
            "core.subscript" => Some(1 << 5),
            "core.superscript" => Some(1 << 6),
            "core.highlight" => Some(1 << 7),
            "core.kbd" => Some(1 << 8),
            "core.color" => Some(1 << 9),
            "core.background-color" => Some(1 << 10),
            "core.font-size" => Some(1 << 11),
            "core.font-family" => Some(1 << 12),
            "core.link" => Some(1 << 13),
            _ => None,
        }
    }

    /// Builds a mask from active formatting mark keys, rejecting unknown keys, suggestion keys,
    /// and duplicate keys with `CollabError::InvalidRange`.
    pub fn from_mark_keys<I, S>(keys: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut bits = 0u16;
        for key in keys {
            let bit = Self::bit_for_mark_key(key.as_ref()).ok_or_else(invalid_mark)?;
            if (bits & bit) != 0 {
                return Err(invalid_mark());
            }
            bits |= bit;
        }
        Ok(Self(bits))
    }

    /// Whether `key` is an active formatting mark key permitted by this mask.
    pub fn contains_mark_key(self, key: &str) -> bool {
        Self::bit_for_mark_key(key).is_some_and(|bit| (self.0 & bit) != 0)
    }

    /// Returns the permitted mark keys in canonical catalog order (`ACTIVE_MARK_KEYS`).
    pub fn mark_keys(self) -> Vec<&'static str> {
        ACTIVE_MARK_KEYS
            .iter()
            .copied()
            .filter(|key| self.contains_mark_key(key))
            .collect()
    }
}

/// The class of a catalog key, which fixes the schema of its Set value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKeyClass {
    /// The value is CBOR `true`.
    Flag,
    /// The value is text of 1 to `max_bytes` bytes, every byte in 0x20 to 0x7E.
    AsciiText { max_bytes: usize },
    /// The value is a map with `url` (text, 1 to 2048 bytes) and optionally `target` (text, 1 to 64
    /// bytes), and no other key.
    Link,
    /// `core.suggestion:` and 32 lowercase hexadecimal digits (48 bytes in all).
    Suggestion,
    /// `core.suggestion-format:` and 32 lowercase hexadecimal digits (55 bytes in all).
    SuggestionFormat,
}

/// Classifies a mark key. `None` means that the key is outside the catalog.
pub fn mark_key_class(key: &str) -> Option<MarkKeyClass> {
    if key.len() > MAX_MARK_KEY_BYTES {
        return None;
    }
    if FLAG_KEYS.contains(&key) {
        return Some(MarkKeyClass::Flag);
    }
    match key {
        "core.color" | "core.background-color" => {
            return Some(MarkKeyClass::AsciiText { max_bytes: 64 })
        }
        "core.font-size" => return Some(MarkKeyClass::AsciiText { max_bytes: 32 }),
        "core.font-family" => return Some(MarkKeyClass::AsciiText { max_bytes: 256 }),
        LINK_KEY => return Some(MarkKeyClass::Link),
        _ => {}
    }
    if has_suggestion_suffix(key, SUGGESTION_PREFIX) {
        return Some(MarkKeyClass::Suggestion);
    }
    if has_suggestion_suffix(key, SUGGESTION_FORMAT_PREFIX) {
        return Some(MarkKeyClass::SuggestionFormat);
    }
    None
}

/// Whether `key` is `prefix` followed by exactly 32 lowercase hexadecimal digits.
fn has_suggestion_suffix(key: &str, prefix: &str) -> bool {
    key.strip_prefix(prefix).is_some_and(|digits| {
        digits.len() == SUGGESTION_HEX_DIGITS
            && digits
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn invalid_mark() -> CollabError {
    CollabError::InvalidRange
}

/// Validates the key and the value of one operation 34 (rules M1 and M2). A Clear is valid for every
/// key of the catalog. The two suggestion families are recognized by `mark_key_class` and refused
/// here: ADR-0024 decision 6 (suggestions) is deferred beyond the first release (owner decision
/// 2026-11-15).
pub fn validate_mark(key: &str, value: &MarkValue) -> Result<()> {
    let class = mark_key_class(key).ok_or_else(invalid_mark)?;
    if matches!(
        class,
        MarkKeyClass::Suggestion | MarkKeyClass::SuggestionFormat
    ) {
        return Err(invalid_mark());
    }
    let MarkValue::Set(value) = value else {
        return Ok(());
    };
    check_value_size(value)?;
    match class {
        MarkKeyClass::Flag => match value {
            CanonicalValue::Bool(true) => Ok(()),
            _ => Err(invalid_mark()),
        },
        MarkKeyClass::AsciiText { max_bytes } => match value {
            CanonicalValue::Text(text)
                if (1..=max_bytes).contains(&text.len())
                    && text.bytes().all(|byte| (0x20..=0x7E).contains(&byte)) =>
            {
                Ok(())
            }
            _ => Err(invalid_mark()),
        },
        MarkKeyClass::Link => validate_link(value),
        MarkKeyClass::Suggestion | MarkKeyClass::SuggestionFormat => Err(invalid_mark()),
    }
}

/// `{ url: text 1..=2048, ? target: text 1..=64 }`, with no other key and no repeated key.
fn validate_link(value: &CanonicalValue) -> Result<()> {
    let CanonicalValue::Map(entries) = value else {
        return Err(invalid_mark());
    };
    let mut url = false;
    let mut target = false;
    for (key, value) in entries {
        let (CanonicalValue::Text(key), CanonicalValue::Text(value)) = (key, value) else {
            return Err(invalid_mark());
        };
        let (seen, max_bytes) = match key.as_str() {
            "url" => (&mut url, LINK_URL_MAX_BYTES),
            "target" => (&mut target, LINK_TARGET_MAX_BYTES),
            _ => return Err(invalid_mark()),
        };
        if *seen || !(1..=max_bytes).contains(&value.len()) {
            return Err(invalid_mark());
        }
        *seen = true;
    }
    if url {
        Ok(())
    } else {
        Err(invalid_mark())
    }
}

/// The limit of rule M1: the canonical CBOR encoding of a Set value is at most 16 KiB.
fn check_value_size(value: &CanonicalValue) -> Result<()> {
    if value_encoded_size(value) > MAX_MARK_VALUE_BYTES {
        return Err(invalid_mark());
    }
    Ok(())
}

/// The exact number of bytes of the canonical CBOR encoding of `value` (shortest-form headers), by
/// the same rules as `collab_codec::encoded_size`, computed without building or encoding a tree.
fn value_encoded_size(value: &CanonicalValue) -> usize {
    match value {
        CanonicalValue::Null | CanonicalValue::Bool(_) => 1,
        CanonicalValue::Int(value) => {
            let magnitude = if *value >= 0 {
                u64::try_from(*value).unwrap_or(u64::MAX)
            } else {
                value
                    .checked_neg()
                    .and_then(|magnitude| magnitude.checked_sub(1))
                    .and_then(|magnitude| u64::try_from(magnitude).ok())
                    .unwrap_or(u64::MAX)
            };
            collab_codec::canonical_header_size(magnitude)
        }
        CanonicalValue::Bytes(bytes) => {
            collab_codec::canonical_header_size(bytes.len() as u64) + bytes.len()
        }
        CanonicalValue::Text(text) => {
            collab_codec::canonical_header_size(text.len() as u64) + text.len()
        }
        CanonicalValue::Array(items) => {
            collab_codec::canonical_header_size(items.len() as u64)
                + items.iter().map(value_encoded_size).sum::<usize>()
        }
        CanonicalValue::Map(items) => {
            collab_codec::canonical_header_size(items.len() as u64)
                + items
                    .iter()
                    .map(|(key, value)| value_encoded_size(key) + value_encoded_size(value))
                    .sum::<usize>()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CanonicalValue, CollabError, MarkValue};
    use collab_codec::{encode, CborValue};

    const FLAG_KEYS: [&str; 9] = [
        "core.bold",
        "core.italic",
        "core.underline",
        "core.strikethrough",
        "core.code",
        "core.subscript",
        "core.superscript",
        "core.highlight",
        "core.kbd",
    ];
    const ASCII_KEYS: [(&str, usize); 4] = [
        ("core.color", 64),
        ("core.background-color", 64),
        ("core.font-size", 32),
        ("core.font-family", 256),
    ];

    fn set(value: CanonicalValue) -> MarkValue {
        MarkValue::Set(value)
    }

    fn text(value: &str) -> CanonicalValue {
        CanonicalValue::Text(value.to_string())
    }

    fn link(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
        CanonicalValue::Map(entries.into_iter().map(|(k, v)| (text(k), v)).collect())
    }

    fn admitted(key: &str, value: MarkValue) {
        assert_eq!(
            validate_mark(key, &value),
            Ok(()),
            "{key} should admit {value:?}"
        );
    }

    fn refused(key: &str, value: MarkValue) {
        assert!(
            matches!(validate_mark(key, &value), Err(CollabError::InvalidRange)),
            "{key} should refuse {value:?} with InvalidRange, got {:?}",
            validate_mark(key, &value)
        );
    }

    fn suggestion_key(hex_digits: &str) -> String {
        format!("core.suggestion:{hex_digits}")
    }

    fn suggestion_format_key(hex_digits: &str) -> String {
        format!("core.suggestion-format:{hex_digits}")
    }

    const HEX32: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn every_flag_key_admits_true_and_refuses_everything_else() {
        for key in FLAG_KEYS {
            assert_eq!(mark_key_class(key), Some(MarkKeyClass::Flag), "{key}");
            admitted(key, set(CanonicalValue::Bool(true)));
            admitted(key, MarkValue::Clear);
            refused(key, set(CanonicalValue::Bool(false)));
            refused(key, set(CanonicalValue::Null));
            refused(key, set(CanonicalValue::Int(1)));
            refused(key, set(text("true")));
            refused(key, set(CanonicalValue::Bytes(vec![1])));
            refused(
                key,
                set(CanonicalValue::Array(vec![CanonicalValue::Bool(true)])),
            );
            refused(key, set(CanonicalValue::Map(Vec::new())));
        }
    }

    #[test]
    fn every_ascii_text_key_follows_its_own_byte_bound() {
        for (key, max) in ASCII_KEYS {
            assert_eq!(
                mark_key_class(key),
                Some(MarkKeyClass::AsciiText { max_bytes: max }),
                "{key}"
            );
            admitted(key, set(text("x")));
            admitted(key, set(text(&"a".repeat(max))));
            admitted(key, MarkValue::Clear);
            // Boundaries of the length.
            refused(key, set(text("")));
            refused(key, set(text(&"a".repeat(max + 1))));
            // Boundaries of the byte range 0x20 to 0x7E.
            admitted(key, set(text(" ~")));
            refused(key, set(text("a\u{7f}b")));
            refused(key, set(text("a\u{1f}b")));
            refused(key, set(text("\t")));
            refused(key, set(text("caf\u{e9}")));
            refused(key, set(text("\u{1f600}")));
            // Wrong types.
            refused(key, set(CanonicalValue::Bool(true)));
            refused(key, set(CanonicalValue::Int(7)));
            refused(key, set(CanonicalValue::Null));
            refused(key, set(CanonicalValue::Bytes(b"red".to_vec())));
            refused(key, set(link(vec![("url", text("https://a.test"))])));
        }
    }

    #[test]
    fn the_link_key_takes_a_url_and_an_optional_target_and_nothing_else() {
        assert_eq!(mark_key_class("core.link"), Some(MarkKeyClass::Link));
        admitted(
            "core.link",
            set(link(vec![("url", text("https://a.test"))])),
        );
        admitted(
            "core.link",
            set(link(vec![
                ("url", text("https://a.test")),
                ("target", text("_blank")),
            ])),
        );
        // The order of the entries is not a rule of the value.
        admitted(
            "core.link",
            set(link(vec![
                ("target", text("_blank")),
                ("url", text("https://a.test")),
            ])),
        );
        admitted("core.link", MarkValue::Clear);
        // A url is stored verbatim: it is not restricted to ASCII.
        admitted(
            "core.link",
            set(link(vec![("url", text("https://a.test/caf\u{e9}"))])),
        );
        // Missing url, target alone, an empty map.
        refused("core.link", set(link(vec![])));
        refused("core.link", set(link(vec![("target", text("_blank"))])));
        // Extra key.
        refused(
            "core.link",
            set(link(vec![
                ("url", text("https://a.test")),
                ("rel", text("nofollow")),
            ])),
        );
        // A repeated key is not a map of the grammar.
        refused(
            "core.link",
            set(link(vec![
                ("url", text("https://a.test")),
                ("url", text("https://b.test")),
            ])),
        );
        // A key that is not text.
        refused(
            "core.link",
            set(CanonicalValue::Map(vec![(
                CanonicalValue::Int(1),
                text("https://a.test"),
            )])),
        );
        // Bounds of url (1 to 2048 bytes) and target (1 to 64 bytes).
        refused("core.link", set(link(vec![("url", text(""))])));
        admitted(
            "core.link",
            set(link(vec![("url", text(&"u".repeat(2048)))])),
        );
        refused(
            "core.link",
            set(link(vec![("url", text(&"u".repeat(2049)))])),
        );
        refused(
            "core.link",
            set(link(vec![
                ("url", text("https://a.test")),
                ("target", text("")),
            ])),
        );
        admitted(
            "core.link",
            set(link(vec![
                ("url", text("https://a.test")),
                ("target", text(&"t".repeat(64))),
            ])),
        );
        refused(
            "core.link",
            set(link(vec![
                ("url", text("https://a.test")),
                ("target", text(&"t".repeat(65))),
            ])),
        );
        // Value types.
        refused(
            "core.link",
            set(link(vec![("url", CanonicalValue::Int(1))])),
        );
        refused(
            "core.link",
            set(link(vec![
                ("url", text("https://a.test")),
                ("target", CanonicalValue::Null),
            ])),
        );
        refused("core.link", set(text("https://a.test")));
        refused("core.link", set(CanonicalValue::Bool(true)));
        refused("core.link", set(CanonicalValue::Array(Vec::new())));
    }

    #[test]
    fn keys_outside_the_catalog_are_refused_even_with_a_valid_looking_value() {
        for key in [
            "",
            "bold",
            "b",
            "Bold",
            "core.Bold",
            "core.bold ",
            " core.bold",
            "core.x",
            "core.",
            "core",
            "core.bold.extra",
            "x.bold",
            "core.suggestion",
            "core.suggestion-format",
        ] {
            assert_eq!(mark_key_class(key), None, "{key:?} is outside the catalog");
            refused(key, set(CanonicalValue::Bool(true)));
            refused(key, MarkValue::Clear);
        }
        // The length of a key is a rule of its own: 128 bytes pass the length rule, 129 do not,
        // and neither is in the catalog.
        let long_128 = format!("core.{}", "a".repeat(123));
        assert_eq!(long_128.len(), MAX_MARK_KEY_BYTES);
        refused(&long_128, set(CanonicalValue::Bool(true)));
        let long_129 = format!("core.{}", "a".repeat(124));
        assert_eq!(long_129.len(), MAX_MARK_KEY_BYTES + 1);
        assert_eq!(mark_key_class(&long_129), None);
        refused(&long_129, set(CanonicalValue::Bool(true)));
        refused(&long_129, MarkValue::Clear);
    }

    #[test]
    fn both_suggestion_families_are_recognized_and_refused_while_suggestions_are_deferred() {
        let key = suggestion_key(HEX32);
        assert_eq!(key.len(), 48);
        assert_eq!(mark_key_class(&key), Some(MarkKeyClass::Suggestion));
        let format_key = suggestion_format_key(HEX32);
        assert_eq!(format_key.len(), 55);
        assert_eq!(
            mark_key_class(&format_key),
            Some(MarkKeyClass::SuggestionFormat)
        );
        for key in [&key, &format_key] {
            // Every value shape of the two families is refused in this run, Clear included.
            refused(key, set(CanonicalValue::Int(0)));
            refused(key, set(CanonicalValue::Int(1)));
            refused(
                key,
                set(CanonicalValue::Array(vec![
                    text("core.bold"),
                    CanonicalValue::Bool(true),
                ])),
            );
            refused(key, MarkValue::Clear);
        }
        // The grammar of the suffix: exactly 32 lowercase hexadecimal digits.
        for bad in [
            "0123456789ABCDEF0123456789ABCDEF",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789abcdef0123456789abcdeg",
            "",
        ] {
            assert_eq!(mark_key_class(&suggestion_key(bad)), None, "{bad:?}");
            assert_eq!(mark_key_class(&suggestion_format_key(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn the_limit_of_a_set_value_is_its_canonical_cbor_size() {
        // A text of n bytes encodes as a header of 1, 2, 3, or 5 bytes plus n bytes: 16 KiB of
        // canonical bytes is a text of 16,381 bytes (a 3-byte header).
        let at_limit = text(&"a".repeat(MAX_MARK_VALUE_BYTES - 3));
        assert_eq!(value_encoded_size(&at_limit), MAX_MARK_VALUE_BYTES);
        assert_eq!(check_value_size(&at_limit), Ok(()));
        let over_limit = text(&"a".repeat(MAX_MARK_VALUE_BYTES - 2));
        assert_eq!(value_encoded_size(&over_limit), MAX_MARK_VALUE_BYTES + 1);
        assert!(matches!(
            check_value_size(&over_limit),
            Err(CollabError::InvalidRange)
        ));
        // A nested value counts every header and every payload.
        let nested = CanonicalValue::Array(vec![
            CanonicalValue::Bytes(vec![0; 8000]),
            CanonicalValue::Bytes(vec![0; 8000]),
        ]);
        assert_eq!(value_encoded_size(&nested), 1 + 2 * (3 + 8000));
        assert_eq!(check_value_size(&nested), Ok(()));
        let nested_over = CanonicalValue::Array(vec![
            CanonicalValue::Bytes(vec![0; 8200]),
            CanonicalValue::Bytes(vec![0; 8200]),
        ]);
        assert!(value_encoded_size(&nested_over) > MAX_MARK_VALUE_BYTES);
        assert!(check_value_size(&nested_over).is_err());
        // The end-to-end case: a font-family value of 16 KiB plus one is refused (by the size
        // rule and by its own 256-byte bound), and a 256-byte value is admitted.
        refused(
            "core.font-family",
            set(text(&"a".repeat(MAX_MARK_VALUE_BYTES + 1))),
        );
        admitted("core.font-family", set(text(&"a".repeat(256))));
    }

    fn to_cbor(value: &CanonicalValue) -> CborValue {
        match value {
            CanonicalValue::Null => CborValue::Null,
            CanonicalValue::Bool(value) => CborValue::Bool(*value),
            CanonicalValue::Int(value) => CborValue::Int(*value),
            CanonicalValue::Bytes(bytes) => CborValue::Bytes(bytes.clone()),
            CanonicalValue::Text(text) => CborValue::Text(text.clone()),
            CanonicalValue::Array(items) => CborValue::Array(items.iter().map(to_cbor).collect()),
            CanonicalValue::Map(items) => CborValue::Map(
                items
                    .iter()
                    .map(|(key, value)| (to_cbor(key), to_cbor(value)))
                    .collect(),
            ),
        }
    }

    #[test]
    fn the_size_function_equals_the_canonical_encoder_on_every_shape() {
        let samples = vec![
            CanonicalValue::Null,
            CanonicalValue::Bool(true),
            CanonicalValue::Int(0),
            CanonicalValue::Int(23),
            CanonicalValue::Int(24),
            CanonicalValue::Int(255),
            CanonicalValue::Int(256),
            CanonicalValue::Int(65_535),
            CanonicalValue::Int(65_536),
            CanonicalValue::Int(4_294_967_295),
            CanonicalValue::Int(4_294_967_296),
            CanonicalValue::Int(-1),
            CanonicalValue::Int(-24),
            CanonicalValue::Int(-25),
            CanonicalValue::Int(-257),
            CanonicalValue::Int(-4_294_967_297),
            CanonicalValue::Bytes(Vec::new()),
            CanonicalValue::Bytes(vec![7; 23]),
            CanonicalValue::Bytes(vec![7; 24]),
            CanonicalValue::Bytes(vec![7; 300]),
            CanonicalValue::Bytes(vec![7; 70_000]),
            text(""),
            text(&"t".repeat(24)),
            text(&"\u{e9}".repeat(200)),
            CanonicalValue::Array(Vec::new()),
            CanonicalValue::Array(vec![CanonicalValue::Int(1); 30]),
            link(vec![
                ("url", text("https://a.test")),
                ("target", text("_blank")),
            ]),
            CanonicalValue::Map(vec![(
                CanonicalValue::Int(5),
                CanonicalValue::Array(vec![CanonicalValue::Null, text("x")]),
            )]),
        ];
        for sample in samples {
            let expected = encode(&to_cbor(&sample)).unwrap().len();
            assert_eq!(value_encoded_size(&sample), expected, "{sample:?}");
        }
    }

    #[test]
    fn mark_mask_covers_active_catalog_and_rejects_unknown_suggestion_and_duplicates() {
        assert_eq!(MarkMask::NONE.bits(), 0);
        assert!(MarkMask::NONE.is_empty());
        assert!(!MarkMask::NONE.is_all());
        assert_eq!(MarkMask::NONE.len(), 0);

        assert_eq!(MarkMask::ALL.bits(), (1u16 << 14) - 1);
        assert!(!MarkMask::ALL.is_empty());
        assert!(MarkMask::ALL.is_all());
        assert_eq!(MarkMask::ALL.len(), ACTIVE_MARK_KEYS.len());
        assert_eq!(
            MarkMask::from_bits(MarkMask::ALL.bits()),
            Some(MarkMask::ALL)
        );
        assert_eq!(MarkMask::from_bits(1u16 << 14), None);
        assert_eq!(MarkMask::from_bits(u16::MAX), None);

        let empty = MarkMask::from_mark_keys::<_, &str>([]).unwrap();
        assert_eq!(empty, MarkMask::NONE);
        assert!(empty.mark_keys().is_empty());

        let all = MarkMask::from_mark_keys(ACTIVE_MARK_KEYS).unwrap();
        assert_eq!(all, MarkMask::ALL);
        assert_eq!(all.mark_keys(), ACTIVE_MARK_KEYS.to_vec());
        for key in ACTIVE_MARK_KEYS {
            assert!(all.contains_mark_key(key), "{key}");
            assert!(!MarkMask::NONE.contains_mark_key(key), "{key}");
        }

        let subset = MarkMask::from_mark_keys(["core.link", "core.bold", "core.italic"]).unwrap();
        assert_eq!(subset.len(), 3);
        assert!(subset.contains_mark_key("core.bold"));
        assert!(subset.contains_mark_key("core.italic"));
        assert!(subset.contains_mark_key("core.link"));
        assert!(!subset.contains_mark_key("core.code"));
        assert_eq!(
            subset.mark_keys(),
            vec!["core.bold", "core.italic", "core.link"]
        );
        assert!(subset.is_subset_of(MarkMask::ALL));
        assert!(!MarkMask::ALL.is_subset_of(subset));

        let other = MarkMask::from_mark_keys(["core.italic", "core.code"]).unwrap();
        assert_eq!(
            subset.intersection(other),
            MarkMask::from_mark_keys(["core.italic"]).unwrap()
        );
        assert_eq!(
            subset.union(other).mark_keys(),
            vec!["core.bold", "core.italic", "core.code", "core.link"]
        );

        let sugg = suggestion_key(HEX32);
        let sugg_fmt = suggestion_format_key(HEX32);
        assert!(!MarkMask::ALL.contains_mark_key(&sugg));
        assert!(!MarkMask::ALL.contains_mark_key(&sugg_fmt));
        assert!(!MarkMask::ALL.contains_mark_key("core.unknown"));

        for invalid in [
            vec!["core.unknown"],
            vec![""],
            vec!["core.Bold"],
            vec![sugg.as_str()],
            vec![sugg_fmt.as_str()],
            vec!["core.bold", "core.bold"],
            vec!["core.bold", "core.italic", "core.bold"],
        ] {
            assert_eq!(
                MarkMask::from_mark_keys(invalid.clone()),
                Err(CollabError::InvalidRange),
                "expected InvalidRange for {invalid:?}"
            );
        }
    }
}
