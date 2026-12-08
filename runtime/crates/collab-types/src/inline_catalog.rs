//! The inline atom kinds and their closed value schemas (ADR-0024 decision 1, rules I1, I2, and
//! I5; SPEC-005 sections 5.6 and 12).
//!
//! An inline atom is one scalar of a text, the object replacement character U+FFFC, that carries an
//! immutable typed payload. Admission of an inline is a property of the change alone: it reads the
//! kind and the value and nothing of the receiving state, so every replica gives one verdict in
//! every delivery order. Every failure has one error class, `CollabError::InvalidRange`, the class
//! of the mark catalog (`mark_catalog`), the one class of the text catalogs. The catalog is used by
//! the change admission of `collab-history`, the snapshot text decoder of `collab-text`, and the
//! command lowering of `collab-runtime`.

use crate::{CanonicalValue, CollabError, Result};

/// The scalar that an inline atom projects as (rule I2): one Unicode scalar and one UTF-16 code
/// unit.
pub const INLINE_SCALAR: char = '\u{FFFC}';
/// The UTF-8 payload of the run of an inline atom (rule I1): the three bytes of U+FFFC.
pub const INLINE_UTF8: [u8; 3] = [0xEF, 0xBF, 0xBC];

/// The closed set of inline kinds (rule I5). Adding a kind requires an accepted ADR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InlineKind {
    Mention,
    Date,
    InlineEquation,
    FootnoteReference,
}

impl InlineKind {
    /// The identifier of the kind on the wire (`inline-kind-id`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Mention => "core.mention",
            Self::Date => "core.date",
            Self::InlineEquation => "core.inline-equation",
            Self::FootnoteReference => "core.footnote-reference",
        }
    }

    /// The kind of an identifier, or `None` when it is outside the closed set.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "core.mention" => Some(Self::Mention),
            "core.date" => Some(Self::Date),
            "core.inline-equation" => Some(Self::InlineEquation),
            "core.footnote-reference" => Some(Self::FootnoteReference),
            _ => None,
        }
    }
}

/// All four closed inline kinds in schema declaration order (ADR-0024 rule I5).
pub const ALL_INLINE_KINDS: [InlineKind; 4] = [
    InlineKind::Mention,
    InlineKind::Date,
    InlineKind::InlineEquation,
    InlineKind::FootnoteReference,
];

/// Zero-allocation bitmask over the 4 closed inline kinds ([`InlineKind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InlineMask(u16);

impl InlineMask {
    /// Empty mask permitting no inline kinds.
    pub const NONE: Self = Self(0);
    /// Full mask permitting all 4 closed inline kinds.
    pub const ALL: Self = Self((1u16 << 4) - 1);

    /// Returns the raw bit representation (only the low 4 bits are ever set).
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Constructs a mask from raw bits, returning `None` if any bit above bit 3 is set.
    pub const fn from_bits(bits: u16) -> Option<Self> {
        if (bits & !Self::ALL.0) == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    /// Whether no inline kinds are permitted.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether all 4 closed inline kinds are permitted.
    pub const fn is_all(self) -> bool {
        self.0 == Self::ALL.0
    }

    /// Number of permitted inline kinds.
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Bitwise intersection of two inline masks.
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Bitwise union of two inline masks.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether every inline kind permitted by `self` is also permitted by `other`.
    pub const fn is_subset_of(self, other: Self) -> bool {
        (self.0 & !other.0) == 0
    }

    /// Returns the single-bit representation for `kind`.
    pub const fn bit_for_kind(kind: InlineKind) -> u16 {
        match kind {
            InlineKind::Mention => 1 << 0,
            InlineKind::Date => 1 << 1,
            InlineKind::InlineEquation => 1 << 2,
            InlineKind::FootnoteReference => 1 << 3,
        }
    }

    /// Builds a mask from `InlineKind` values, rejecting duplicates with `CollabError::InvalidRange`.
    pub fn from_kinds<I>(kinds: I) -> Result<Self>
    where
        I: IntoIterator<Item = InlineKind>,
    {
        let mut bits = 0u16;
        for kind in kinds {
            let bit = Self::bit_for_kind(kind);
            if (bits & bit) != 0 {
                return Err(invalid_inline());
            }
            bits |= bit;
        }
        Ok(Self(bits))
    }

    /// Builds a mask from wire inline kind identifiers (`"core.mention"`, etc.), rejecting unknown
    /// identifiers and duplicates with `CollabError::InvalidRange`.
    pub fn from_inline_kinds<I, S>(kinds: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut bits = 0u16;
        for kind_id in kinds {
            let kind = InlineKind::from_id(kind_id.as_ref()).ok_or_else(invalid_inline)?;
            let bit = Self::bit_for_kind(kind);
            if (bits & bit) != 0 {
                return Err(invalid_inline());
            }
            bits |= bit;
        }
        Ok(Self(bits))
    }

    /// Whether `kind` is permitted by this mask.
    pub const fn contains_inline_kind(self, kind: InlineKind) -> bool {
        (self.0 & Self::bit_for_kind(kind)) != 0
    }

    /// Whether the wire inline kind identifier `id` is known and permitted by this mask.
    pub fn contains_inline_kind_id(self, id: &str) -> bool {
        InlineKind::from_id(id).is_some_and(|kind| self.contains_inline_kind(kind))
    }

    /// Returns the permitted inline kinds in canonical declaration order.
    pub fn inline_kinds(self) -> Vec<InlineKind> {
        ALL_INLINE_KINDS
            .iter()
            .copied()
            .filter(|kind| self.contains_inline_kind(*kind))
            .collect()
    }

    /// Returns the permitted inline kind identifiers in canonical declaration order.
    pub fn inline_kind_ids(self) -> Vec<&'static str> {
        ALL_INLINE_KINDS
            .iter()
            .copied()
            .filter(|kind| self.contains_inline_kind(*kind))
            .map(InlineKind::id)
            .collect()
    }
}

fn invalid_inline() -> CollabError {
    CollabError::InvalidRange
}

/// Validates the value of an inline atom of `kind` against the closed schema of the kind (rule I5).
/// The lengths are counted in UTF-8 bytes.
///
/// - `core.mention`: `{ ref: text 1..=512, ? label: text 0..=512 }`
/// - `core.date`: `{ value: text 1..=64 }`
/// - `core.inline-equation`: `{ tex: text 0..=16384 }`
/// - `core.footnote-reference`: `{ identifier: text 1..=64 }` in the `ascii_token` format of
///   ADR-0023 decision 4 (printable ASCII from 0x21 to 0x7E, no whitespace)
///
/// A map holds exactly the keys of its schema, each text, none repeated.
pub fn validate_inline(kind: InlineKind, value: &CanonicalValue) -> Result<()> {
    match kind {
        InlineKind::Mention => validate_fields(
            value,
            &[
                Field::required("ref", 1, 512),
                Field::optional("label", 0, 512),
            ],
        ),
        InlineKind::Date => validate_fields(value, &[Field::required("value", 1, 64)]),
        InlineKind::InlineEquation => validate_fields(value, &[Field::required("tex", 0, 16_384)]),
        InlineKind::FootnoteReference => {
            validate_fields(value, &[Field::required("identifier", 1, 64).ascii_token()])
        }
    }
}

/// One text field of a value schema.
struct Field {
    name: &'static str,
    required: bool,
    min_bytes: usize,
    max_bytes: usize,
    ascii_token: bool,
}

impl Field {
    const fn required(name: &'static str, min_bytes: usize, max_bytes: usize) -> Self {
        Self {
            name,
            required: true,
            min_bytes,
            max_bytes,
            ascii_token: false,
        }
    }

    const fn optional(name: &'static str, min_bytes: usize, max_bytes: usize) -> Self {
        Self {
            required: false,
            ..Self::required(name, min_bytes, max_bytes)
        }
    }

    const fn ascii_token(self) -> Self {
        Self {
            ascii_token: true,
            ..self
        }
    }
}

/// `ascii_token` (ADR-0023 decision 4): the printable ASCII from 0x21 to 0x7E, without whitespace.
fn is_ascii_token(text: &str) -> bool {
    text.bytes().all(|byte| (0x21..=0x7E).contains(&byte))
}

/// The value is a map whose keys are exactly texts named by `fields`, each at most once, every
/// required field present, and every value a text within its bounds.
fn validate_fields(value: &CanonicalValue, fields: &[Field]) -> Result<()> {
    let CanonicalValue::Map(entries) = value else {
        return Err(invalid_inline());
    };
    let mut seen = vec![false; fields.len()];
    for (key, value) in entries {
        let (CanonicalValue::Text(key), CanonicalValue::Text(value)) = (key, value) else {
            return Err(invalid_inline());
        };
        let Some(position) = fields.iter().position(|field| field.name == key) else {
            return Err(invalid_inline());
        };
        let field = &fields[position];
        if seen[position]
            || !(field.min_bytes..=field.max_bytes).contains(&value.len())
            || (field.ascii_token && !is_ascii_token(value))
        {
            return Err(invalid_inline());
        }
        seen[position] = true;
    }
    if fields
        .iter()
        .zip(&seen)
        .any(|(field, seen)| field.required && !seen)
    {
        return Err(invalid_inline());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CanonicalValue;

    fn text(value: &str) -> CanonicalValue {
        CanonicalValue::Text(value.to_owned())
    }

    fn map(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
        CanonicalValue::Map(
            entries
                .into_iter()
                .map(|(key, value)| (text(key), value))
                .collect(),
        )
    }

    fn admitted(kind: InlineKind, value: &CanonicalValue) {
        assert_eq!(
            validate_inline(kind, value),
            Ok(()),
            "{kind:?} admits {value:?}"
        );
    }

    fn refused(kind: InlineKind, value: &CanonicalValue) {
        assert_eq!(
            validate_inline(kind, value),
            Err(crate::CollabError::InvalidRange),
            "{kind:?} refuses {value:?} with the one class of the text catalogs"
        );
    }

    #[test]
    fn the_scalar_and_its_utf8_are_the_object_replacement_character() {
        assert_eq!(INLINE_SCALAR, '\u{FFFC}');
        assert_eq!(INLINE_SCALAR.len_utf8(), 3);
        assert_eq!(INLINE_SCALAR.len_utf16(), 1);
        let mut buffer = [0u8; 4];
        assert_eq!(
            INLINE_SCALAR.encode_utf8(&mut buffer).as_bytes(),
            INLINE_UTF8
        );
    }

    #[test]
    fn the_four_kinds_have_their_closed_identifiers() {
        let table = [
            (InlineKind::Mention, "core.mention"),
            (InlineKind::Date, "core.date"),
            (InlineKind::InlineEquation, "core.inline-equation"),
            (InlineKind::FootnoteReference, "core.footnote-reference"),
        ];
        for (kind, id) in table {
            assert_eq!(kind.id(), id);
            assert_eq!(InlineKind::from_id(id), Some(kind));
        }
        for unknown in [
            "",
            "mention",
            "core.mention ",
            " core.mention",
            "core.Mention",
            "core.link",
            "core.inline",
            "core.mention.extra",
            "x.mention",
            "core.equation",
            "core.footnote",
        ] {
            assert_eq!(InlineKind::from_id(unknown), None, "{unknown:?}");
        }
        // The order of the declaration is the order of the identifiers of the schema.
        let mut kinds = table.map(|(kind, _)| kind).to_vec();
        kinds.sort();
        assert_eq!(kinds, table.map(|(kind, _)| kind).to_vec());
    }

    #[test]
    fn mention_is_a_ref_of_1_to_512_bytes_and_an_optional_label_of_0_to_512_bytes() {
        let kind = InlineKind::Mention;
        admitted(kind, &map(vec![("ref", text("u1"))]));
        admitted(kind, &map(vec![("ref", text(&"r".repeat(512)))]));
        refused(kind, &map(vec![("ref", text(&"r".repeat(513)))]));
        refused(kind, &map(vec![("ref", text(""))]));
        admitted(kind, &map(vec![("ref", text("u1")), ("label", text(""))]));
        admitted(
            kind,
            &map(vec![("ref", text("u1")), ("label", text(&"l".repeat(512)))]),
        );
        refused(
            kind,
            &map(vec![("ref", text("u1")), ("label", text(&"l".repeat(513)))]),
        );
        // The bounds count bytes, not scalars: 256 two-byte scalars are 512 bytes.
        admitted(kind, &map(vec![("ref", text(&"\u{e9}".repeat(256)))]));
        refused(kind, &map(vec![("ref", text(&"\u{e9}".repeat(257)))]));
        // The map is closed: a missing ref, an extra key, a repeated key, and a wrong type.
        refused(kind, &map(vec![("label", text("Ada"))]));
        refused(kind, &map(Vec::new()));
        refused(
            kind,
            &map(vec![("ref", text("u1")), ("extra", CanonicalValue::Null)]),
        );
        refused(kind, &map(vec![("ref", text("u1")), ("ref", text("u2"))]));
        refused(
            kind,
            &map(vec![
                ("ref", text("u1")),
                ("label", text("a")),
                ("label", text("b")),
            ]),
        );
        refused(kind, &map(vec![("ref", CanonicalValue::Int(1))]));
        refused(
            kind,
            &map(vec![("ref", text("u1")), ("label", CanonicalValue::Null)]),
        );
        refused(
            kind,
            &CanonicalValue::Map(vec![(CanonicalValue::Int(1), text("u1"))]),
        );
    }

    #[test]
    fn date_is_a_value_of_1_to_64_bytes() {
        let kind = InlineKind::Date;
        admitted(kind, &map(vec![("value", text("2026-11-13"))]));
        admitted(kind, &map(vec![("value", text("x"))]));
        admitted(kind, &map(vec![("value", text(&"d".repeat(64)))]));
        refused(kind, &map(vec![("value", text(&"d".repeat(65)))]));
        refused(kind, &map(vec![("value", text(""))]));
        refused(kind, &map(Vec::new()));
        refused(
            kind,
            &map(vec![("value", text("2026-11-13")), ("tz", text("UTC"))]),
        );
        refused(kind, &map(vec![("date", text("2026-11-13"))]));
        refused(kind, &map(vec![("value", CanonicalValue::Int(20_261_113))]));
    }

    #[test]
    fn inline_equation_is_a_tex_of_0_to_16384_bytes() {
        let kind = InlineKind::InlineEquation;
        admitted(kind, &map(vec![("tex", text(""))]));
        admitted(kind, &map(vec![("tex", text("E = mc^2"))]));
        admitted(kind, &map(vec![("tex", text(&"t".repeat(16_384)))]));
        refused(kind, &map(vec![("tex", text(&"t".repeat(16_385)))]));
        refused(kind, &map(Vec::new()));
        refused(
            kind,
            &map(vec![
                ("tex", text("x")),
                ("display", CanonicalValue::Bool(true)),
            ]),
        );
        refused(kind, &map(vec![("latex", text("x"))]));
        refused(kind, &map(vec![("tex", CanonicalValue::Bytes(vec![1]))]));
    }

    #[test]
    fn footnote_reference_is_an_ascii_token_identifier_of_1_to_64_bytes() {
        let kind = InlineKind::FootnoteReference;
        admitted(kind, &map(vec![("identifier", text("1"))]));
        admitted(kind, &map(vec![("identifier", text("fn-1"))]));
        admitted(kind, &map(vec![("identifier", text(&"i".repeat(64)))]));
        refused(kind, &map(vec![("identifier", text(&"i".repeat(65)))]));
        refused(kind, &map(vec![("identifier", text(""))]));
        // ascii_token: the printable ASCII from 0x21 to 0x7E, no whitespace.
        admitted(kind, &map(vec![("identifier", text("!"))]));
        admitted(kind, &map(vec![("identifier", text("~"))]));
        admitted(
            kind,
            &map(vec![(
                "identifier",
                text("a!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~"),
            )]),
        );
        for bad in [
            " ", "a b", " a", "a ", "a\tb", "a\nb", "a\u{7f}", "a\u{1f}", "\u{e9}", "a\u{e9}",
            "\u{a0}", "\u{3000}",
        ] {
            refused(kind, &map(vec![("identifier", text(bad))]));
        }
        refused(kind, &map(Vec::new()));
        refused(
            kind,
            &map(vec![("identifier", text("1")), ("label", text("one"))]),
        );
        refused(kind, &map(vec![("id", text("1"))]));
        refused(kind, &map(vec![("identifier", CanonicalValue::Int(1))]));
    }

    #[test]
    fn a_value_that_is_not_a_map_is_refused_by_every_kind() {
        let not_maps = [
            CanonicalValue::Null,
            CanonicalValue::Bool(true),
            CanonicalValue::Int(1),
            text("u1"),
            CanonicalValue::Bytes(vec![1]),
            CanonicalValue::Array(vec![text("ref"), text("u1")]),
        ];
        for kind in [
            InlineKind::Mention,
            InlineKind::Date,
            InlineKind::InlineEquation,
            InlineKind::FootnoteReference,
        ] {
            for value in &not_maps {
                refused(kind, value);
            }
        }
    }

    #[test]
    fn a_valid_value_of_one_kind_is_refused_by_the_others() {
        let mention = map(vec![("ref", text("u1"))]);
        let date = map(vec![("value", text("2026-11-13"))]);
        let equation = map(vec![("tex", text("x"))]);
        let footnote = map(vec![("identifier", text("1"))]);
        let all = [
            (InlineKind::Mention, &mention),
            (InlineKind::Date, &date),
            (InlineKind::InlineEquation, &equation),
            (InlineKind::FootnoteReference, &footnote),
        ];
        for (kind, value) in all {
            for (other, other_value) in all {
                if kind == other {
                    admitted(kind, other_value);
                } else {
                    refused(kind, other_value);
                    let _ = value;
                }
            }
        }
    }

    #[test]
    fn inline_mask_covers_closed_kinds_and_rejects_unknown_and_duplicates() {
        assert_eq!(InlineMask::NONE.bits(), 0);
        assert!(InlineMask::NONE.is_empty());
        assert!(!InlineMask::NONE.is_all());
        assert_eq!(InlineMask::NONE.len(), 0);

        assert_eq!(InlineMask::ALL.bits(), 0b1111);
        assert!(!InlineMask::ALL.is_empty());
        assert!(InlineMask::ALL.is_all());
        assert_eq!(InlineMask::ALL.len(), 4);
        assert_eq!(
            InlineMask::from_bits(InlineMask::ALL.bits()),
            Some(InlineMask::ALL)
        );
        assert_eq!(InlineMask::from_bits(1u16 << 4), None);
        assert_eq!(InlineMask::from_bits(u16::MAX), None);

        let empty = InlineMask::from_inline_kinds::<_, &str>([]).unwrap();
        assert_eq!(empty, InlineMask::NONE);
        assert!(empty.inline_kinds().is_empty());
        assert!(empty.inline_kind_ids().is_empty());

        let all = InlineMask::from_inline_kinds([
            "core.mention",
            "core.date",
            "core.inline-equation",
            "core.footnote-reference",
        ])
        .unwrap();
        assert_eq!(all, InlineMask::ALL);
        assert_eq!(
            InlineMask::from_kinds(ALL_INLINE_KINDS).unwrap(),
            InlineMask::ALL
        );
        assert_eq!(all.inline_kinds(), ALL_INLINE_KINDS.to_vec());
        assert_eq!(
            all.inline_kind_ids(),
            vec![
                "core.mention",
                "core.date",
                "core.inline-equation",
                "core.footnote-reference",
            ]
        );
        for kind in ALL_INLINE_KINDS {
            assert!(all.contains_inline_kind(kind));
            assert!(all.contains_inline_kind_id(kind.id()));
            assert!(!InlineMask::NONE.contains_inline_kind(kind));
            assert!(!InlineMask::NONE.contains_inline_kind_id(kind.id()));
        }
        assert!(!InlineMask::ALL.contains_inline_kind_id("core.unknown"));

        let subset =
            InlineMask::from_inline_kinds(["core.footnote-reference", "core.mention"]).unwrap();
        assert_eq!(subset.len(), 2);
        assert!(subset.contains_inline_kind(InlineKind::Mention));
        assert!(subset.contains_inline_kind(InlineKind::FootnoteReference));
        assert!(!subset.contains_inline_kind(InlineKind::Date));
        assert_eq!(
            subset.inline_kinds(),
            vec![InlineKind::Mention, InlineKind::FootnoteReference]
        );
        assert!(subset.is_subset_of(InlineMask::ALL));
        assert!(!InlineMask::ALL.is_subset_of(subset));

        let other = InlineMask::from_kinds([InlineKind::Date, InlineKind::Mention]).unwrap();
        assert_eq!(
            subset.intersection(other),
            InlineMask::from_kinds([InlineKind::Mention]).unwrap()
        );
        assert_eq!(
            subset.union(other).inline_kinds(),
            vec![
                InlineKind::Mention,
                InlineKind::Date,
                InlineKind::FootnoteReference,
            ]
        );

        for invalid in [
            vec![""],
            vec!["mention"],
            vec!["core.Mention"],
            vec!["core.link"],
            vec!["core.mention", "core.mention"],
            vec!["core.date", "core.mention", "core.date"],
        ] {
            assert_eq!(
                InlineMask::from_inline_kinds(invalid.clone()),
                Err(crate::CollabError::InvalidRange),
                "expected InvalidRange for {invalid:?}"
            );
        }
        assert_eq!(
            InlineMask::from_kinds([InlineKind::Date, InlineKind::Date]),
            Err(crate::CollabError::InvalidRange)
        );
    }
}
