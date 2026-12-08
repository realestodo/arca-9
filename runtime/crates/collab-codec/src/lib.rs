use std::cmp::Ordering;
use std::sync::Arc;

pub const MIB: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeLimit {
    InputBytes,
    NestingDepth,
    TotalValues,
    ArrayEntries,
    MapEntries,
    ByteStringBytes,
    TextStringBytes,
    TotalPayloadBytes,
}

impl DecodeLimit {
    pub const fn registry_name(self) -> &'static str {
        match self {
            Self::InputBytes => "cbor_input_bytes",
            Self::NestingDepth => "cbor_nesting_depth",
            Self::TotalValues => "cbor_total_values",
            Self::ArrayEntries => "cbor_array_entries",
            Self::MapEntries => "cbor_map_entries",
            Self::ByteStringBytes => "cbor_byte_string_bytes",
            Self::TextStringBytes => "cbor_text_string_bytes",
            Self::TotalPayloadBytes => "cbor_total_payload_bytes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocationKind {
    ByteString,
    TextString,
    Array,
    Map,
    CanonicalFragment,
}

impl AllocationKind {
    pub const fn registry_name(self) -> &'static str {
        match self {
            Self::ByteString => "byte_string",
            Self::TextString => "text_string",
            Self::Array => "array",
            Self::Map => "map",
            Self::CanonicalFragment => "canonical_fragment",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeLimits {
    pub max_input_bytes: usize,
    pub max_depth: usize,
    pub max_total_values: usize,
    pub max_array_entries: usize,
    pub max_map_entries: usize,
    pub max_byte_string_bytes: usize,
    pub max_text_string_bytes: usize,
    pub max_total_payload_bytes: usize,
}

impl DecodeLimits {
    pub const fn tighten_with(self, ceiling: Self) -> Self {
        Self {
            max_input_bytes: min_usize(self.max_input_bytes, ceiling.max_input_bytes),
            max_depth: min_usize(self.max_depth, ceiling.max_depth),
            max_total_values: min_usize(self.max_total_values, ceiling.max_total_values),
            max_array_entries: min_usize(self.max_array_entries, ceiling.max_array_entries),
            max_map_entries: min_usize(self.max_map_entries, ceiling.max_map_entries),
            max_byte_string_bytes: min_usize(
                self.max_byte_string_bytes,
                ceiling.max_byte_string_bytes,
            ),
            max_text_string_bytes: min_usize(
                self.max_text_string_bytes,
                ceiling.max_text_string_bytes,
            ),
            max_total_payload_bytes: min_usize(
                self.max_total_payload_bytes,
                ceiling.max_total_payload_bytes,
            ),
        }
    }

    pub const fn change(max_input_bytes: usize) -> Self {
        let max_input_bytes = min_usize(max_input_bytes, MIB);
        Self {
            max_input_bytes,
            max_depth: 64,
            max_total_values: 131_072,
            max_array_entries: 16_384,
            max_map_entries: 16_384,
            max_byte_string_bytes: max_input_bytes,
            max_text_string_bytes: max_input_bytes,
            max_total_payload_bytes: max_input_bytes,
        }
    }

    pub const fn frame(max_input_bytes: usize) -> Self {
        Self {
            max_input_bytes,
            max_depth: 64,
            max_total_values: 131_072,
            max_array_entries: 16_384,
            max_map_entries: 16_384,
            max_byte_string_bytes: max_input_bytes,
            max_text_string_bytes: max_input_bytes,
            max_total_payload_bytes: max_input_bytes,
        }
    }

    /// Decode profile for `VersionSummary` sync frames (ADR-0029 Q(a)): raises the
    /// `max_array_entries` ceiling from `16,384` to `262,144` and `max_total_values` to
    /// `1,048,576` while tightening `max_depth` to `16` so scopes with more than `16,384`
    /// distinct actors never break embedded catch-up, while leaving [`DecodeLimits::frame`] and
    /// [`DecodeLimits::change`] unchanged for all other frames.
    pub const fn version_summary(max_cbor_bytes: usize) -> Self {
        let max_input_bytes = min_usize(max_cbor_bytes, 64 * MIB);
        Self {
            max_input_bytes,
            max_depth: 16,
            max_total_values: 1_048_576,
            max_array_entries: 262_144,
            max_map_entries: 16_384,
            max_byte_string_bytes: max_input_bytes,
            max_text_string_bytes: max_input_bytes,
            max_total_payload_bytes: max_input_bytes,
        }
    }

    /// Both the canonical-state profile (`snapshot`) and the outer wrapper
    /// profile (`snapshot_wrapper`) share the same limits (ADR-0025): byte
    /// strings are bounded by the total input limit (`64 MiB` maximum) so
    /// packed columnar byte strings never trip an internal `16 MiB` cap before
    /// the snapshot byte budget binds, while text strings retain the `16 MiB`
    /// ceiling.
    pub const fn snapshot(max_input_bytes: usize) -> Self {
        let max_input_bytes = min_usize(max_input_bytes, 64 * MIB);
        Self {
            max_input_bytes,
            max_depth: 64,
            max_total_values: 1_048_576,
            max_array_entries: 262_144,
            max_map_entries: 65_536,
            max_byte_string_bytes: max_input_bytes,
            max_text_string_bytes: 16 * MIB,
            max_total_payload_bytes: max_input_bytes,
        }
    }

    /// Shares the exact limits of [`DecodeLimits::snapshot`] (ADR-0025): both
    /// the outer snapshot wrapper and the nested canonical state admit byte
    /// strings up to `max_input_bytes` (`64 MiB` maximum) while retaining the
    /// `16 MiB` text-string ceiling.
    pub const fn snapshot_wrapper(max_input_bytes: usize) -> Self {
        Self::snapshot(max_input_bytes)
    }

    pub const fn text_anchor() -> Self {
        Self {
            max_input_bytes: 4 * 1024,
            max_depth: 8,
            max_total_values: 32,
            max_array_entries: 8,
            max_map_entries: 8,
            max_byte_string_bytes: 4 * 1024,
            max_text_string_bytes: 4 * 1024,
            max_total_payload_bytes: 4 * 1024,
        }
    }
}

const fn min_usize(left: usize, right: usize) -> usize {
    if left < right {
        left
    } else {
        right
    }
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self::snapshot(64 * MIB)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
/// One complete canonical CBOR item whose raw bytes cannot be forged by a
/// downstream crate.
///
/// ```compile_fail
/// use collab_codec::CanonicalFragment;
/// let _forged = CanonicalFragment { bytes: vec![0xff] };
/// ```
pub struct CanonicalFragment {
    bytes: Vec<u8>,
}

impl CanonicalFragment {
    pub fn encode(value: &CborValue) -> Result<Self> {
        Ok(Self {
            bytes: encode(value)?,
        })
    }

    /// `encode` with the output buffer reserved at the exact encoded length in
    /// one allocation, sized by [`encoded_size`]. Byte-identical to `encode`.
    /// The sizing pass walks the whole tree, so this pays off only for large
    /// assemblies dominated by buffer growth (the cold snapshot state and
    /// blob encodes); node-dense hot-path fragments re-encoded per commit or
    /// apply are faster through plain `encode`, whose reallocation cost is
    /// smaller than a second full walk.
    pub fn encode_exact(value: &CborValue) -> Result<Self> {
        let mut bytes = Vec::with_capacity(encoded_size(value));
        encode_value(value, &mut bytes)?;
        Ok(Self { bytes })
    }

    pub fn parse(bytes: &[u8], limits: DecodeLimits) -> Result<Self> {
        decode_canonical_with_limits(bytes, limits)?;
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(bytes.len())
            .map_err(|_| CodecError::AllocationFailed {
                kind: AllocationKind::CanonicalFragment,
                requested: bytes.len(),
            })?;
        owned.extend_from_slice(bytes);
        Ok(Self { bytes: owned })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Wraps bytes the caller has proven to be exactly one canonical CBOR
    /// item produced by this codec's `encode` (for example, by comparing them
    /// byte-for-byte against a fresh canonical encoding, or by decoding them
    /// with `decode_canonical_with_limits` and proving every semantic
    /// ordering freedom). The trusted-producer contract is identical to
    /// [`CborValue::Preencoded`]; passing unproven bytes corrupts every
    /// consumer of the fragment.
    pub fn from_trusted_canonical_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CborValue {
    Null,
    Bool(bool),
    Int(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<CborValue>),
    Map(Vec<(CborValue, CborValue)>),
    /// A single already-canonically-encoded CBOR item, spliced verbatim into
    /// the output by `encode`. Trusted-producer splice for canonical-bytes
    /// caches: the bytes MUST come from this codec's own `encode` of exactly
    /// one item (canonical by construction). The fragment is shared by `Arc`
    /// so building a tree from cached fragments never copies their payloads;
    /// only the final encode pass writes the bytes once. `decode`/
    /// `decode_canonical` never produce this variant, and structural equality
    /// against the expanded form of the same item is intentionally not
    /// provided.
    Preencoded(Arc<CanonicalFragment>),
    /// A byte string whose payload is a shared canonical fragment. Encodes
    /// byte-identically to `Bytes(fragment.as_bytes().to_vec())` (major type
    /// 2, shortest-length header, then the fragment bytes) without copying the
    /// payload into the tree. Encode-side optimization for splicing one large
    /// cached canonical item as a byte-string payload, such as the snapshot-v2
    /// `canonical_state` field. `decode`/`decode_canonical` never produce this
    /// variant, and it is not structurally equal to the `Bytes` form of the
    /// same payload.
    BytesShared(Arc<CanonicalFragment>),
    /// A byte string whose payload lives inline on the stack instead of the
    /// heap. Encodes byte-identically to `Bytes(buf[..len].to_vec())` (major
    /// type 2, shortest-length header, then the raw bytes) but avoids a heap
    /// allocation for small fixed-size payloads such as ids and hashes. Build
    /// it with `CborValue::bytes_inline`. `decode`/`decode_canonical` never
    /// produce this variant; like `Preencoded` it is an encode-side optimization
    /// and is not structurally equal to the `Bytes` form of the same payload.
    BytesInline {
        buf: [u8; BYTES_INLINE_CAP],
        len: usize,
    },
}

/// Inline byte-string buffer capacity. Sized for the largest fixed id/hash in
/// the runtime (32-byte `ChangeId`/state hashes); 16-byte ids fit as well.
pub const BYTES_INLINE_CAP: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    UnexpectedEof,
    TrailingBytes,
    UnsupportedMajorType(u8),
    UnsupportedSimpleValue(u8),
    IndefiniteLength,
    NonShortestInteger,
    DuplicateOrUnorderedMapKey,
    IntegerOutOfRange,
    InvalidUtf8,
    InvalidShape(&'static str),
    LimitExceeded {
        limit: DecodeLimit,
        actual: usize,
        maximum: usize,
    },
    AllocationFailed {
        kind: AllocationKind,
        requested: usize,
    },
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnexpectedEof => write!(f, "unexpected end of CBOR input"),
            Self::TrailingBytes => write!(f, "trailing bytes after CBOR value"),
            Self::UnsupportedMajorType(major) => write!(f, "unsupported CBOR major type {major}"),
            Self::UnsupportedSimpleValue(value) => {
                write!(f, "unsupported CBOR simple value {value}")
            }
            Self::IndefiniteLength => write!(f, "indefinite lengths are not canonical"),
            Self::NonShortestInteger => write!(f, "integer or length uses non-shortest encoding"),
            Self::DuplicateOrUnorderedMapKey => {
                write!(f, "map keys are duplicated or not canonically ordered")
            }
            Self::IntegerOutOfRange => write!(f, "integer is out of supported range"),
            Self::InvalidUtf8 => write!(f, "text string is not valid UTF-8"),
            Self::InvalidShape(shape) => write!(f, "invalid CBOR shape: {shape}"),
            Self::LimitExceeded {
                limit,
                actual,
                maximum,
            } => write!(
                f,
                "decode limit exceeded: {}; actual {actual}, maximum {maximum}",
                limit.registry_name()
            ),
            Self::AllocationFailed { kind, requested } => write!(
                f,
                "allocation failed for {} with requested capacity {requested}",
                kind.registry_name()
            ),
        }
    }
}

impl std::error::Error for CodecError {}

pub type Result<T> = std::result::Result<T, CodecError>;

impl CborValue {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.encode_into(&mut out)?;
        Ok(out)
    }

    /// Encodes this value into a caller-provided buffer, appending to whatever
    /// bytes `out` already holds. The appended bytes are byte-identical to the
    /// `Vec<u8>` produced by `encode`; `encode` is defined as draining a fresh
    /// buffer through this method, so the two paths cannot diverge. Reusing a
    /// buffer across many encodes (clearing between items) avoids the per-call
    /// allocation and lets the buffer's capacity amortize.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
        encode_value(self, out)
    }

    /// Byte string held inline on the stack, avoiding a heap allocation for
    /// small fixed-size payloads (ids, hashes). Encodes byte-identically to
    /// `Bytes(src.to_vec())`. Payloads larger than `BYTES_INLINE_CAP` fall back
    /// to a heap-backed `Bytes` so the result is always correct.
    pub fn bytes_inline(src: &[u8]) -> CborValue {
        if src.len() <= BYTES_INLINE_CAP {
            let mut buf = [0u8; BYTES_INLINE_CAP];
            buf[..src.len()].copy_from_slice(src);
            CborValue::BytesInline {
                buf,
                len: src.len(),
            }
        } else {
            CborValue::Bytes(src.to_vec())
        }
    }
}

pub fn encode(value: &CborValue) -> Result<Vec<u8>> {
    value.encode()
}

/// Free-function form of [`CborValue::encode_into`]: encodes `value` into a
/// caller-provided buffer, appending to its current contents. Byte-identical to
/// appending `encode(value)`.
pub fn encode_into(value: &CborValue, out: &mut Vec<u8>) -> Result<()> {
    value.encode_into(out)
}

pub fn decode(bytes: &[u8]) -> Result<CborValue> {
    decode_with_limits(bytes, DecodeLimits::default())
}

pub fn decode_with_limits(bytes: &[u8], limits: DecodeLimits) -> Result<CborValue> {
    if bytes.len() > limits.max_input_bytes {
        return Err(CodecError::LimitExceeded {
            limit: DecodeLimit::InputBytes,
            actual: bytes.len(),
            maximum: limits.max_input_bytes,
        });
    }
    let track_values = limits.max_total_values == 0 || limits.max_total_values < bytes.len();
    let track_payload = limits.max_total_payload_bytes < bytes.len();
    match (track_values, track_payload) {
        (false, false) => decode_with_tracking::<false, false>(bytes, limits),
        (false, true) => decode_with_tracking::<false, true>(bytes, limits),
        (true, false) => decode_with_tracking::<true, false>(bytes, limits),
        (true, true) => decode_with_tracking::<true, true>(bytes, limits),
    }
}

fn decode_with_tracking<const TRACK_VALUES: bool, const TRACK_PAYLOAD: bool>(
    bytes: &[u8],
    limits: DecodeLimits,
) -> Result<CborValue> {
    decode_counted::<TRACK_VALUES, TRACK_PAYLOAD, true>(bytes, limits).map(|(value, _)| value)
}

/// The number of CBOR values of `bytes`, counted by the decoder exactly as
/// `DecodeLimits::max_total_values` counts them (SPEC-002): the root value, every array item, and
/// every map key and every map value. The budget accounting of the runtime (RM4.6 P4) and the
/// admission of a snapshot therefore count the same values, because this is the decoder's own
/// tally, not a second definition. Input, payload, and container ceilings are lifted while
/// retaining `max_depth = 64` (ADR-0025), so counting trusted runtime-encoded fragments never
/// fails with `LimitExceeded` before snapshot budget classification, and fails only when the bytes
/// are not one canonical value within the nesting depth ceiling. The decoder runs without building
/// a value (the same checks, no allocation), so counting a snapshot costs one pass over its bytes.
pub fn cbor_value_count(bytes: &[u8]) -> Result<usize> {
    let limits = DecodeLimits {
        max_input_bytes: usize::MAX,
        max_depth: 64,
        max_total_values: usize::MAX,
        max_array_entries: usize::MAX,
        max_map_entries: usize::MAX,
        max_byte_string_bytes: usize::MAX,
        max_text_string_bytes: usize::MAX,
        max_total_payload_bytes: usize::MAX,
    };
    decode_counted::<true, false, false>(bytes, limits).map(|(_, values)| values)
}

/// Decodes `bytes` and returns the value with the decoder's tally of values (meaningful when
/// `TRACK_VALUES` is set). With `BUILD` unset the decoder checks everything and builds nothing: the
/// returned value is `Null`, and only the tally is meaningful.
fn decode_counted<const TRACK_VALUES: bool, const TRACK_PAYLOAD: bool, const BUILD: bool>(
    bytes: &[u8],
    limits: DecodeLimits,
) -> Result<(CborValue, usize)> {
    if TRACK_VALUES && limits.max_total_values == 0 {
        return Err(CodecError::LimitExceeded {
            limit: DecodeLimit::TotalValues,
            actual: 1,
            maximum: 0,
        });
    }
    let mut decoder = Decoder::<TRACK_VALUES, TRACK_PAYLOAD, BUILD> {
        bytes,
        offset: 0,
        limits,
        // The root is counted once here. Containers reserve all direct child
        // values as a batch before allocating, so primitives need no per-node
        // budget branch on the decode hot path.
        values: 1,
        payload_bytes: 0,
    };
    decoder.check_limit(DecodeLimit::NestingDepth, 1, limits.max_depth)?;
    let value = decoder.value(1)?;
    if decoder.offset != bytes.len() {
        return Err(CodecError::TrailingBytes);
    }
    Ok((value, decoder.values))
}

pub fn decode_canonical(bytes: &[u8]) -> Result<CborValue> {
    decode_canonical_with_limits(bytes, DecodeLimits::default())
}

pub fn decode_canonical_with_limits(bytes: &[u8], limits: DecodeLimits) -> Result<CborValue> {
    // The decoder itself enforces the complete supported canonical profile:
    // shortest integer/length arguments, definite lengths, sorted unique map
    // keys, and the frozen simple-value set. Re-encoding here would allocate a
    // second full document without adding a canonicality check.
    decode_with_limits(bytes, limits)
}

pub fn encode_array(items: impl IntoIterator<Item = CborValue>) -> Result<Vec<u8>> {
    encode(&CborValue::Array(items.into_iter().collect()))
}

/// Canonical RFC 8949 bytewise ordering for two CBOR text-string keys.
///
/// Shortest-form CBOR major-type-3 length headers are strictly monotonic in
/// byte length (`0x60..=0x77 < 0x78 < 0x79 < 0x7a < 0x7b`, with big-endian
/// length arguments within each bucket), so comparing `(len, utf8_bytes)` is
/// bit-for-bit identical to comparing the encoded CBOR key bytes.
#[inline]
fn cmp_cbor_text_keys(left: &str, right: &str) -> Ordering {
    left.len()
        .cmp(&right.len())
        .then_with(|| left.as_bytes().cmp(right.as_bytes()))
}

pub fn canonical_map(items: impl IntoIterator<Item = (CborValue, CborValue)>) -> Result<CborValue> {
    let mut entries: Vec<(CborValue, CborValue)> = items.into_iter().collect();
    match entries.as_slice() {
        [] => return Ok(CborValue::Map(entries)),
        [(CborValue::Text(_), _)] => return Ok(CborValue::Map(entries)),
        [(key, _)] => {
            let mut key_buf = Vec::new();
            encode_value(key, &mut key_buf)?;
            return Ok(CborValue::Map(entries));
        }
        _ => {}
    }

    if entries
        .iter()
        .all(|(key, _)| matches!(key, CborValue::Text(_)))
    {
        let already_sorted = entries
            .windows(2)
            .all(|pair| match (&pair[0].0, &pair[1].0) {
                (CborValue::Text(left), CborValue::Text(right)) => {
                    cmp_cbor_text_keys(left, right) == Ordering::Less
                }
                _ => unreachable!("all keys verified as CborValue::Text"),
            });
        if !already_sorted {
            entries.sort_unstable_by(|a, b| match (&a.0, &b.0) {
                (CborValue::Text(left), CborValue::Text(right)) => cmp_cbor_text_keys(left, right),
                _ => unreachable!("all keys verified as CborValue::Text"),
            });
            for pair in entries.windows(2) {
                if let (CborValue::Text(left), CborValue::Text(right)) = (&pair[0].0, &pair[1].0) {
                    if left == right {
                        return Err(CodecError::DuplicateOrUnorderedMapKey);
                    }
                }
            }
        }
        return Ok(CborValue::Map(entries));
    }

    let mut key_buf = Vec::new();
    let mut keyed = Vec::with_capacity(entries.len());
    let mut already_sorted = true;
    let mut prev_range: Option<(usize, usize)> = None;
    for (key, value) in entries {
        let start = key_buf.len();
        encode_value(&key, &mut key_buf)?;
        let end = key_buf.len();
        if already_sorted {
            if let Some((ps, pe)) = prev_range {
                if key_buf[ps..pe].cmp(&key_buf[start..end]) != Ordering::Less {
                    already_sorted = false;
                }
            }
            prev_range = Some((start, end));
        }
        keyed.push((start, end, key, value));
    }
    if !already_sorted {
        keyed.sort_unstable_by(|a, b| key_buf[a.0..a.1].cmp(&key_buf[b.0..b.1]));
        for pair in keyed.windows(2) {
            if key_buf[pair[0].0..pair[0].1] == key_buf[pair[1].0..pair[1].1] {
                return Err(CodecError::DuplicateOrUnorderedMapKey);
            }
        }
    }
    Ok(CborValue::Map(
        keyed
            .into_iter()
            .map(|(_, _, key, value)| (key, value))
            .collect(),
    ))
}

pub fn expect_array(value: CborValue, len: usize, shape: &'static str) -> Result<Vec<CborValue>> {
    match value {
        CborValue::Array(items) if items.len() == len => Ok(items),
        _ => Err(CodecError::InvalidShape(shape)),
    }
}

pub fn expect_array_min(
    value: CborValue,
    min: usize,
    shape: &'static str,
) -> Result<Vec<CborValue>> {
    match value {
        CborValue::Array(items) if items.len() >= min => Ok(items),
        _ => Err(CodecError::InvalidShape(shape)),
    }
}

pub fn expect_u64(value: CborValue, shape: &'static str) -> Result<u64> {
    match value {
        CborValue::Int(value) if value >= 0 && value <= u64::MAX as i128 => Ok(value as u64),
        _ => Err(CodecError::InvalidShape(shape)),
    }
}

pub fn expect_i64(value: CborValue, shape: &'static str) -> Result<i64> {
    match value {
        CborValue::Int(value) if value >= i64::MIN as i128 && value <= i64::MAX as i128 => {
            Ok(value as i64)
        }
        _ => Err(CodecError::InvalidShape(shape)),
    }
}

pub fn expect_bytes(value: CborValue, shape: &'static str) -> Result<Vec<u8>> {
    match value {
        CborValue::Bytes(bytes) => Ok(bytes),
        // A `bytes_inline` value consumed directly from an encode-side CBOR tree
        // (without a bytes round trip) carries the same payload as `Bytes`.
        CborValue::BytesInline { buf, len } => buf
            .get(..len)
            .map(<[u8]>::to_vec)
            .ok_or(CodecError::InvalidShape("inline-byte-length")),
        _ => Err(CodecError::InvalidShape(shape)),
    }
}

pub fn expect_text(value: CborValue, shape: &'static str) -> Result<String> {
    match value {
        CborValue::Text(text) => Ok(text),
        _ => Err(CodecError::InvalidShape(shape)),
    }
}

fn encode_value(value: &CborValue, out: &mut Vec<u8>) -> Result<()> {
    match value {
        CborValue::Null => out.push(0xf6),
        CborValue::Bool(false) => out.push(0xf4),
        CborValue::Bool(true) => out.push(0xf5),
        CborValue::Int(value) if *value >= 0 => {
            let value = u64::try_from(*value).map_err(|_| CodecError::IntegerOutOfRange)?;
            encode_unsigned(0, value, out);
        }
        CborValue::Int(value) => {
            let magnitude = value
                .checked_neg()
                .and_then(|v| v.checked_sub(1))
                .ok_or(CodecError::IntegerOutOfRange)?;
            let magnitude = u64::try_from(magnitude).map_err(|_| CodecError::IntegerOutOfRange)?;
            encode_unsigned(1, magnitude, out);
        }
        CborValue::Bytes(bytes) => {
            encode_unsigned(2, bytes.len() as u64, out);
            out.extend_from_slice(bytes);
        }
        CborValue::BytesInline { buf, len } => {
            // Byte-identical to the `Bytes` arm: same major-type-2 header for
            // `len`, then the same raw bytes, just read from the stack buffer.
            let bytes = buf
                .get(..*len)
                .ok_or(CodecError::InvalidShape("inline-byte-length"))?;
            encode_unsigned(2, *len as u64, out);
            out.extend_from_slice(bytes);
        }
        CborValue::Text(text) => {
            encode_unsigned(3, text.len() as u64, out);
            out.extend_from_slice(text.as_bytes());
        }
        CborValue::Array(items) => {
            encode_unsigned(4, items.len() as u64, out);
            for item in items {
                encode_value(item, out)?;
            }
        }
        CborValue::Preencoded(fragment) => out.extend_from_slice(fragment.as_bytes()),
        CborValue::BytesShared(fragment) => {
            // Byte-identical to the `Bytes` arm: same major-type-2 header for
            // the payload length, then the same raw bytes, read from the
            // shared fragment instead of an owned buffer.
            let bytes = fragment.as_bytes();
            encode_unsigned(2, bytes.len() as u64, out);
            out.extend_from_slice(bytes);
        }
        CborValue::Map(items) => match items.as_slice() {
            [] => encode_unsigned(5, 0, out),
            [(key, value)] => {
                encode_unsigned(5, 1, out);
                encode_value(key, out)?;
                encode_value(value, out)?;
            }
            _ if items
                .iter()
                .all(|(key, _)| matches!(key, CborValue::Text(_))) =>
            {
                let already_sorted = items.windows(2).all(|pair| match (&pair[0].0, &pair[1].0) {
                    (CborValue::Text(left), CborValue::Text(right)) => {
                        cmp_cbor_text_keys(left, right) == Ordering::Less
                    }
                    _ => unreachable!("all keys verified as CborValue::Text"),
                });
                if already_sorted {
                    encode_unsigned(5, items.len() as u64, out);
                    for (key, value) in items {
                        encode_value(key, out)?;
                        encode_value(value, out)?;
                    }
                } else {
                    let mut keyed: Vec<(&str, &CborValue)> = items
                        .iter()
                        .map(|(key, value)| match key {
                            CborValue::Text(text) => (text.as_str(), value),
                            _ => unreachable!("all keys verified as CborValue::Text"),
                        })
                        .collect();
                    keyed.sort_unstable_by(|a, b| cmp_cbor_text_keys(a.0, b.0));
                    for pair in keyed.windows(2) {
                        if pair[0].0 == pair[1].0 {
                            return Err(CodecError::DuplicateOrUnorderedMapKey);
                        }
                    }
                    encode_unsigned(5, keyed.len() as u64, out);
                    for (text, value) in keyed {
                        encode_unsigned(3, text.len() as u64, out);
                        out.extend_from_slice(text.as_bytes());
                        encode_value(value, out)?;
                    }
                }
            }
            _ => {
                let mut key_buf = Vec::new();
                let mut keyed = Vec::with_capacity(items.len());
                let mut already_sorted = true;
                let mut prev_range: Option<(usize, usize)> = None;
                for (key, value) in items {
                    let start = key_buf.len();
                    encode_value(key, &mut key_buf)?;
                    let end = key_buf.len();
                    if already_sorted {
                        if let Some((ps, pe)) = prev_range {
                            if key_buf[ps..pe].cmp(&key_buf[start..end]) != Ordering::Less {
                                already_sorted = false;
                            }
                        }
                        prev_range = Some((start, end));
                    }
                    keyed.push((start, end, value));
                }
                if !already_sorted {
                    keyed.sort_unstable_by(|a, b| key_buf[a.0..a.1].cmp(&key_buf[b.0..b.1]));
                    for pair in keyed.windows(2) {
                        if key_buf[pair[0].0..pair[0].1] == key_buf[pair[1].0..pair[1].1] {
                            return Err(CodecError::DuplicateOrUnorderedMapKey);
                        }
                    }
                }
                encode_unsigned(5, keyed.len() as u64, out);
                for (start, end, value) in keyed {
                    out.extend_from_slice(&key_buf[start..end]);
                    encode_value(value, out)?;
                }
            }
        },
    }
    Ok(())
}

/// Exact byte length of the shortest-form unsigned header `encode_unsigned`
/// emits for `value`.
fn unsigned_header_size(value: u64) -> usize {
    match value {
        0..=23 => 1,
        24..=0xff => 2,
        0x100..=0xffff => 3,
        0x1_0000..=0xffff_ffff => 5,
        _ => 9,
    }
}

/// Writes the canonical shortest-form header for one CBOR item of `major`
/// type with argument `value` (a length for byte/text strings, arrays, and
/// maps; the magnitude for unsigned integers). Low-level building block for
/// trusted direct assemblers that emit canonical items without building a
/// `CborValue` tree; the writer must emit exactly the payload the header
/// declares. Byte-identical to the header `encode` emits for the same item.
pub fn encode_canonical_header(major: u8, value: u64, out: &mut Vec<u8>) {
    encode_unsigned(major, value, out);
}

/// Exact byte length [`encode_canonical_header`] writes for `value`.
pub fn canonical_header_size(value: u64) -> usize {
    unsigned_header_size(value)
}

/// Exact byte length [`encode_uvarint`] writes for `value` (`1..=10` bytes).
pub const fn uvarint_len(mut value: u64) -> usize {
    let mut len = 1;
    while value >= 0x80 {
        value >>= 7;
        len += 1;
    }
    len
}

/// Appends the canonical shortest-form 7-bit little-endian continuation varint
/// (`uvarint`, ADR-0025) of `value` (`1..=10` bytes for `u64`, `1..=5` bytes
/// for `u32`). Every multi-byte encoding terminates with a non-zero final byte.
pub fn encode_uvarint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Decodes one canonical unsigned varint (`u64`) starting at `*offset`
/// (ADR-0025), advancing `*offset` on success and leaving it unchanged on
/// error.
///
/// Rejects truncated continuation sequences with [`CodecError::UnexpectedEof`],
/// non-minimal multi-byte encodings whose final byte is `0x00` with
/// [`CodecError::NonShortestInteger`], and 10th-byte values above `0x01` (or a
/// 10th byte that still sets `0x80`) with [`CodecError::IntegerOutOfRange`].
pub fn decode_uvarint(bytes: &[u8], offset: &mut usize) -> Result<u64> {
    let mut cursor = *offset;
    let mut acc = 0u64;
    for index in 0..10 {
        let byte = *bytes.get(cursor).ok_or(CodecError::UnexpectedEof)?;
        cursor += 1;
        if (byte & 0x80) == 0 {
            if byte == 0 && index > 0 {
                return Err(CodecError::NonShortestInteger);
            }
            if index == 9 && byte > 0x01 {
                return Err(CodecError::IntegerOutOfRange);
            }
            *offset = cursor;
            return Ok(acc | ((byte as u64) << (index * 7)));
        }
        if index == 9 {
            return Err(CodecError::IntegerOutOfRange);
        }
        acc |= ((byte & 0x7f) as u64) << (index * 7);
    }
    unreachable!("canonical uvarint loop returns or errors within 10 bytes")
}

/// Decodes one canonical unsigned varint bounded to `0..=u32::MAX` starting at
/// `*offset` (ADR-0025), advancing `*offset` on success and leaving it
/// unchanged on error.
pub fn decode_uvarint_u32(bytes: &[u8], offset: &mut usize) -> Result<u32> {
    let start = *offset;
    let value = decode_uvarint(bytes, offset)?;
    match u32::try_from(value) {
        Ok(narrow) => Ok(narrow),
        Err(_) => {
            *offset = start;
            Err(CodecError::IntegerOutOfRange)
        }
    }
}

/// Exact number of bytes `encode` emits for `value`, computed without
/// encoding. Every arm mirrors `encode_value`/`encode_unsigned`, so
/// `encoded_size(value) == encode(value)?.len()` for every value `encode`
/// accepts; for a value `encode` rejects the returned size is meaningless
/// because the encode itself fails first. Used to reserve exact output
/// capacity in one allocation.
pub fn encoded_size(value: &CborValue) -> usize {
    match value {
        CborValue::Null | CborValue::Bool(_) => 1,
        CborValue::Int(value) => {
            let magnitude = if *value >= 0 {
                u64::try_from(*value).unwrap_or(u64::MAX)
            } else {
                value
                    .checked_neg()
                    .and_then(|magnitude| magnitude.checked_sub(1))
                    .and_then(|magnitude| u64::try_from(magnitude).ok())
                    .unwrap_or(u64::MAX)
            };
            unsigned_header_size(magnitude)
        }
        CborValue::Bytes(bytes) => unsigned_header_size(bytes.len() as u64) + bytes.len(),
        CborValue::BytesInline { len, .. } => unsigned_header_size(*len as u64) + *len,
        CborValue::BytesShared(fragment) => {
            let len = fragment.as_bytes().len();
            unsigned_header_size(len as u64) + len
        }
        CborValue::Text(text) => unsigned_header_size(text.len() as u64) + text.len(),
        CborValue::Array(items) => {
            unsigned_header_size(items.len() as u64) + items.iter().map(encoded_size).sum::<usize>()
        }
        CborValue::Preencoded(fragment) => fragment.as_bytes().len(),
        CborValue::Map(items) => {
            unsigned_header_size(items.len() as u64)
                + items
                    .iter()
                    .map(|(key, value)| encoded_size(key) + encoded_size(value))
                    .sum::<usize>()
        }
    }
}

fn encode_unsigned(major: u8, value: u64, out: &mut Vec<u8>) {
    let prefix = major << 5;
    match value {
        0..=23 => out.push(prefix | value as u8),
        24..=0xff => out.extend_from_slice(&[prefix | 24, value as u8]),
        0x100..=0xffff => {
            out.push(prefix | 25);
            out.extend_from_slice(&(value as u16).to_be_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(prefix | 26);
            out.extend_from_slice(&(value as u32).to_be_bytes());
        }
        _ => {
            out.push(prefix | 27);
            out.extend_from_slice(&value.to_be_bytes());
        }
    }
}

struct Decoder<'a, const TRACK_VALUES: bool, const TRACK_PAYLOAD: bool, const BUILD: bool> {
    bytes: &'a [u8],
    offset: usize,
    limits: DecodeLimits,
    values: usize,
    payload_bytes: usize,
}

impl<'a, const TRACK_VALUES: bool, const TRACK_PAYLOAD: bool, const BUILD: bool>
    Decoder<'a, TRACK_VALUES, TRACK_PAYLOAD, BUILD>
{
    fn value(&mut self, depth: usize) -> Result<CborValue> {
        let initial = self.take_u8()?;
        let major = initial >> 5;
        let additional = initial & 0x1f;
        match major {
            0 => Ok(CborValue::Int(self.read_argument(additional)? as i128)),
            1 => {
                let magnitude = self.read_argument(additional)? as i128;
                Ok(CborValue::Int(-1 - magnitude))
            }
            2 => {
                let len = self.read_limited_len(
                    additional,
                    DecodeLimit::ByteStringBytes,
                    self.limits.max_byte_string_bytes,
                )?;
                self.account_payload(len)?;
                let bytes = self.take(len)?;
                if !BUILD {
                    return Ok(CborValue::Null);
                }
                let mut owned = try_vec_with_capacity(len, AllocationKind::ByteString)?;
                owned.extend_from_slice(bytes);
                Ok(CborValue::Bytes(owned))
            }
            3 => {
                let len = self.read_limited_len(
                    additional,
                    DecodeLimit::TextStringBytes,
                    self.limits.max_text_string_bytes,
                )?;
                self.account_payload(len)?;
                let bytes = self.take(len)?;
                let decoded = std::str::from_utf8(bytes).map_err(|_| CodecError::InvalidUtf8)?;
                if !BUILD {
                    return Ok(CborValue::Null);
                }
                let mut owned = try_vec_with_capacity(len, AllocationKind::TextString)?;
                owned.extend_from_slice(decoded.as_bytes());
                // SAFETY: `decoded` was validated as UTF-8 immediately above,
                // and `owned` is an exact byte copy of that validated slice.
                Ok(CborValue::Text(unsafe {
                    String::from_utf8_unchecked(owned)
                }))
            }
            4 => {
                let len = self.read_limited_len(
                    additional,
                    DecodeLimit::ArrayEntries,
                    self.limits.max_array_entries,
                )?;
                self.reserve_values(len)?;
                if len > self.bytes.len().saturating_sub(self.offset) {
                    return Err(CodecError::UnexpectedEof);
                }
                if len != 0 {
                    self.check_limit(
                        DecodeLimit::NestingDepth,
                        depth.saturating_add(1),
                        self.limits.max_depth,
                    )?;
                }
                if !BUILD {
                    for _ in 0..len {
                        self.value(depth.saturating_add(1))?;
                    }
                    return Ok(CborValue::Null);
                }
                let mut items = try_vec_with_capacity(len, AllocationKind::Array)?;
                for _ in 0..len {
                    items.push(self.value(depth.saturating_add(1))?);
                }
                Ok(CborValue::Array(items))
            }
            5 => {
                let len = self.read_limited_len(
                    additional,
                    DecodeLimit::MapEntries,
                    self.limits.max_map_entries,
                )?;
                let minimum_values = len.saturating_mul(2);
                self.reserve_values(minimum_values)?;
                if minimum_values > self.bytes.len().saturating_sub(self.offset) {
                    return Err(CodecError::UnexpectedEof);
                }
                if len != 0 {
                    self.check_limit(
                        DecodeLimit::NestingDepth,
                        depth.saturating_add(1),
                        self.limits.max_depth,
                    )?;
                }
                let mut items = if BUILD {
                    try_vec_with_capacity(len, AllocationKind::Map)?
                } else {
                    Vec::new()
                };
                // Track the previous key as a byte range into the immutable input
                // buffer instead of allocating a Vec per key; canonical ordering
                // is enforced by comparing the encoded key slices directly.
                let mut previous_key_range: Option<(usize, usize)> = None;
                for _ in 0..len {
                    let key_start = self.offset;
                    let key = self.value(depth.saturating_add(1))?;
                    let key_end = self.offset;
                    if let Some((previous_start, previous_end)) = previous_key_range {
                        if self.bytes[previous_start..previous_end]
                            .cmp(&self.bytes[key_start..key_end])
                            != Ordering::Less
                        {
                            return Err(CodecError::DuplicateOrUnorderedMapKey);
                        }
                    }
                    previous_key_range = Some((key_start, key_end));
                    let value = self.value(depth.saturating_add(1))?;
                    if BUILD {
                        items.push((key, value));
                    }
                }
                if !BUILD {
                    return Ok(CborValue::Null);
                }
                Ok(CborValue::Map(items))
            }
            6 => Err(CodecError::UnsupportedMajorType(6)),
            7 => match additional {
                20 => Ok(CborValue::Bool(false)),
                21 => Ok(CborValue::Bool(true)),
                22 => Ok(CborValue::Null),
                other => Err(CodecError::UnsupportedSimpleValue(other)),
            },
            other => Err(CodecError::UnsupportedMajorType(other)),
        }
    }

    fn read_limited_len(
        &mut self,
        additional: u8,
        limit: DecodeLimit,
        maximum: usize,
    ) -> Result<usize> {
        let value = self.read_argument(additional)?;
        if value > maximum as u64 {
            return Err(CodecError::LimitExceeded {
                limit,
                actual: usize::try_from(value).unwrap_or(usize::MAX),
                maximum,
            });
        }
        usize::try_from(value).map_err(|_| CodecError::IntegerOutOfRange)
    }

    fn check_limit(&self, limit: DecodeLimit, actual: usize, maximum: usize) -> Result<()> {
        if actual > maximum {
            Err(CodecError::LimitExceeded {
                limit,
                actual,
                maximum,
            })
        } else {
            Ok(())
        }
    }

    fn reserve_values(&mut self, additional: usize) -> Result<()> {
        // A CBOR value consumes at least one input byte. When the budget covers
        // the complete input, this const-generic branch is removed entirely.
        if !TRACK_VALUES {
            return Ok(());
        }
        let actual = self.values.saturating_add(additional);
        self.check_limit(
            DecodeLimit::TotalValues,
            actual,
            self.limits.max_total_values,
        )?;
        self.values = actual;
        Ok(())
    }

    fn account_payload(&mut self, len: usize) -> Result<()> {
        // Payload bytes are a subset of input bytes. When that makes cumulative
        // accounting redundant, this const-generic branch compiles away.
        if !TRACK_PAYLOAD {
            return Ok(());
        }
        let actual = self.payload_bytes.saturating_add(len);
        self.check_limit(
            DecodeLimit::TotalPayloadBytes,
            actual,
            self.limits.max_total_payload_bytes,
        )?;
        self.payload_bytes = actual;
        Ok(())
    }

    fn read_argument(&mut self, additional: u8) -> Result<u64> {
        match additional {
            0..=23 => Ok(additional as u64),
            24 => {
                let value = self.take_u8()? as u64;
                if value < 24 {
                    return Err(CodecError::NonShortestInteger);
                }
                Ok(value)
            }
            25 => {
                let value = u16::from_be_bytes(self.take_array()?);
                if value <= 0xff {
                    return Err(CodecError::NonShortestInteger);
                }
                Ok(value as u64)
            }
            26 => {
                let value = u32::from_be_bytes(self.take_array()?);
                if value <= 0xffff {
                    return Err(CodecError::NonShortestInteger);
                }
                Ok(value as u64)
            }
            27 => {
                let value = u64::from_be_bytes(self.take_array()?);
                if value <= 0xffff_ffff {
                    return Err(CodecError::NonShortestInteger);
                }
                Ok(value)
            }
            31 => Err(CodecError::IndefiniteLength),
            other => Err(CodecError::UnsupportedSimpleValue(other)),
        }
    }

    fn take_u8(&mut self) -> Result<u8> {
        let byte = *self
            .bytes
            .get(self.offset)
            .ok_or(CodecError::UnexpectedEof)?;
        self.offset += 1;
        Ok(byte)
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or(CodecError::UnexpectedEof)?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or(CodecError::UnexpectedEof)?;
        self.offset = end;
        Ok(bytes)
    }

    fn take_array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let bytes = self.take(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(bytes);
        Ok(out)
    }
}

fn try_vec_with_capacity<T>(capacity: usize, kind: AllocationKind) -> Result<Vec<T>> {
    let mut vec = Vec::new();
    vec.try_reserve_exact(capacity)
        .map_err(|_| CodecError::AllocationFailed {
            kind,
            requested: capacity,
        })?;
    Ok(vec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_integer_boundaries() {
        assert_eq!(encode(&CborValue::Int(23)).unwrap(), vec![0x17]);
        assert_eq!(encode(&CborValue::Int(24)).unwrap(), vec![0x18, 24]);
        assert_eq!(encode(&CborValue::Int(-1)).unwrap(), vec![0x20]);
    }

    #[test]
    fn rejects_non_shortest_integer() {
        assert!(matches!(
            decode(&[0x18, 0x17]),
            Err(CodecError::NonShortestInteger)
        ));
    }

    #[test]
    fn rejects_unordered_map_keys() {
        let bytes = [0xa2, 0x02, 0x00, 0x01, 0x00];
        assert!(matches!(
            decode(&bytes),
            Err(CodecError::DuplicateOrUnorderedMapKey)
        ));
    }

    #[test]
    fn bytes_inline_encodes_identically_to_bytes() {
        // Empty, sub-header, 16-byte id, and 32-byte hash all encode the same
        // as the heap-backed `Bytes` variant.
        for len in [0usize, 1, 23, 24, 16, 32] {
            let data: Vec<u8> = (0..len).map(|i| (i * 7 + 1) as u8).collect();
            assert_eq!(
                encode(&CborValue::bytes_inline(&data)).unwrap(),
                encode(&CborValue::Bytes(data.clone())).unwrap(),
                "inline encoding diverged at len {len}"
            );
            // The inline value round-trips its payload through `expect_bytes`.
            assert_eq!(
                expect_bytes(CborValue::bytes_inline(&data), "inline").unwrap(),
                data
            );
        }
    }

    #[test]
    fn bytes_inline_falls_back_to_heap_above_capacity() {
        let data: Vec<u8> = (0..BYTES_INLINE_CAP as u16 + 8).map(|i| i as u8).collect();
        assert!(matches!(
            CborValue::bytes_inline(&data),
            CborValue::Bytes(_)
        ));
        assert_eq!(
            encode(&CborValue::bytes_inline(&data)).unwrap(),
            encode(&CborValue::Bytes(data)).unwrap()
        );
        let forged = CborValue::BytesInline {
            buf: [0; BYTES_INLINE_CAP],
            len: BYTES_INLINE_CAP + 1,
        };
        let encode_result = std::panic::catch_unwind(|| encode(&forged));
        assert!(matches!(
            encode_result,
            Ok(Err(CodecError::InvalidShape("inline-byte-length")))
        ));
        let fragment_result = std::panic::catch_unwind(|| CanonicalFragment::encode(&forged));
        assert!(matches!(
            fragment_result,
            Ok(Err(CodecError::InvalidShape("inline-byte-length")))
        ));
        assert_eq!(
            expect_bytes(forged, "bytes"),
            Err(CodecError::InvalidShape("inline-byte-length"))
        );
    }

    #[test]
    fn fixed_artifact_profiles_cannot_be_raised_above_v1_ceilings() {
        assert_eq!(DecodeLimits::change(usize::MAX).max_input_bytes, MIB);
        let snap = DecodeLimits::snapshot(usize::MAX);
        assert_eq!(snap.max_input_bytes, 64 * MIB);
        assert_eq!(snap.max_byte_string_bytes, 64 * MIB);
        assert_eq!(snap.max_text_string_bytes, 16 * MIB);
        assert_eq!(snap, DecodeLimits::snapshot_wrapper(usize::MAX));
        assert_eq!(
            DecodeLimits::frame(2 * MIB).max_input_bytes,
            2 * MIB,
            "protocol frame size is negotiated rather than frozen"
        );
    }

    #[test]
    fn canonical_uvarint_round_trips_boundaries_and_advances_offset() {
        let cases: &[(u64, &[u8])] = &[
            (0, &[0x00]),
            (1, &[0x01]),
            (127, &[0x7f]),
            (128, &[0x80, 0x01]),
            (16_383, &[0xff, 0x7f]),
            (16_384, &[0x80, 0x80, 0x01]),
            (u32::MAX as u64, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
            (u32::MAX as u64 + 1, &[0x80, 0x80, 0x80, 0x80, 0x10]),
            (
                u64::MAX,
                &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01],
            ),
        ];

        let mut stream = Vec::new();
        for &(value, expected_bytes) in cases {
            assert_eq!(uvarint_len(value), expected_bytes.len(), "len for {value}");
            let mut single = Vec::new();
            encode_uvarint(value, &mut single);
            assert_eq!(single.as_slice(), expected_bytes, "bytes for {value}");
            let mut offset = 0;
            assert_eq!(decode_uvarint(&single, &mut offset), Ok(value));
            assert_eq!(offset, expected_bytes.len());
            if let Ok(expected_u32) = u32::try_from(value) {
                let mut offset_u32 = 0;
                assert_eq!(
                    decode_uvarint_u32(&single, &mut offset_u32),
                    Ok(expected_u32)
                );
                assert_eq!(offset_u32, expected_bytes.len());
            }
            encode_uvarint(value, &mut stream);
        }

        let mut cursor = 0;
        for &(expected, _) in cases {
            assert_eq!(decode_uvarint(&stream, &mut cursor), Ok(expected));
        }
        assert_eq!(cursor, stream.len());
    }

    #[test]
    fn canonical_uvarint_rejects_non_shortest_overflow_and_truncated_inputs() {
        for non_shortest in [
            &[0x80u8, 0x00][..],
            &[0x81, 0x00][..],
            &[0x80, 0x80, 0x00][..],
            &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00][..],
        ] {
            let mut offset = 0;
            assert_eq!(
                decode_uvarint(non_shortest, &mut offset),
                Err(CodecError::NonShortestInteger),
                "expected NonShortestInteger for {non_shortest:02x?}"
            );
            assert_eq!(offset, 0);
            let mut offset_u32 = 0;
            assert_eq!(
                decode_uvarint_u32(non_shortest, &mut offset_u32),
                Err(CodecError::NonShortestInteger),
                "expected NonShortestInteger (u32) for {non_shortest:02x?}"
            );
            assert_eq!(offset_u32, 0);
        }

        for overflow in [
            &[0x80u8, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02][..],
            &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x81][..],
            &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f][..],
        ] {
            let mut offset = 0;
            assert_eq!(
                decode_uvarint(overflow, &mut offset),
                Err(CodecError::IntegerOutOfRange),
                "expected IntegerOutOfRange for {overflow:02x?}"
            );
            assert_eq!(offset, 0);
        }

        let mut u32_overflow_bytes = Vec::new();
        encode_uvarint(u32::MAX as u64 + 1, &mut u32_overflow_bytes);
        let mut offset = 0;
        assert_eq!(
            decode_uvarint_u32(&u32_overflow_bytes, &mut offset),
            Err(CodecError::IntegerOutOfRange)
        );
        assert_eq!(offset, 0);

        for truncated in [
            &[][..],
            &[0x80u8][..],
            &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff][..],
        ] {
            let mut offset = 0;
            assert_eq!(
                decode_uvarint(truncated, &mut offset),
                Err(CodecError::UnexpectedEof),
                "expected UnexpectedEof for {truncated:02x?}"
            );
            assert_eq!(offset, 0);
        }
    }

    #[test]
    fn fallible_vector_allocation_preserves_capacity_and_rejects_overflow() {
        let mut bytes = try_vec_with_capacity::<u8>(4, AllocationKind::ByteString).unwrap();
        assert_eq!(bytes.capacity(), 4);
        bytes.extend_from_slice(&[1, 2, 3, 4]);
        assert_eq!(bytes, [1, 2, 3, 4]);
        assert_eq!(
            try_vec_with_capacity::<u8>(usize::MAX, AllocationKind::ByteString),
            Err(CodecError::AllocationFailed {
                kind: AllocationKind::ByteString,
                requested: usize::MAX,
            })
        );
        assert!(try_vec_with_capacity::<u8>(0, AllocationKind::ByteString)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn encode_into_matches_encode_byte_for_byte() {
        // A representative mix of every variant, including a nested map that
        // forces canonical key sorting on the shared encode path.
        let values = [
            CborValue::Null,
            CborValue::Bool(true),
            CborValue::Int(-1_000_000),
            CborValue::Int(u64::MAX as i128),
            CborValue::Bytes(vec![0, 1, 2, 3, 255]),
            CborValue::bytes_inline(&[9u8; 16]),
            CborValue::Text("anchor target\n".into()),
            CborValue::Array(vec![CborValue::Int(1), CborValue::Text("run".into())]),
            CborValue::Map(vec![
                (CborValue::Int(10), CborValue::Text("b".into())),
                (CborValue::Int(1), CborValue::Text("a".into())),
            ]),
        ];

        // A single reused buffer, cleared between items, must reproduce each
        // value's canonical bytes exactly as a fresh `encode` call does.
        let mut reused = Vec::new();
        for value in &values {
            let fresh = encode(value).unwrap();
            reused.clear();
            encode_into(value, &mut reused).unwrap();
            assert_eq!(reused, fresh, "encode_into diverged from encode");
            // The method form is equivalent to the free function.
            let mut via_method = Vec::new();
            value.encode_into(&mut via_method).unwrap();
            assert_eq!(via_method, fresh, "method encode_into diverged from encode");
        }

        // Appending several values into one buffer equals concatenating their
        // individual `encode` outputs: encode_into never touches prior bytes.
        let mut appended = Vec::new();
        let mut concatenated = Vec::new();
        for value in &values {
            encode_into(value, &mut appended).unwrap();
            concatenated.extend_from_slice(&encode(value).unwrap());
        }
        assert_eq!(appended, concatenated);
    }

    #[test]
    fn sorts_map_keys_by_encoded_bytes() {
        let value = CborValue::Map(vec![
            (CborValue::Int(10), CborValue::Text("b".into())),
            (CborValue::Int(1), CborValue::Text("a".into())),
        ]);
        assert_eq!(
            encode(&value).unwrap(),
            vec![0xa2, 0x01, 0x61, b'a', 0x0a, 0x61, b'b']
        );
    }

    #[test]
    fn bounded_decode_reports_every_limit_with_actual_and_maximum() {
        let cases = [
            (
                vec![0xf6],
                DecodeLimits {
                    max_input_bytes: 0,
                    ..DecodeLimits::default()
                },
                DecodeLimit::InputBytes,
                1,
                0,
            ),
            (
                vec![0x81, 0x81, 0xf6],
                DecodeLimits {
                    max_depth: 2,
                    ..DecodeLimits::default()
                },
                DecodeLimit::NestingDepth,
                3,
                2,
            ),
            (
                vec![0x82, 0xf6, 0xf6],
                DecodeLimits {
                    max_total_values: 2,
                    ..DecodeLimits::default()
                },
                DecodeLimit::TotalValues,
                3,
                2,
            ),
            (
                vec![0x82, 0xf6, 0xf6],
                DecodeLimits {
                    max_array_entries: 1,
                    ..DecodeLimits::default()
                },
                DecodeLimit::ArrayEntries,
                2,
                1,
            ),
            (
                vec![0xa1, 0x00, 0x00],
                DecodeLimits {
                    max_map_entries: 0,
                    ..DecodeLimits::default()
                },
                DecodeLimit::MapEntries,
                1,
                0,
            ),
            (
                vec![0x42, 1, 2],
                DecodeLimits {
                    max_byte_string_bytes: 1,
                    ..DecodeLimits::default()
                },
                DecodeLimit::ByteStringBytes,
                2,
                1,
            ),
            (
                vec![0x62, b'a', b'b'],
                DecodeLimits {
                    max_text_string_bytes: 1,
                    ..DecodeLimits::default()
                },
                DecodeLimit::TextStringBytes,
                2,
                1,
            ),
            (
                vec![0x82, 0x41, 1, 0x41, 2],
                DecodeLimits {
                    max_total_payload_bytes: 1,
                    ..DecodeLimits::default()
                },
                DecodeLimit::TotalPayloadBytes,
                2,
                1,
            ),
        ];

        for (bytes, limits, expected_limit, actual, maximum) in cases {
            assert_eq!(
                decode_with_limits(&bytes, limits),
                Err(CodecError::LimitExceeded {
                    limit: expected_limit,
                    actual,
                    maximum,
                })
            );
        }
    }

    #[test]
    fn huge_declared_container_lengths_fail_before_allocation() {
        let huge_array = [0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        let huge_map = [0xbb, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        assert!(matches!(
            decode_with_limits(&huge_array, DecodeLimits::default()),
            Err(CodecError::LimitExceeded {
                limit: DecodeLimit::ArrayEntries,
                ..
            })
        ));
        assert!(matches!(
            decode_with_limits(&huge_map, DecodeLimits::default()),
            Err(CodecError::LimitExceeded {
                limit: DecodeLimit::MapEntries,
                ..
            })
        ));
    }

    #[test]
    fn exact_decode_boundaries_pass() {
        let bytes = [0x82, 0x41, 1, 0x61, b'a'];
        let limits = DecodeLimits {
            max_input_bytes: bytes.len(),
            max_depth: 2,
            max_total_values: 3,
            max_array_entries: 2,
            max_map_entries: 0,
            max_byte_string_bytes: 1,
            max_text_string_bytes: 1,
            max_total_payload_bytes: 2,
        };
        assert_eq!(
            decode_canonical_with_limits(&bytes, limits).unwrap(),
            CborValue::Array(vec![CborValue::Bytes(vec![1]), CborValue::Text("a".into())])
        );
    }

    #[test]
    fn canonical_fragment_is_validated_and_splices_identical_bytes() {
        let value = CborValue::Array(vec![CborValue::Int(1), CborValue::Text("x".into())]);
        let bytes = encode(&value).unwrap();
        let encoded_fragment = CanonicalFragment::encode(&value).unwrap();
        let parsed_fragment = CanonicalFragment::parse(&bytes, DecodeLimits::default()).unwrap();
        assert_eq!(encoded_fragment.as_bytes(), bytes);
        assert_eq!(parsed_fragment.as_bytes(), bytes);
        assert_eq!(
            encode(&CborValue::Array(vec![CborValue::Preencoded(Arc::new(
                parsed_fragment
            ))]))
            .unwrap(),
            [vec![0x81], bytes].concat()
        );
        assert!(matches!(
            CanonicalFragment::parse(&[0x18, 0x17], DecodeLimits::default()),
            Err(CodecError::NonShortestInteger)
        ));
        assert!(matches!(
            CanonicalFragment::parse(&[0xf6, 0xf6], DecodeLimits::default()),
            Err(CodecError::TrailingBytes)
        ));
    }

    #[test]
    fn bytes_shared_encodes_identically_to_owned_bytes() {
        for payload_len in [0usize, 1, 23, 24, 255, 256, 65_535, 65_536] {
            let payload_value = CborValue::Bytes(vec![0x2a; payload_len]);
            let fragment = Arc::new(CanonicalFragment::encode(&payload_value).unwrap());
            let shared = CborValue::BytesShared(Arc::clone(&fragment));
            let owned = CborValue::Bytes(fragment.as_bytes().to_vec());
            assert_eq!(encode(&shared).unwrap(), encode(&owned).unwrap());
            assert_eq!(
                encode(&CborValue::Array(vec![shared])).unwrap(),
                encode(&CborValue::Array(vec![owned])).unwrap()
            );
        }
    }

    #[test]
    fn encoded_size_matches_encode_for_every_variant_and_boundary() {
        let fragment = Arc::new(
            CanonicalFragment::encode(&CborValue::Array(vec![
                CborValue::Int(7),
                CborValue::Text("frag".into()),
            ]))
            .unwrap(),
        );
        let boundary_ints = [
            0i128,
            23,
            24,
            255,
            256,
            65_535,
            65_536,
            4_294_967_295,
            4_294_967_296,
            i128::from(u64::MAX),
            -1,
            -24,
            -25,
            -256,
            -257,
            -65_536,
            -65_537,
            -4_294_967_296,
            -4_294_967_297,
        ];
        let mut values: Vec<CborValue> = boundary_ints.into_iter().map(CborValue::Int).collect();
        values.extend([
            CborValue::Null,
            CborValue::Bool(false),
            CborValue::Bool(true),
            CborValue::Bytes(vec![9; 24]),
            CborValue::bytes_inline(&[1, 2, 3]),
            CborValue::BytesShared(Arc::clone(&fragment)),
            CborValue::Text("size".into()),
            CborValue::Text("s".repeat(300)),
            CborValue::Preencoded(Arc::clone(&fragment)),
            CborValue::Array(vec![
                CborValue::Int(1),
                CborValue::Preencoded(Arc::clone(&fragment)),
                CborValue::BytesShared(Arc::clone(&fragment)),
            ]),
            canonical_map(vec![
                (CborValue::Text("a".into()), CborValue::Int(300)),
                (
                    CborValue::Text("b".into()),
                    CborValue::BytesShared(Arc::clone(&fragment)),
                ),
            ])
            .unwrap(),
        ]);
        for value in &values {
            assert_eq!(
                encoded_size(value),
                encode(value).unwrap().len(),
                "encoded_size must equal encode length for {value:?}"
            );
        }
        let composite = CborValue::Array(values);
        assert_eq!(encoded_size(&composite), encode(&composite).unwrap().len());
        let fragment_encode = CanonicalFragment::encode(&composite).unwrap();
        assert_eq!(fragment_encode.as_bytes().len(), encoded_size(&composite));
        let fragment_exact = CanonicalFragment::encode_exact(&composite).unwrap();
        assert_eq!(fragment_exact.as_bytes(), fragment_encode.as_bytes());
    }

    #[test]
    fn tracked_codec_seeds_are_panic_free_and_canonical_successes_are_identical() {
        let seeds = [
            (
                "huge-array",
                include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/huge-array.hex"),
                DecodeLimits::default(),
            ),
            (
                "huge-map",
                include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/huge-map.hex"),
                DecodeLimits::default(),
            ),
            (
                "depth",
                include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/depth.hex"),
                DecodeLimits {
                    max_depth: 4,
                    ..DecodeLimits::default()
                },
            ),
            (
                "breadth",
                include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/breadth.hex"),
                DecodeLimits {
                    max_total_values: 4,
                    ..DecodeLimits::default()
                },
            ),
            (
                "invalid-utf8",
                include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/invalid-utf8.hex"),
                DecodeLimits::default(),
            ),
            (
                "non-shortest",
                include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/non-shortest.hex"),
                DecodeLimits::default(),
            ),
            (
                "unordered-map",
                include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/unordered-map.hex"),
                DecodeLimits::default(),
            ),
            (
                "trailing",
                include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/trailing.hex"),
                DecodeLimits::default(),
            ),
        ];

        for (name, hex, limits) in seeds {
            let bytes = decode_hex(hex.trim());
            let result = std::panic::catch_unwind(|| decode_canonical_with_limits(&bytes, limits));
            assert!(result.is_ok(), "seed {name} panicked");
            assert!(result.unwrap().is_err(), "seed {name} decoded successfully");
        }

        let canonical = decode_hex(
            include_str!("../../../../tests/conformance/fuzz-seeds/cbor-v1/canonical-map.hex")
                .trim(),
        );
        let value = std::panic::catch_unwind(|| decode_canonical(&canonical))
            .expect("canonical seed must not panic")
            .expect("canonical seed must decode");
        assert_eq!(encode(&value).unwrap(), canonical);
    }

    /// RM4.6 P4: `cbor_value_count` is the count of `DecodeLimits::max_total_values`. For every
    /// sample the decode succeeds with exactly that many values allowed and fails with `TotalValues`
    /// with one fewer, so the budget accounting of the runtime and the admission of a snapshot count
    /// the same values.
    #[test]
    fn cbor_value_count_equals_the_count_of_the_decode_profile() {
        use CborValue::{Array, Bool, Bytes, Int, Map, Null, Text};
        let samples: Vec<(CborValue, usize)> = vec![
            (Null, 1),
            (Int(300), 1),
            (Bytes(vec![1, 2, 3]), 1),
            (Text("abc".into()), 1),
            (Array(vec![]), 1),
            (Array(vec![Int(1), Int(2), Int(3)]), 4),
            (Map(vec![]), 1),
            (Map(vec![(Int(1), Bool(true))]), 3),
            (
                Array(vec![
                    Map(vec![(Text("a".into()), Array(vec![Null, Null]))]),
                    Array(vec![Array(vec![Int(1)])]),
                ]),
                // The root, its two items, the map's key and value, the value's two items, the
                // inner array, and its item.
                1 + 2 + 2 + 2 + 1 + 1,
            ),
        ];
        for (value, expected) in samples {
            let bytes = encode(&value).unwrap();
            assert_eq!(cbor_value_count(&bytes).unwrap(), expected, "{value:?}");
            let allowed = |max_total_values| DecodeLimits {
                max_total_values,
                ..DecodeLimits::default()
            };
            assert!(
                decode_with_limits(&bytes, allowed(expected)).is_ok(),
                "{value:?} decodes with {expected} values allowed"
            );
            if expected > 1 {
                assert!(
                    matches!(
                        decode_with_limits(&bytes, allowed(expected - 1)),
                        Err(CodecError::LimitExceeded {
                            limit: DecodeLimit::TotalValues,
                            ..
                        })
                    ),
                    "{value:?} is refused with {} values allowed",
                    expected - 1
                );
            }
        }
        assert!(matches!(
            cbor_value_count(&[0x82, 0xf6]),
            Err(CodecError::UnexpectedEof)
        ));
        assert!(matches!(
            cbor_value_count(&[0xf6, 0xf6]),
            Err(CodecError::TrailingBytes)
        ));
    }

    #[test]
    fn cbor_value_count_lifts_input_payload_and_container_ceilings_while_preserving_depth_cap() {
        // > 262,144 array entries (snapshot DecodeLimit::ArrayEntries)
        let mut wide_array = Vec::with_capacity(5 + 300_000);
        encode_canonical_header(4, 300_000, &mut wide_array);
        wide_array.resize(wide_array.len() + 300_000, 0xf6);
        assert_eq!(cbor_value_count(&wide_array), Ok(300_001));

        // > 65,536 map entries (snapshot DecodeLimit::MapEntries)
        let mut wide_map = Vec::with_capacity(5 + 70_000 * 6);
        encode_canonical_header(5, 70_000, &mut wide_map);
        for key in 0..70_000u64 {
            encode_canonical_header(0, key, &mut wide_map);
            wide_map.push(0xf6);
        }
        assert_eq!(cbor_value_count(&wide_map), Ok(1 + 70_000 * 2));

        // > 16 MiB text string (snapshot DecodeLimit::TextStringBytes)
        let big_tstr_len = 16 * MIB + 1;
        let mut big_tstr = Vec::with_capacity(5 + big_tstr_len);
        encode_canonical_header(3, big_tstr_len as u64, &mut big_tstr);
        big_tstr.resize(big_tstr.len() + big_tstr_len, b'a');
        assert_eq!(cbor_value_count(&big_tstr), Ok(1));
        drop(big_tstr);

        // > 64 MiB byte string + input (snapshot DecodeLimit::InputBytes / ByteStringBytes / TotalPayloadBytes)
        let big_bstr_len = 64 * MIB + 1;
        let mut big_bstr = Vec::with_capacity(5 + big_bstr_len);
        encode_canonical_header(2, big_bstr_len as u64, &mut big_bstr);
        big_bstr.resize(big_bstr.len() + big_bstr_len, 0u8);
        assert_eq!(cbor_value_count(&big_bstr), Ok(1));
        drop(big_bstr);

        // Nesting depth cap (64) remains enforced.
        let mut too_deep = vec![0x81u8; 64];
        too_deep.push(0xf6);
        assert_eq!(
            cbor_value_count(&too_deep),
            Err(CodecError::LimitExceeded {
                limit: DecodeLimit::NestingDepth,
                actual: 65,
                maximum: 64,
            })
        );
    }

    #[test]
    fn canonical_map_and_encode_preserve_rfc8949_order_across_mixed_key_types() {
        let long_23 = "z".repeat(23);
        let long_24 = "a".repeat(24);
        let long_256 = "b".repeat(256);
        let mixed_entries = vec![
            (CborValue::Null, CborValue::Int(100)),
            (CborValue::Bool(true), CborValue::Int(101)),
            (CborValue::Bool(false), CborValue::Int(102)),
            (
                CborValue::Map(vec![(CborValue::Int(0), CborValue::Int(1))]),
                CborValue::Int(103),
            ),
            (CborValue::Map(vec![]), CborValue::Int(104)),
            (
                CborValue::Array(vec![CborValue::Int(1)]),
                CborValue::Int(105),
            ),
            (CborValue::Array(vec![]), CborValue::Int(106)),
            (CborValue::Text(long_256.clone()), CborValue::Int(107)),
            (CborValue::Text(long_24.clone()), CborValue::Int(108)),
            (CborValue::Text(long_23.clone()), CborValue::Int(109)),
            (CborValue::Text("😀".into()), CborValue::Int(110)),
            (CborValue::Text("é".into()), CborValue::Int(111)),
            (CborValue::Text("aa".into()), CborValue::Int(112)),
            (CborValue::Text("b".into()), CborValue::Int(113)),
            (CborValue::Text("a".into()), CborValue::Int(114)),
            (CborValue::Text(String::new()), CborValue::Int(115)),
            (CborValue::Bytes(vec![0x01, 0x00]), CborValue::Int(116)),
            (CborValue::Bytes(vec![0xff]), CborValue::Int(117)),
            (CborValue::Bytes(vec![]), CborValue::Int(118)),
            (CborValue::Int(-257), CborValue::Int(119)),
            (CborValue::Int(-25), CborValue::Int(120)),
            (CborValue::Int(-24), CborValue::Int(121)),
            (CborValue::Int(-1), CborValue::Int(122)),
            (CborValue::Int(256), CborValue::Int(123)),
            (CborValue::Int(24), CborValue::Int(124)),
            (CborValue::Int(23), CborValue::Int(125)),
            (CborValue::Int(0), CborValue::Int(126)),
        ];

        // Compute the reference RFC 8949 bytewise key order independently.
        let mut expected_pairs: Vec<(Vec<u8>, CborValue, CborValue)> = mixed_entries
            .iter()
            .map(|(k, v)| (encode(k).unwrap(), k.clone(), v.clone()))
            .collect();
        expected_pairs.sort_by(|a, b| a.0.cmp(&b.0));
        let expected_keys: Vec<CborValue> =
            expected_pairs.iter().map(|(_, k, _)| k.clone()).collect();

        let canonical = canonical_map(mixed_entries.clone()).unwrap();
        let encoded_from_canonical = encode(&canonical).unwrap();
        let encoded_from_unsorted = encode(&CborValue::Map(mixed_entries)).unwrap();
        assert_eq!(encoded_from_canonical, encoded_from_unsorted);
        assert_eq!(encoded_size(&canonical), encoded_from_canonical.len());

        let decoded = decode_canonical(&encoded_from_canonical).unwrap();
        assert_eq!(decoded, canonical);
        let CborValue::Map(decoded_entries) = decoded else {
            panic!("expected decoded map");
        };
        let actual_keys: Vec<CborValue> = decoded_entries.into_iter().map(|(k, _)| k).collect();
        assert_eq!(actual_keys, expected_keys);

        // Pure text-key maps across CBOR length-header bucket boundaries (0, 1, 23, 24, 255, 256).
        let text_keys = [
            "a".repeat(256),
            "z".repeat(255),
            "a".repeat(24),
            "z".repeat(23),
            "😀".into(),
            "é".into(),
            "bb".into(),
            "aa".into(),
            "b".into(),
            "a".into(),
            String::new(),
        ];
        let text_entries: Vec<(CborValue, CborValue)> = text_keys
            .iter()
            .enumerate()
            .map(|(idx, key)| (CborValue::Text(key.clone()), CborValue::Int(idx as i128)))
            .collect();
        let text_canonical = canonical_map(text_entries.clone()).unwrap();
        let text_bytes_from_canonical = encode(&text_canonical).unwrap();
        let text_bytes_from_unsorted = encode(&CborValue::Map(text_entries)).unwrap();
        assert_eq!(text_bytes_from_canonical, text_bytes_from_unsorted);
        assert_eq!(
            decode_canonical(&text_bytes_from_canonical).unwrap(),
            text_canonical
        );
    }

    #[test]
    fn canonical_map_and_encode_reject_duplicate_and_invalid_keys() {
        // Duplicate text keys (adjacent and non-adjacent).
        for pairs in [
            vec![
                (CborValue::Text("a".into()), CborValue::Int(1)),
                (CborValue::Text("a".into()), CborValue::Int(2)),
            ],
            vec![
                (CborValue::Text("b".into()), CborValue::Int(1)),
                (CborValue::Text("a".into()), CborValue::Int(2)),
                (CborValue::Text("b".into()), CborValue::Int(3)),
            ],
            // Duplicate mixed-type keys.
            vec![
                (CborValue::Int(-1), CborValue::Int(1)),
                (CborValue::Text("k".into()), CborValue::Int(2)),
                (CborValue::Int(-1), CborValue::Int(3)),
            ],
            // Equivalent byte representations: Bytes vs BytesInline.
            vec![
                (CborValue::Bytes(vec![1, 2, 3]), CborValue::Int(1)),
                (CborValue::bytes_inline(&[1, 2, 3]), CborValue::Int(2)),
            ],
            // Equivalent Preencoded vs Text key.
            vec![
                (
                    CborValue::Preencoded(Arc::new(
                        CanonicalFragment::encode(&CborValue::Text("dup".into())).unwrap(),
                    )),
                    CborValue::Int(1),
                ),
                (CborValue::Text("dup".into()), CborValue::Int(2)),
            ],
        ] {
            assert_eq!(
                canonical_map(pairs.clone()),
                Err(CodecError::DuplicateOrUnorderedMapKey)
            );
            assert_eq!(
                encode(&CborValue::Map(pairs)),
                Err(CodecError::DuplicateOrUnorderedMapKey)
            );
        }

        // Single-entry and multi-entry invalid keys fail with the exact encoding error.
        let out_of_range = CborValue::Int(i128::MAX);
        assert_eq!(
            canonical_map([(out_of_range.clone(), CborValue::Null)]),
            Err(CodecError::IntegerOutOfRange)
        );
        assert_eq!(
            encode(&CborValue::Map(vec![(
                out_of_range.clone(),
                CborValue::Null
            )])),
            Err(CodecError::IntegerOutOfRange)
        );
        assert_eq!(
            encode(&CborValue::Map(vec![
                (CborValue::Int(1), CborValue::Null),
                (CborValue::Int(1), CborValue::Null),
                (out_of_range, CborValue::Null),
            ])),
            Err(CodecError::IntegerOutOfRange)
        );
    }

    #[test]
    fn version_summary_limits_accept_20000_actors_while_frame_limits_stay_unchanged() {
        let actor_count = 20_000usize;
        let mut actor_max = Vec::with_capacity(actor_count);
        for i in 0..actor_count {
            let mut id = [0u8; 16];
            id[8..].copy_from_slice(&(i as u64 + 1).to_be_bytes());
            actor_max.push(CborValue::Array(vec![
                CborValue::Bytes(id.to_vec()),
                CborValue::Int(i128::from((i as u64) + 1)),
            ]));
        }
        // Shape matching sync-protocol-frame VersionSummary payload: [heads, actor_max].
        let summary = CborValue::Array(vec![
            CborValue::Array(vec![CborValue::Bytes(vec![7u8; 32])]),
            CborValue::Array(actor_max),
        ]);
        let bytes = encode(&summary).unwrap();

        // DecodeLimits::frame stays strictly at 16,384 array entries (preserving limit goldens).
        assert_eq!(
            decode_canonical_with_limits(&bytes, DecodeLimits::frame(8 * MIB)),
            Err(CodecError::LimitExceeded {
                limit: DecodeLimit::ArrayEntries,
                actual: actor_count,
                maximum: 16_384,
            })
        );

        // DecodeLimits::version_summary admits 20,000 actors cleanly.
        let decoded =
            decode_canonical_with_limits(&bytes, DecodeLimits::version_summary(8 * MIB)).unwrap();
        assert_eq!(decoded, summary);

        // Nesting depth stays tightened to 16.
        let mut deep = CborValue::Null;
        for _ in 0..17 {
            deep = CborValue::Array(vec![deep]);
        }
        let deep_bytes = encode(&deep).unwrap();
        assert_eq!(
            decode_canonical_with_limits(&deep_bytes, DecodeLimits::version_summary(MIB)),
            Err(CodecError::LimitExceeded {
                limit: DecodeLimit::NestingDepth,
                actual: 17,
                maximum: 16,
            })
        );
    }

    fn decode_hex(hex: &str) -> Vec<u8> {
        assert_eq!(hex.len() % 2, 0);
        (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect()
    }
}
