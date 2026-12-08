//! Provider-agnostic JWT Room Ticket verification and WebSocket upgrade
//! credential extraction (SPEC-013 / SPEC-008).

use std::collections::HashSet;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use collab_types::{AuthoringPrivileges, DocumentId, ScopeId};
use ring::hmac;
use ring::signature::{self, Ed25519KeyPair, UnparsedPublicKey};
use serde_json::{Map, Value};
use tokio_tungstenite::tungstenite::handshake::server::Request;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, SEC_WEBSOCKET_PROTOCOL};

pub const ARCANINE_WS_SUBPROTOCOL: &str = "arcanine.v4";
pub const ARCANINE_TICKET_SUBPROTOCOL_PREFIX: &str = "arcanine.ticket.";
pub const DEFAULT_CLOCK_SKEW_SECS: u64 = 30;
pub const MAX_CLOCK_SKEW_SECS: u64 = 3600;
pub const MAX_TICKET_JWT_BYTES: usize = 8192;
pub const MAX_SUBJECT_BYTES: usize = 256;
pub const MAX_TOKEN_ID_BYTES: usize = 128;
pub const MIN_HS256_SECRET_BYTES: usize = 32;
const MAX_JSON_NESTING_DEPTH: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TicketAlgorithm {
    EdDsa,
    Hs256,
}

impl TicketAlgorithm {
    pub const fn as_jwt_alg(self) -> &'static str {
        match self {
            Self::EdDsa => "EdDSA",
            Self::Hs256 => "HS256",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct VerificationKey {
    pub kid: Option<String>,
    pub algorithm: TicketAlgorithm,
    key_bytes: Vec<u8>,
}

impl fmt::Debug for VerificationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerificationKey")
            .field("kid", &self.kid)
            .field("algorithm", &self.algorithm)
            .field(
                "key_bytes",
                &format!("<redacted: {} bytes>", self.key_bytes.len()),
            )
            .finish()
    }
}

fn validate_kid(kid: &Option<String>) -> Result<(), AuthError> {
    if let Some(id) = kid {
        if id.is_empty()
            || id.len() > MAX_TOKEN_ID_BYTES
            || id.bytes().any(|b| b.is_ascii_control())
        {
            return Err(AuthError::InvalidKey("invalid key id"));
        }
    }
    Ok(())
}

impl VerificationKey {
    pub fn ed25519(kid: Option<String>, public_key_bytes: Vec<u8>) -> Result<Self, AuthError> {
        validate_kid(&kid)?;
        if public_key_bytes.len() != 32 {
            return Err(AuthError::InvalidKey(
                "Ed25519 public key must be exactly 32 bytes",
            ));
        }
        Ok(Self {
            kid,
            algorithm: TicketAlgorithm::EdDsa,
            key_bytes: public_key_bytes,
        })
    }

    pub fn hs256(kid: Option<String>, secret_bytes: Vec<u8>) -> Result<Self, AuthError> {
        validate_kid(&kid)?;
        if secret_bytes.len() < MIN_HS256_SECRET_BYTES {
            return Err(AuthError::InvalidKey(
                "HS256 secret must be at least 32 bytes",
            ));
        }
        Ok(Self {
            kid,
            algorithm: TicketAlgorithm::Hs256,
            key_bytes: secret_bytes,
        })
    }

    pub fn key_len(&self) -> usize {
        self.key_bytes.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TicketPermissions {
    pub read: bool,
    pub write: bool,
    pub comment: bool,
    pub seal: bool,
    pub presence: bool,
    pub structural: bool,
}

impl TicketPermissions {
    pub fn from_strings<'a, I>(perms: I) -> Result<Self, AuthError>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut out = Self::default();
        let mut count = 0usize;
        for perm in perms {
            match perm {
                "read" => out.read = true,
                "write" => out.write = true,
                "comment" => out.comment = true,
                "seal" => out.seal = true,
                "presence" => out.presence = true,
                "structural" => out.structural = true,
                _ => return Err(AuthError::InvalidClaim("perms")),
            }
            count += 1;
        }
        if count == 0 {
            return Err(AuthError::InvalidClaim("perms"));
        }
        Ok(out)
    }

    pub fn to_strings(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.read {
            out.push("read");
        }
        if self.write {
            out.push("write");
        }
        if self.comment {
            out.push("comment");
        }
        if self.seal {
            out.push("seal");
        }
        if self.presence {
            out.push("presence");
        }
        if self.structural {
            out.push("structural");
        }
        out
    }

    pub fn allows_presence(self) -> bool {
        self.presence || self.write
    }

    /// Whether this ticket grants structural authoring privileges (`SPEC-013` / `ADR-0027`).
    ///
    /// Unlike `presence`, `write` never implies `structural`: only an explicit `"structural"`
    /// permission grants structural privilege.
    pub fn allows_structural(self) -> bool {
        self.structural
    }

    /// Converts these ticket permissions into runtime [`AuthoringPrivileges`].
    pub fn authoring_privileges(self) -> AuthoringPrivileges {
        AuthoringPrivileges {
            structural: self.allows_structural(),
        }
    }
}

/// Maximum UTF-8 byte length of a Room Ticket `origin` claim (`ADR-0031` EG2).
pub const MAX_ORIGIN_BYTES: usize = 128;
/// Maximum number of entries in a Room Ticket `allowed_origins` claim (`ADR-0031` EG2).
pub const MAX_ALLOWED_ORIGINS: usize = 32;
/// Maximum number of explicit document IDs in a Room Ticket `feed_scope` array (`ADR-0031` G1).
pub const MAX_FEED_SCOPE_DOCS: usize = 10_000;

/// Multi-document feed authorization scope on a Room Ticket (`ADR-0031` G1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedScope {
    /// Authorized to stream events across all documents hosted by this relay (`"*"`).
    All,
    /// Authorized to stream events only for these specific document IDs (1..=10,000).
    Documents(Vec<DocumentId>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomTicketClaims {
    pub subject: String,
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub permissions: TicketPermissions,
    pub expires_at: u64,
    pub not_before: Option<u64>,
    pub issued_at: Option<u64>,
    pub issuer: Option<String>,
    pub audience: Option<String>,
    pub token_id: Option<String>,
    /// Optional human/end-user principal this service writer acts on behalf of (`ADR-0031` EG2).
    pub acting_for: Option<String>,
    /// Optional exact required `ChangeMetadata.origin` (`ADR-0031` EG2).
    pub origin: Option<String>,
    /// Optional allowlist of `ChangeMetadata.origin` values (`ADR-0031` EG2).
    pub allowed_origins: Option<Vec<String>>,
    /// Optional multi-document feed scope (`"*"` or explicit doc list) (`ADR-0031` G1).
    pub feed_scope: Option<FeedScope>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedTicket {
    pub subject: String,
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub permissions: TicketPermissions,
    pub expires_at: u64,
    pub token_id: Option<String>,
    pub acting_for: Option<String>,
    pub origin: Option<String>,
    pub allowed_origins: Option<Vec<String>>,
    pub feed_scope: Option<FeedScope>,
}

impl AuthenticatedTicket {
    pub fn is_expired_at(&self, now_unix_secs: u64, clock_skew_secs: u64) -> bool {
        now_unix_secs > self.expires_at.saturating_add(clock_skew_secs)
    }

    /// Returns `true` when this ticket binds a non-zero `(document_id, scope_id)` room target.
    pub fn is_room_bound(&self) -> bool {
        self.document_id != DocumentId::from_bytes([0; 16])
            && self.scope_id != ScopeId::from_bytes([0; 16])
    }

    /// Returns `true` when this ticket authorizes `MultiFeedSubscribe` (`ADR-0031` G1).
    pub fn allows_multi_feed(&self) -> bool {
        self.permissions.read && self.feed_scope.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    MissingTicket,
    ConflictingTickets,
    MalformedHeader(&'static str),
    TokenTooLarge,
    MalformedJwt(&'static str),
    UnsupportedAlgorithm,
    UnsupportedType,
    UnknownKeyId,
    InvalidSignature,
    InvalidClaim(&'static str),
    TokenExpired,
    TokenNotYetValid,
    InvalidIssuer,
    InvalidAudience,
    InvalidKey(&'static str),
    InvalidKeyring(&'static str),
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTicket => f.write_str("missing room ticket"),
            Self::ConflictingTickets => f.write_str("conflicting room tickets"),
            Self::MalformedHeader(h) => write!(f, "malformed {h} header"),
            Self::TokenTooLarge => f.write_str("room ticket exceeds maximum size"),
            Self::MalformedJwt(reason) => write!(f, "malformed room ticket jwt: {reason}"),
            Self::UnsupportedAlgorithm => f.write_str("unsupported room ticket algorithm"),
            Self::UnsupportedType => f.write_str("unsupported room ticket type"),
            Self::UnknownKeyId => f.write_str("unknown room ticket key id"),
            Self::InvalidSignature => f.write_str("invalid room ticket signature"),
            Self::InvalidClaim(claim) => write!(f, "invalid room ticket claim: {claim}"),
            Self::TokenExpired => f.write_str("room ticket has expired"),
            Self::TokenNotYetValid => f.write_str("room ticket is not yet valid"),
            Self::InvalidIssuer => f.write_str("room ticket issuer mismatch"),
            Self::InvalidAudience => f.write_str("room ticket audience mismatch"),
            Self::InvalidKey(reason) => write!(f, "invalid verification key: {reason}"),
            Self::InvalidKeyring(reason) => write!(f, "invalid verification keyring: {reason}"),
        }
    }
}

impl std::error::Error for AuthError {}

#[derive(Debug, Clone)]
pub struct RoomTicketVerifier {
    keys: Vec<VerificationKey>,
    issuer: Option<String>,
    audience: Option<String>,
    clock_skew_secs: u64,
}

fn ensure_unique_kids(keys: &[VerificationKey]) -> Result<(), AuthError> {
    let mut seen: HashSet<(TicketAlgorithm, &str)> = HashSet::new();
    for key in keys {
        if let Some(ref kid) = key.kid {
            if !seen.insert((key.algorithm, kid.as_str())) {
                return Err(AuthError::InvalidKeyring(
                    "duplicate kid for verification algorithm",
                ));
            }
        }
    }
    Ok(())
}

struct JsonDuplicateKeyScanner<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonDuplicateKeyScanner<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn scan_string_raw(&mut self) -> Result<&'a str, ()> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(());
        }
        let start = self.pos;
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\\' => {
                    self.pos += 2;
                    if self.pos > self.bytes.len() {
                        return Err(());
                    }
                }
                b'"' => {
                    self.pos += 1;
                    return Ok(&self.src[start..self.pos]);
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        Err(())
    }

    fn scan_value(&mut self) -> Result<(), ()> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b'{') => self.scan_object(),
            Some(b'[') => self.scan_array(),
            Some(b'"') => self.scan_string_raw().map(|_| ()),
            Some(_) => {
                while self.pos < self.bytes.len()
                    && !matches!(
                        self.bytes[self.pos],
                        b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n'
                    )
                {
                    self.pos += 1;
                }
                Ok(())
            }
            None => Err(()),
        }
    }

    fn scan_object(&mut self) -> Result<(), ()> {
        self.depth += 1;
        if self.depth > MAX_JSON_NESTING_DEPTH {
            return Err(());
        }
        self.pos += 1;
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(());
        }
        let mut seen = HashSet::new();
        loop {
            self.skip_ws();
            let raw_key = self.scan_string_raw()?;
            let key: String = serde_json::from_str(raw_key).map_err(|_| ())?;
            if !seen.insert(key) {
                return Err(());
            }
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(());
            }
            self.pos += 1;
            self.scan_value()?;
            self.skip_ws();
            match self.bytes.get(self.pos).copied() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(()),
            }
        }
        self.depth -= 1;
        Ok(())
    }

    fn scan_array(&mut self) -> Result<(), ()> {
        self.depth += 1;
        if self.depth > MAX_JSON_NESTING_DEPTH {
            return Err(());
        }
        self.pos += 1;
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(());
        }
        loop {
            self.scan_value()?;
            self.skip_ws();
            match self.bytes.get(self.pos).copied() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(()),
            }
        }
        self.depth -= 1;
        Ok(())
    }
}

fn ensure_no_duplicate_json_keys(src: &str) -> Result<(), ()> {
    let mut scanner = JsonDuplicateKeyScanner::new(src);
    scanner.scan_value()?;
    scanner.skip_ws();
    if scanner.pos != scanner.bytes.len() {
        return Err(());
    }
    Ok(())
}

impl RoomTicketVerifier {
    pub fn new(keys: Vec<VerificationKey>) -> Result<Self, AuthError> {
        if keys.is_empty() {
            return Err(AuthError::InvalidKeyring(
                "at least one verification key is required",
            ));
        }
        ensure_unique_kids(&keys)?;
        Ok(Self {
            keys,
            issuer: None,
            audience: None,
            clock_skew_secs: DEFAULT_CLOCK_SKEW_SECS,
        })
    }

    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    pub fn with_audience(mut self, audience: impl Into<String>) -> Self {
        self.audience = Some(audience.into());
        self
    }

    pub fn with_clock_skew_secs(mut self, clock_skew_secs: u64) -> Result<Self, AuthError> {
        if clock_skew_secs > MAX_CLOCK_SKEW_SECS {
            return Err(AuthError::InvalidKeyring(
                "clock_skew_secs exceeds maximum allowed (3600)",
            ));
        }
        self.clock_skew_secs = clock_skew_secs;
        Ok(self)
    }

    pub fn add_keys(
        &mut self,
        keys: impl IntoIterator<Item = VerificationKey>,
    ) -> Result<(), AuthError> {
        let mut merged = self.keys.clone();
        merged.extend(keys);
        ensure_unique_kids(&merged)?;
        self.keys = merged;
        Ok(())
    }

    pub fn issuer(&self) -> Option<&str> {
        self.issuer.as_deref()
    }

    pub fn audience(&self) -> Option<&str> {
        self.audience.as_deref()
    }

    pub fn clock_skew_secs(&self) -> u64 {
        self.clock_skew_secs
    }

    pub fn key_count(&self) -> usize {
        self.keys.len()
    }

    pub fn from_keyring_json(json: &str) -> Result<Self, AuthError> {
        let root: Value = serde_json::from_str(json)
            .map_err(|_| AuthError::InvalidKeyring("keyring is not valid JSON"))?;
        ensure_no_duplicate_json_keys(json)
            .map_err(|_| AuthError::InvalidKeyring("duplicate JSON key in keyring"))?;
        let obj = root.as_object().ok_or(AuthError::InvalidKeyring(
            "keyring root must be a JSON object",
        ))?;

        for key in obj.keys() {
            if !matches!(
                key.as_str(),
                "keys" | "issuer" | "audience" | "clock_skew_secs"
            ) {
                return Err(AuthError::InvalidKeyring("unknown top-level keyring field"));
            }
        }

        let raw_keys = obj
            .get("keys")
            .and_then(Value::as_array)
            .ok_or(AuthError::InvalidKeyring("missing keys array"))?;
        if raw_keys.is_empty() {
            return Err(AuthError::InvalidKeyring(
                "keyring keys array must not be empty",
            ));
        }

        let mut keys = Vec::with_capacity(raw_keys.len());
        for entry in raw_keys {
            let entry_obj = entry
                .as_object()
                .ok_or(AuthError::InvalidKeyring("key entry must be a JSON object"))?;
            for key in entry_obj.keys() {
                if !matches!(key.as_str(), "kid" | "alg" | "key") {
                    return Err(AuthError::InvalidKeyring("unknown keyring key field"));
                }
            }
            let kid = match entry_obj.get("kid") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                _ => return Err(AuthError::InvalidKeyring("key kid must be a string")),
            };
            let alg = entry_obj
                .get("alg")
                .and_then(Value::as_str)
                .ok_or(AuthError::InvalidKeyring("key alg must be a string"))?;
            let key_b64 = entry_obj
                .get("key")
                .and_then(Value::as_str)
                .ok_or(AuthError::InvalidKeyring("key material must be a string"))?;
            if key_b64.is_empty()
                || key_b64.contains('=')
                || key_b64.bytes().any(|b| b.is_ascii_whitespace())
            {
                return Err(AuthError::InvalidKeyring(
                    "key material must be unpadded base64url",
                ));
            }
            let key_bytes = URL_SAFE_NO_PAD
                .decode(key_b64.as_bytes())
                .map_err(|_| AuthError::InvalidKeyring("invalid base64url key material"))?;
            let parsed_key = match alg {
                "EdDSA" => VerificationKey::ed25519(kid, key_bytes)?,
                "HS256" => VerificationKey::hs256(kid, key_bytes)?,
                _ => return Err(AuthError::InvalidKeyring("unsupported key algorithm")),
            };
            keys.push(parsed_key);
        }

        let mut verifier = Self::new(keys)?;

        if let Some(iss_val) = obj.get("issuer") {
            if !iss_val.is_null() {
                let iss =
                    iss_val
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or(AuthError::InvalidKeyring(
                            "issuer must be a non-empty string",
                        ))?;
                verifier.issuer = Some(iss.to_owned());
            }
        }
        if let Some(aud_val) = obj.get("audience") {
            if !aud_val.is_null() {
                let aud =
                    aud_val
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or(AuthError::InvalidKeyring(
                            "audience must be a non-empty string",
                        ))?;
                verifier.audience = Some(aud.to_owned());
            }
        }
        if let Some(skew_val) = obj.get("clock_skew_secs") {
            if !skew_val.is_null() {
                let skew = skew_val.as_u64().ok_or(AuthError::InvalidKeyring(
                    "clock_skew_secs must be a non-negative integer",
                ))?;
                verifier = verifier.with_clock_skew_secs(skew)?;
            }
        }

        Ok(verifier)
    }

    pub fn verify(&self, token: &str) -> Result<AuthenticatedTicket, AuthError> {
        self.verify_at(token, current_unix_secs())
    }

    pub fn verify_at(
        &self,
        token: &str,
        now_unix_secs: u64,
    ) -> Result<AuthenticatedTicket, AuthError> {
        if token.is_empty() {
            return Err(AuthError::MalformedJwt("empty token"));
        }
        if token.len() > MAX_TICKET_JWT_BYTES {
            return Err(AuthError::TokenTooLarge);
        }
        if token
            .bytes()
            .any(|b| b == b'=' || b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Err(AuthError::MalformedJwt("invalid jwt characters"));
        }

        let mut segments = token.split('.');
        let header_b64 = segments
            .next()
            .filter(|s| !s.is_empty())
            .ok_or(AuthError::MalformedJwt("missing header segment"))?;
        let payload_b64 = segments
            .next()
            .filter(|s| !s.is_empty())
            .ok_or(AuthError::MalformedJwt("missing payload segment"))?;
        let sig_b64 = segments
            .next()
            .filter(|s| !s.is_empty())
            .ok_or(AuthError::MalformedJwt("missing signature segment"))?;
        if segments.next().is_some() {
            return Err(AuthError::MalformedJwt("too many jwt segments"));
        }

        let header_bytes = URL_SAFE_NO_PAD
            .decode(header_b64.as_bytes())
            .map_err(|_| AuthError::MalformedJwt("invalid header base64url"))?;
        let payload_bytes = URL_SAFE_NO_PAD
            .decode(payload_b64.as_bytes())
            .map_err(|_| AuthError::MalformedJwt("invalid payload base64url"))?;
        let sig_bytes = URL_SAFE_NO_PAD
            .decode(sig_b64.as_bytes())
            .map_err(|_| AuthError::MalformedJwt("invalid signature base64url"))?;

        let header_str = std::str::from_utf8(&header_bytes)
            .map_err(|_| AuthError::MalformedJwt("header is not valid utf-8"))?;
        let header_val: Value = serde_json::from_str(header_str)
            .map_err(|_| AuthError::MalformedJwt("header is not valid json"))?;
        ensure_no_duplicate_json_keys(header_str)
            .map_err(|_| AuthError::MalformedJwt("duplicate json key in header"))?;
        let header_obj = header_val
            .as_object()
            .ok_or(AuthError::MalformedJwt("header must be a json object"))?;

        let header_alg = match header_obj.get("alg").and_then(Value::as_str) {
            Some("EdDSA") => TicketAlgorithm::EdDsa,
            Some("HS256") => TicketAlgorithm::Hs256,
            _ => return Err(AuthError::UnsupportedAlgorithm),
        };

        if let Some(typ_val) = header_obj.get("typ") {
            match typ_val.as_str() {
                Some("JWT") | Some("arcanine+jwt") => {}
                _ => return Err(AuthError::UnsupportedType),
            }
        }

        let header_kid = match header_obj.get("kid") {
            None => None,
            Some(Value::String(s))
                if !s.is_empty()
                    && s.len() <= MAX_TOKEN_ID_BYTES
                    && !s.bytes().any(|b| b.is_ascii_control()) =>
            {
                Some(s.as_str())
            }
            _ => return Err(AuthError::MalformedJwt("invalid kid header")),
        };

        // Strict algorithm-pinned key selection prevents algorithm-confusion attacks:
        // a key configured as EdDSA is never evaluated as an HS256 secret (and vice versa).
        let mut matched_any_candidate = false;
        let mut signature_valid = false;
        let signing_input = &token.as_bytes()[..header_b64.len() + 1 + payload_b64.len()];

        for key in &self.keys {
            if key.algorithm != header_alg {
                continue;
            }
            if let Some(kid) = header_kid {
                if key.kid.as_deref() != Some(kid) {
                    continue;
                }
            }
            matched_any_candidate = true;
            let ok = match key.algorithm {
                TicketAlgorithm::EdDsa => {
                    UnparsedPublicKey::new(&signature::ED25519, &key.key_bytes)
                        .verify(signing_input, &sig_bytes)
                        .is_ok()
                }
                TicketAlgorithm::Hs256 => {
                    let hmac_key = hmac::Key::new(hmac::HMAC_SHA256, &key.key_bytes);
                    hmac::verify(&hmac_key, signing_input, &sig_bytes).is_ok()
                }
            };
            if ok {
                signature_valid = true;
                break;
            }
        }

        if !matched_any_candidate {
            return Err(if header_kid.is_some() {
                AuthError::UnknownKeyId
            } else {
                AuthError::UnsupportedAlgorithm
            });
        }
        if !signature_valid {
            return Err(AuthError::InvalidSignature);
        }

        let payload_str = std::str::from_utf8(&payload_bytes)
            .map_err(|_| AuthError::MalformedJwt("payload is not valid utf-8"))?;
        let claims_val: Value = serde_json::from_str(payload_str)
            .map_err(|_| AuthError::MalformedJwt("payload is not valid json"))?;
        ensure_no_duplicate_json_keys(payload_str)
            .map_err(|_| AuthError::MalformedJwt("duplicate json key in payload"))?;
        let claims_obj = claims_val
            .as_object()
            .ok_or(AuthError::MalformedJwt("payload must be a json object"))?;

        parse_and_validate_claims(
            claims_obj,
            now_unix_secs,
            self.clock_skew_secs,
            self.issuer.as_deref(),
            self.audience.as_deref(),
        )
    }
}

fn parse_lowercase_hex_16(raw: &str) -> Option<[u8; 16]> {
    if raw.len() != 32 || !raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    DocumentId::from_hex(raw).ok().map(|id| *id.as_bytes())
}

fn parse_and_validate_claims(
    claims: &Map<String, Value>,
    now_unix_secs: u64,
    clock_skew_secs: u64,
    expected_issuer: Option<&str>,
    expected_audience: Option<&str>,
) -> Result<AuthenticatedTicket, AuthError> {
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= MAX_SUBJECT_BYTES
                && !s.bytes().any(|b| b.is_ascii_control())
        })
        .ok_or(AuthError::InvalidClaim("sub"))?
        .to_owned();

    let feed_scope = match claims.get("feed_scope") {
        None => None,
        Some(Value::String(s)) if s == "*" => Some(FeedScope::All),
        Some(Value::Array(arr)) if !arr.is_empty() && arr.len() <= MAX_FEED_SCOPE_DOCS => {
            let mut docs = Vec::with_capacity(arr.len());
            for item in arr {
                let hex = item.as_str().ok_or(AuthError::InvalidClaim("feed_scope"))?;
                let doc = parse_lowercase_hex_16(hex)
                    .map(DocumentId::from_bytes)
                    .ok_or(AuthError::InvalidClaim("feed_scope"))?;
                docs.push(doc);
            }
            Some(FeedScope::Documents(docs))
        }
        _ => return Err(AuthError::InvalidClaim("feed_scope")),
    };

    let has_doc = claims.contains_key("doc");
    let has_scope = claims.contains_key("scope");
    let (document_id, scope_id) = if !has_doc && !has_scope && feed_scope.is_some() {
        (
            DocumentId::from_bytes([0; 16]),
            ScopeId::from_bytes([0; 16]),
        )
    } else {
        let doc_hex = claims
            .get("doc")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidClaim("doc"))?;
        let document_id = parse_lowercase_hex_16(doc_hex)
            .map(DocumentId::from_bytes)
            .ok_or(AuthError::InvalidClaim("doc"))?;

        let scope_hex = claims
            .get("scope")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidClaim("scope"))?;
        let scope_id = parse_lowercase_hex_16(scope_hex)
            .map(ScopeId::from_bytes)
            .ok_or(AuthError::InvalidClaim("scope"))?;
        (document_id, scope_id)
    };

    let perms_arr = claims
        .get("perms")
        .and_then(Value::as_array)
        .ok_or(AuthError::InvalidClaim("perms"))?;
    let mut perm_strs = Vec::with_capacity(perms_arr.len());
    for item in perms_arr {
        let s = item.as_str().ok_or(AuthError::InvalidClaim("perms"))?;
        perm_strs.push(s);
    }
    let permissions = TicketPermissions::from_strings(perm_strs)?;
    if feed_scope.is_some()
        && document_id == DocumentId::from_bytes([0; 16])
        && (permissions.write
            || permissions.comment
            || permissions.seal
            || permissions.presence
            || permissions.structural
            || !permissions.read)
    {
        return Err(AuthError::InvalidClaim("perms"));
    }

    let expires_at = claims
        .get("exp")
        .and_then(Value::as_u64)
        .ok_or(AuthError::InvalidClaim("exp"))?;
    if now_unix_secs > expires_at.saturating_add(clock_skew_secs) {
        return Err(AuthError::TokenExpired);
    }

    if let Some(nbf_val) = claims.get("nbf") {
        let nbf = nbf_val.as_u64().ok_or(AuthError::InvalidClaim("nbf"))?;
        if now_unix_secs.saturating_add(clock_skew_secs) < nbf {
            return Err(AuthError::TokenNotYetValid);
        }
    }

    if let Some(iat_val) = claims.get("iat") {
        if iat_val.as_u64().is_none() {
            return Err(AuthError::InvalidClaim("iat"));
        }
    }

    if let Some(expected_iss) = expected_issuer {
        match claims.get("iss").and_then(Value::as_str) {
            Some(actual) if actual == expected_iss => {}
            _ => return Err(AuthError::InvalidIssuer),
        }
    } else if let Some(iss_val) = claims.get("iss") {
        if !iss_val.is_string() {
            return Err(AuthError::InvalidClaim("iss"));
        }
    }

    if let Some(aud_val) = claims.get("aud") {
        let valid_aud_shape = match aud_val {
            Value::String(s) => !s.is_empty() && !s.bytes().any(|b| b.is_ascii_control()),
            Value::Array(arr) => {
                !arr.is_empty()
                    && arr.iter().all(|v| {
                        v.as_str().is_some_and(|s| {
                            !s.is_empty() && !s.bytes().any(|b| b.is_ascii_control())
                        })
                    })
            }
            _ => false,
        };
        if !valid_aud_shape {
            return Err(AuthError::InvalidClaim("aud"));
        }
        if let Some(expected_aud) = expected_audience {
            let aud_ok = match aud_val {
                Value::String(actual) => actual == expected_aud,
                Value::Array(arr) => arr.iter().any(|v| v.as_str() == Some(expected_aud)),
                _ => false,
            };
            if !aud_ok {
                return Err(AuthError::InvalidAudience);
            }
        }
    } else if expected_audience.is_some() {
        return Err(AuthError::InvalidAudience);
    }

    let token_id = match claims.get("jti") {
        None => None,
        Some(Value::String(s))
            if !s.is_empty()
                && s.len() <= MAX_TOKEN_ID_BYTES
                && !s.bytes().any(|b| b.is_ascii_control()) =>
        {
            Some(s.clone())
        }
        _ => return Err(AuthError::InvalidClaim("jti")),
    };

    let acting_for = match claims.get("acting_for") {
        None => None,
        Some(Value::String(s))
            if !s.is_empty()
                && s.len() <= MAX_SUBJECT_BYTES
                && !s.bytes().any(|b| b.is_ascii_control()) =>
        {
            Some(s.clone())
        }
        _ => return Err(AuthError::InvalidClaim("acting_for")),
    };

    let origin = match claims.get("origin") {
        None => None,
        Some(Value::String(s))
            if !s.is_empty()
                && s.len() <= MAX_ORIGIN_BYTES
                && !s.bytes().any(|b| b.is_ascii_control()) =>
        {
            Some(s.clone())
        }
        _ => return Err(AuthError::InvalidClaim("origin")),
    };

    let allowed_origins = match claims.get("allowed_origins") {
        None => None,
        Some(Value::Array(arr)) if !arr.is_empty() && arr.len() <= MAX_ALLOWED_ORIGINS => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item
                    .as_str()
                    .filter(|s| {
                        !s.is_empty()
                            && s.len() <= MAX_ORIGIN_BYTES
                            && !s.bytes().any(|b| b.is_ascii_control())
                    })
                    .ok_or(AuthError::InvalidClaim("allowed_origins"))?;
                out.push(s.to_owned());
            }
            Some(out)
        }
        _ => return Err(AuthError::InvalidClaim("allowed_origins")),
    };

    Ok(AuthenticatedTicket {
        subject,
        document_id,
        scope_id,
        permissions,
        expires_at,
        token_id,
        acting_for,
        origin,
        allowed_origins,
        feed_scope,
    })
}

pub fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn encode_signing_input(
    alg: TicketAlgorithm,
    claims: &RoomTicketClaims,
    kid: Option<&str>,
) -> Result<String, AuthError> {
    if claims.subject.is_empty()
        || claims.subject.len() > MAX_SUBJECT_BYTES
        || claims.subject.bytes().any(|b| b.is_ascii_control())
    {
        return Err(AuthError::InvalidClaim("sub"));
    }
    let perm_strings = claims.permissions.to_strings();
    if perm_strings.is_empty() {
        return Err(AuthError::InvalidClaim("perms"));
    }
    if let Some(k) = kid {
        if k.is_empty() || k.len() > MAX_TOKEN_ID_BYTES || k.bytes().any(|b| b.is_ascii_control()) {
            return Err(AuthError::InvalidKey("invalid key id"));
        }
    }
    if let Some(ref jti) = claims.token_id {
        if jti.is_empty()
            || jti.len() > MAX_TOKEN_ID_BYTES
            || jti.bytes().any(|b| b.is_ascii_control())
        {
            return Err(AuthError::InvalidClaim("jti"));
        }
    }

    let mut header = Map::new();
    header.insert("alg".into(), Value::String(alg.as_jwt_alg().into()));
    header.insert("typ".into(), Value::String("JWT".into()));
    if let Some(k) = kid {
        header.insert("kid".into(), Value::String(k.into()));
    }

    let mut payload = Map::new();
    payload.insert("sub".into(), Value::String(claims.subject.clone()));
    payload.insert("doc".into(), Value::String(claims.document_id.to_hex()));
    payload.insert("scope".into(), Value::String(claims.scope_id.to_hex()));
    payload.insert(
        "perms".into(),
        Value::Array(
            perm_strings
                .into_iter()
                .map(|s| Value::String(s.into()))
                .collect(),
        ),
    );
    payload.insert("exp".into(), Value::from(claims.expires_at));
    if let Some(nbf) = claims.not_before {
        payload.insert("nbf".into(), Value::from(nbf));
    }
    if let Some(iat) = claims.issued_at {
        payload.insert("iat".into(), Value::from(iat));
    }
    if let Some(ref iss) = claims.issuer {
        payload.insert("iss".into(), Value::String(iss.clone()));
    }
    if let Some(ref aud) = claims.audience {
        payload.insert("aud".into(), Value::String(aud.clone()));
    }
    if let Some(ref jti) = claims.token_id {
        payload.insert("jti".into(), Value::String(jti.clone()));
    }
    if let Some(ref acting_for) = claims.acting_for {
        if acting_for.is_empty()
            || acting_for.len() > MAX_SUBJECT_BYTES
            || acting_for.bytes().any(|b| b.is_ascii_control())
        {
            return Err(AuthError::InvalidClaim("acting_for"));
        }
        payload.insert("acting_for".into(), Value::String(acting_for.clone()));
    }
    if let Some(ref origin) = claims.origin {
        if origin.is_empty()
            || origin.len() > MAX_ORIGIN_BYTES
            || origin.bytes().any(|b| b.is_ascii_control())
        {
            return Err(AuthError::InvalidClaim("origin"));
        }
        payload.insert("origin".into(), Value::String(origin.clone()));
    }
    if let Some(ref allowed) = claims.allowed_origins {
        if allowed.is_empty() || allowed.len() > MAX_ALLOWED_ORIGINS {
            return Err(AuthError::InvalidClaim("allowed_origins"));
        }
        let mut vals = Vec::with_capacity(allowed.len());
        for item in allowed {
            if item.is_empty()
                || item.len() > MAX_ORIGIN_BYTES
                || item.bytes().any(|b| b.is_ascii_control())
            {
                return Err(AuthError::InvalidClaim("allowed_origins"));
            }
            vals.push(Value::String(item.clone()));
        }
        payload.insert("allowed_origins".into(), Value::Array(vals));
    }
    if let Some(ref feed_scope) = claims.feed_scope {
        match feed_scope {
            FeedScope::All => {
                payload.insert("feed_scope".into(), Value::String("*".into()));
            }
            FeedScope::Documents(docs) => {
                if docs.is_empty() || docs.len() > MAX_FEED_SCOPE_DOCS {
                    return Err(AuthError::InvalidClaim("feed_scope"));
                }
                payload.insert(
                    "feed_scope".into(),
                    Value::Array(docs.iter().map(|d| Value::String(d.to_hex())).collect()),
                );
            }
        }
    }

    let header_json = serde_json::to_vec(&Value::Object(header))
        .map_err(|_| AuthError::MalformedJwt("failed to serialize header"))?;
    let payload_json = serde_json::to_vec(&Value::Object(payload))
        .map_err(|_| AuthError::MalformedJwt("failed to serialize payload"))?;

    let h = URL_SAFE_NO_PAD.encode(header_json);
    let p = URL_SAFE_NO_PAD.encode(payload_json);
    Ok(format!("{h}.{p}"))
}

pub fn sign_room_ticket_hs256(
    claims: &RoomTicketClaims,
    secret: &[u8],
    kid: Option<&str>,
) -> Result<String, AuthError> {
    if secret.len() < MIN_HS256_SECRET_BYTES {
        return Err(AuthError::InvalidKey(
            "HS256 secret must be at least 32 bytes",
        ));
    }
    let signing_input = encode_signing_input(TicketAlgorithm::Hs256, claims, kid)?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let sig = hmac::sign(&key, signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig.as_ref());
    Ok(format!("{signing_input}.{sig_b64}"))
}

pub fn sign_room_ticket_ed25519(
    claims: &RoomTicketClaims,
    pkcs8_bytes: &[u8],
    kid: Option<&str>,
) -> Result<String, AuthError> {
    let key_pair = Ed25519KeyPair::from_pkcs8(pkcs8_bytes)
        .map_err(|_| AuthError::InvalidKey("invalid Ed25519 PKCS#8 private key"))?;
    let signing_input = encode_signing_input(TicketAlgorithm::EdDsa, claims, kid)?;
    let sig = key_pair.sign(signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig.as_ref());
    Ok(format!("{signing_input}.{sig_b64}"))
}

pub fn extract_ws_upgrade_ticket(
    request: &Request,
) -> Result<(Option<String>, Option<&'static str>), AuthError> {
    // 1. Authorization: Bearer <jwt> (never accept multiple Authorization headers).
    let mut auth_headers = request.headers().get_all(AUTHORIZATION).iter();
    let auth_header_ticket = match (auth_headers.next(), auth_headers.next()) {
        (None, _) => None,
        (Some(_), Some(_)) => return Err(AuthError::ConflictingTickets),
        (Some(raw), None) => {
            let value = raw
                .to_str()
                .map_err(|_| AuthError::MalformedHeader("authorization"))?
                .trim();
            let mut parts = value.split_ascii_whitespace();
            let scheme = parts
                .next()
                .ok_or(AuthError::MalformedHeader("authorization"))?;
            let token = parts
                .next()
                .ok_or(AuthError::MalformedHeader("authorization"))?;
            if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() || parts.next().is_some()
            {
                return Err(AuthError::MalformedHeader("authorization"));
            }
            Some(token.to_owned())
        }
    };

    // 2. Sec-WebSocket-Protocol: comma-separated tokens (extract at most one arcanine.ticket.*,
    //    record whether arcanine.v4 was offered, and NEVER return any ticket token as negotiated).
    let mut offered_arcanine_v4 = false;
    let mut protocol_ticket: Option<String> = None;

    for raw in request.headers().get_all(SEC_WEBSOCKET_PROTOCOL) {
        let value = raw
            .to_str()
            .map_err(|_| AuthError::MalformedHeader("sec-websocket-protocol"))?;
        for item in value.split(',') {
            let token = item.trim();
            if token.is_empty() {
                continue;
            }
            if token == ARCANINE_WS_SUBPROTOCOL {
                offered_arcanine_v4 = true;
            } else if let Some(ticket) = token.strip_prefix(ARCANINE_TICKET_SUBPROTOCOL_PREFIX) {
                if ticket.is_empty() || ticket.bytes().any(|b| b.is_ascii_whitespace()) {
                    return Err(AuthError::MalformedHeader("sec-websocket-protocol"));
                }
                if protocol_ticket.is_some() {
                    return Err(AuthError::ConflictingTickets);
                }
                protocol_ticket = Some(ticket.to_owned());
            }
        }
    }

    let ticket = match (auth_header_ticket, protocol_ticket) {
        (Some(a), Some(b)) => {
            if a == b {
                Some(a)
            } else {
                return Err(AuthError::ConflictingTickets);
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let negotiated_subprotocol = if offered_arcanine_v4 {
        Some(ARCANINE_WS_SUBPROTOCOL)
    } else {
        None
    };

    Ok((ticket, negotiated_subprotocol))
}

pub(crate) fn offered_arcanine_subprotocol(request: &Request) -> Option<&'static str> {
    for raw in request.headers().get_all(SEC_WEBSOCKET_PROTOCOL) {
        let Ok(value) = raw.to_str() else {
            continue;
        };
        for item in value.split(',') {
            if item.trim() == ARCANINE_WS_SUBPROTOCOL {
                return Some(ARCANINE_WS_SUBPROTOCOL);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::KeyPair;
    use tokio_tungstenite::tungstenite::http::Request as HttpRequest;

    fn sample_doc() -> DocumentId {
        DocumentId::from_bytes([0xab; 16])
    }

    fn sample_scope() -> ScopeId {
        ScopeId::from_bytes([0x22; 16])
    }

    fn sample_secret() -> Vec<u8> {
        b"0123456789abcdef0123456789abcdef-secret".to_vec()
    }

    fn sample_claims(exp: u64) -> RoomTicketClaims {
        RoomTicketClaims {
            subject: "user-123".into(),
            document_id: sample_doc(),
            scope_id: sample_scope(),
            permissions: TicketPermissions {
                read: true,
                write: true,
                comment: false,
                seal: false,
                presence: true,
                structural: false,
            },
            expires_at: exp,
            not_before: Some(1_700_000_000),
            issued_at: Some(1_700_000_000),
            issuer: Some("https://auth.example.com".into()),
            audience: Some("arcanine-relay".into()),
            token_id: Some("tok-001".into()),
            acting_for: None,
            origin: None,
            allowed_origins: None,
            feed_scope: None,
        }
    }

    fn generate_ed25519_keypair() -> (Vec<u8>, Vec<u8>) {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        (pkcs8.as_ref().to_vec(), kp.public_key().as_ref().to_vec())
    }

    fn raw_jwt_hs256(header_json: &str, payload_json: &str, secret: &[u8]) -> String {
        let h = URL_SAFE_NO_PAD.encode(header_json.as_bytes());
        let p = URL_SAFE_NO_PAD.encode(payload_json.as_bytes());
        let signing_input = format!("{h}.{p}");
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
        let sig = ring::hmac::sign(&key, signing_input.as_bytes());
        let s = URL_SAFE_NO_PAD.encode(sig.as_ref());
        format!("{signing_input}.{s}")
    }

    #[test]
    fn valid_hs256_and_ed25519_tickets_verify_with_kid_rotation() {
        let now = 1_700_000_100;
        let claims = sample_claims(now + 60);
        let hs_secret = sample_secret();
        let (ed_pkcs8, ed_pub) = generate_ed25519_keypair();

        let verifier = RoomTicketVerifier::new(vec![
            VerificationKey::hs256(Some("hs-1".into()), hs_secret.clone()).unwrap(),
            VerificationKey::ed25519(Some("ed-1".into()), ed_pub).unwrap(),
        ])
        .unwrap()
        .with_issuer("https://auth.example.com")
        .with_audience("arcanine-relay")
        .with_clock_skew_secs(30)
        .unwrap();

        let hs_tok = sign_room_ticket_hs256(&claims, &hs_secret, Some("hs-1")).unwrap();
        let ed_tok = sign_room_ticket_ed25519(&claims, &ed_pkcs8, Some("ed-1")).unwrap();

        let hs_auth = verifier.verify_at(&hs_tok, now).unwrap();
        assert_eq!(hs_auth.subject, "user-123");
        assert_eq!(hs_auth.document_id, sample_doc());
        assert_eq!(hs_auth.scope_id, sample_scope());
        assert!(hs_auth.permissions.read);
        assert!(hs_auth.permissions.write);
        assert!(hs_auth.permissions.presence);
        assert!(!hs_auth.permissions.seal);
        assert!(!hs_auth.permissions.structural);
        assert!(!hs_auth.permissions.allows_structural());
        assert_eq!(hs_auth.token_id.as_deref(), Some("tok-001"));

        let ed_auth = verifier.verify_at(&ed_tok, now).unwrap();
        assert_eq!(ed_auth, hs_auth);

        // Unknown kid must be rejected immediately.
        let unknown_kid_tok = sign_room_ticket_hs256(&claims, &hs_secret, Some("hs-999")).unwrap();
        assert_eq!(
            verifier.verify_at(&unknown_kid_tok, now),
            Err(AuthError::UnknownKeyId)
        );
    }

    #[test]
    fn rejects_alg_none_and_algorithm_confusion_attacks() {
        let now = 1_700_000_100;
        let (ed_pkcs8, ed_pub) = generate_ed25519_keypair();
        let verifier = RoomTicketVerifier::new(vec![VerificationKey::ed25519(
            Some("k1".into()),
            ed_pub.clone(),
        )
        .unwrap()])
        .unwrap();

        let payload = serde_json::json!({
            "sub": "attacker",
            "doc": sample_doc().to_hex(),
            "scope": sample_scope().to_hex(),
            "perms": ["read", "write"],
            "exp": now + 60,
        })
        .to_string();

        // 1. alg: "none" must be rejected.
        let h_none = URL_SAFE_NO_PAD.encode(r#"{"alg":"none","typ":"JWT"}"#);
        let p_b64 = URL_SAFE_NO_PAD.encode(payload.as_bytes());
        let none_tok = format!("{h_none}.{p_b64}.");
        assert!(verifier.verify_at(&none_tok, now).is_err());
        let none_tok_sig = format!("{h_none}.{p_b64}.AAAA");
        assert_eq!(
            verifier.verify_at(&none_tok_sig, now),
            Err(AuthError::UnsupportedAlgorithm)
        );

        // 2. Classic algorithm confusion: HS256 signed with the raw 32-byte Ed25519 public key!
        let confused_with_kid = raw_jwt_hs256(
            r#"{"alg":"HS256","kid":"k1","typ":"JWT"}"#,
            &payload,
            &ed_pub,
        );
        assert!(verifier.verify_at(&confused_with_kid, now).is_err());

        let confused_no_kid = raw_jwt_hs256(r#"{"alg":"HS256","typ":"JWT"}"#, &payload, &ed_pub);
        assert!(verifier.verify_at(&confused_no_kid, now).is_err());

        // 3. EdDSA token against HS256-only verifier must also be rejected.
        let hs_only = RoomTicketVerifier::new(vec![VerificationKey::hs256(
            Some("k1".into()),
            sample_secret(),
        )
        .unwrap()])
        .unwrap();
        let ed_tok =
            sign_room_ticket_ed25519(&sample_claims(now + 60), &ed_pkcs8, Some("k1")).unwrap();
        assert!(hs_only.verify_at(&ed_tok, now).is_err());
    }

    #[test]
    fn rejects_tampered_expired_future_nbf_wrong_iss_aud_and_invalid_claims() {
        let now = 1_700_000_100;
        let secret = sample_secret();
        let verifier =
            RoomTicketVerifier::new(vec![VerificationKey::hs256(None, secret.clone()).unwrap()])
                .unwrap()
                .with_issuer("https://issuer.example")
                .with_audience("relay-prod")
                .with_clock_skew_secs(10)
                .unwrap();

        let mut claims = sample_claims(now + 60);
        claims.issuer = Some("https://issuer.example".into());
        claims.audience = Some("relay-prod".into());

        // Tampered payload
        let valid_tok = sign_room_ticket_hs256(&claims, &secret, None).unwrap();
        let mut parts: Vec<&str> = valid_tok.split('.').collect();
        let tampered_payload = URL_SAFE_NO_PAD.encode(
            serde_json::json!({
                "sub": "evil",
                "doc": sample_doc().to_hex(),
                "scope": sample_scope().to_hex(),
                "perms": ["read", "write", "seal"],
                "exp": now + 60,
                "iss": "https://issuer.example",
                "aud": "relay-prod",
            })
            .to_string(),
        );
        parts[1] = &tampered_payload;
        let tampered = parts.join(".");
        let err = verifier.verify_at(&tampered, now).unwrap_err();
        assert_eq!(err, AuthError::InvalidSignature);
        assert!(!err.to_string().contains(&tampered));

        // Expired outside skew (exp = now - 11, skew = 10)
        let mut expired = claims.clone();
        expired.expires_at = now - 11;
        let expired_tok = sign_room_ticket_hs256(&expired, &secret, None).unwrap();
        assert_eq!(
            verifier.verify_at(&expired_tok, now),
            Err(AuthError::TokenExpired)
        );

        // Within skew (exp = now - 10, skew = 10) -> accepted
        let mut within_skew = claims.clone();
        within_skew.expires_at = now - 10;
        let within_skew_tok = sign_room_ticket_hs256(&within_skew, &secret, None).unwrap();
        assert!(verifier.verify_at(&within_skew_tok, now).is_ok());

        // Future nbf outside skew
        let mut future = claims.clone();
        future.not_before = Some(now + 11);
        let future_tok = sign_room_ticket_hs256(&future, &secret, None).unwrap();
        assert_eq!(
            verifier.verify_at(&future_tok, now),
            Err(AuthError::TokenNotYetValid)
        );

        // Wrong issuer
        let mut wrong_iss = claims.clone();
        wrong_iss.issuer = Some("https://evil.example".into());
        let wrong_iss_tok = sign_room_ticket_hs256(&wrong_iss, &secret, None).unwrap();
        assert_eq!(
            verifier.verify_at(&wrong_iss_tok, now),
            Err(AuthError::InvalidIssuer)
        );

        // Wrong audience
        let mut wrong_aud = claims.clone();
        wrong_aud.audience = Some("other-service".into());
        let wrong_aud_tok = sign_room_ticket_hs256(&wrong_aud, &secret, None).unwrap();
        assert_eq!(
            verifier.verify_at(&wrong_aud_tok, now),
            Err(AuthError::InvalidAudience)
        );

        // Array audience containing expected audience -> accepted
        let aud_arr_payload = serde_json::json!({
            "sub": "u1",
            "doc": sample_doc().to_hex(),
            "scope": sample_scope().to_hex(),
            "perms": ["read"],
            "exp": now + 60,
            "iss": "https://issuer.example",
            "aud": ["other", "relay-prod"],
        })
        .to_string();
        let aud_arr_tok = raw_jwt_hs256(r#"{"alg":"HS256"}"#, &aud_arr_payload, &secret);
        assert!(verifier.verify_at(&aud_arr_tok, now).is_ok());

        // Empty perms rejected
        let empty_perms_tok = raw_jwt_hs256(
            r#"{"alg":"HS256"}"#,
            &serde_json::json!({
                "sub": "u1",
                "doc": sample_doc().to_hex(),
                "scope": sample_scope().to_hex(),
                "perms": [],
                "exp": now + 60,
                "iss": "https://issuer.example",
                "aud": "relay-prod",
            })
            .to_string(),
            &secret,
        );
        assert!(matches!(
            verifier.verify_at(&empty_perms_tok, now),
            Err(AuthError::InvalidClaim("perms"))
        ));

        // Unknown permission rejected
        let unknown_perm_tok = raw_jwt_hs256(
            r#"{"alg":"HS256"}"#,
            &serde_json::json!({
                "sub": "u1",
                "doc": sample_doc().to_hex(),
                "scope": sample_scope().to_hex(),
                "perms": ["read", "admin"],
                "exp": now + 60,
                "iss": "https://issuer.example",
                "aud": "relay-prod",
            })
            .to_string(),
            &secret,
        );
        assert!(matches!(
            verifier.verify_at(&unknown_perm_tok, now),
            Err(AuthError::InvalidClaim("perms"))
        ));

        // Uppercase hex doc rejected (must be 32-char lowercase hex)
        let upper_doc_tok = raw_jwt_hs256(
            r#"{"alg":"HS256"}"#,
            &serde_json::json!({
                "sub": "u1",
                "doc": sample_doc().to_hex().to_uppercase(),
                "scope": sample_scope().to_hex(),
                "perms": ["read"],
                "exp": now + 60,
                "iss": "https://issuer.example",
                "aud": "relay-prod",
            })
            .to_string(),
            &secret,
        );
        assert!(matches!(
            verifier.verify_at(&upper_doc_tok, now),
            Err(AuthError::InvalidClaim("doc"))
        ));

        // Padded base64url and oversized tokens rejected
        assert_eq!(
            verifier.verify_at(&format!("{valid_tok}="), now),
            Err(AuthError::MalformedJwt("invalid jwt characters"))
        );
        let huge = "a".repeat(MAX_TICKET_JWT_BYTES + 1);
        assert_eq!(
            verifier.verify_at(&huge, now),
            Err(AuthError::TokenTooLarge)
        );
    }

    #[test]
    fn rejects_weak_keys_empty_keyring_and_redacts_debug_output() {
        assert!(VerificationKey::hs256(None, b"too-short-secret".to_vec()).is_err());
        assert!(VerificationKey::ed25519(None, vec![0u8; 31]).is_err());
        assert!(VerificationKey::ed25519(None, vec![0u8; 33]).is_err());
        assert!(RoomTicketVerifier::new(Vec::new()).is_err());

        let secret = b"super-secret-hs256-key-material-32bytes!".to_vec();
        let key = VerificationKey::hs256(Some("k1".into()), secret).unwrap();
        let debug_str = format!("{key:?}");
        assert!(!debug_str.contains("super-secret"));
        assert!(debug_str.contains("redacted"));
    }

    #[test]
    fn keyring_json_parses_ed25519_and_hs256_and_rejects_invalid() {
        let now = 1_700_000_100;
        let hs_secret = sample_secret();
        let (ed_pkcs8, ed_pub) = generate_ed25519_keypair();
        let keyring_json = serde_json::json!({
            "keys": [
                {
                    "kid": "ed-rot-1",
                    "alg": "EdDSA",
                    "key": URL_SAFE_NO_PAD.encode(&ed_pub),
                },
                {
                    "kid": "hs-rot-2",
                    "alg": "HS256",
                    "key": URL_SAFE_NO_PAD.encode(&hs_secret),
                }
            ],
            "issuer": "https://auth.example.com",
            "audience": "arcanine-relay",
            "clock_skew_secs": 15,
        })
        .to_string();

        let verifier = RoomTicketVerifier::from_keyring_json(&keyring_json).unwrap();
        assert_eq!(verifier.key_count(), 2);
        assert_eq!(verifier.clock_skew_secs(), 15);

        let claims = sample_claims(now + 60);
        let ed_tok = sign_room_ticket_ed25519(&claims, &ed_pkcs8, Some("ed-rot-1")).unwrap();
        let hs_tok = sign_room_ticket_hs256(&claims, &hs_secret, Some("hs-rot-2")).unwrap();
        assert!(verifier.verify_at(&ed_tok, now).is_ok());
        assert!(verifier.verify_at(&hs_tok, now).is_ok());

        // Empty keys rejected
        assert!(RoomTicketVerifier::from_keyring_json(r#"{"keys":[]}"#).is_err());
        // Unknown alg rejected
        assert!(
            RoomTicketVerifier::from_keyring_json(r#"{"keys":[{"alg":"none","key":"AAAA"}]}"#)
                .is_err()
        );
    }

    #[test]
    fn ws_upgrade_ticket_extractor_handles_dual_carriers_and_fails_closed() {
        let tok_a = "aaa.bbb.ccc";
        let tok_b = "ddd.eee.fff";

        // 1. Authorization: Bearer
        let req = HttpRequest::builder()
            .uri("ws://localhost:8080/")
            .header("Authorization", format!("Bearer {tok_a}"))
            .body(())
            .unwrap();
        assert_eq!(
            extract_ws_upgrade_ticket(&req).unwrap(),
            (Some(tok_a.to_owned()), None)
        );

        // 2. Case-insensitive bearer scheme
        let req = HttpRequest::builder()
            .uri("ws://localhost:8080/")
            .header("Authorization", format!("bearer {tok_a}"))
            .body(())
            .unwrap();
        assert_eq!(
            extract_ws_upgrade_ticket(&req).unwrap(),
            (Some(tok_a.to_owned()), None)
        );

        // 3. Sec-WebSocket-Protocol with arcanine.v4 + arcanine.ticket.<jwt>
        let req = HttpRequest::builder()
            .uri("ws://localhost:8080/")
            .header(
                "Sec-WebSocket-Protocol",
                format!("arcanine.v4, arcanine.ticket.{tok_a}"),
            )
            .body(())
            .unwrap();
        let (extracted, negotiated) = extract_ws_upgrade_ticket(&req).unwrap();
        assert_eq!(extracted.as_deref(), Some(tok_a));
        assert_eq!(negotiated, Some(ARCANINE_WS_SUBPROTOCOL));

        // 4. Sec-WebSocket-Protocol with ONLY arcanine.ticket.<jwt> -> negotiated is None (never echoes ticket!)
        let req = HttpRequest::builder()
            .uri("ws://localhost:8080/")
            .header("Sec-WebSocket-Protocol", format!("arcanine.ticket.{tok_a}"))
            .body(())
            .unwrap();
        assert_eq!(
            extract_ws_upgrade_ticket(&req).unwrap(),
            (Some(tok_a.to_owned()), None)
        );

        // 5. Matching dual headers -> allowed
        let req = HttpRequest::builder()
            .uri("ws://localhost:8080/")
            .header("Authorization", format!("Bearer {tok_a}"))
            .header(
                "Sec-WebSocket-Protocol",
                format!("arcanine.v4, arcanine.ticket.{tok_a}"),
            )
            .body(())
            .unwrap();
        assert_eq!(
            extract_ws_upgrade_ticket(&req).unwrap(),
            (Some(tok_a.to_owned()), Some(ARCANINE_WS_SUBPROTOCOL))
        );

        // 6. Conflicting dual headers -> fail closed!
        let req = HttpRequest::builder()
            .uri("ws://localhost:8080/")
            .header("Authorization", format!("Bearer {tok_a}"))
            .header(
                "Sec-WebSocket-Protocol",
                format!("arcanine.v4, arcanine.ticket.{tok_b}"),
            )
            .body(())
            .unwrap();
        assert_eq!(
            extract_ws_upgrade_ticket(&req),
            Err(AuthError::ConflictingTickets)
        );

        // 7. Multiple arcanine.ticket.* tokens -> fail closed!
        let req = HttpRequest::builder()
            .uri("ws://localhost:8080/")
            .header(
                "Sec-WebSocket-Protocol",
                format!("arcanine.v4, arcanine.ticket.{tok_a}, arcanine.ticket.{tok_b}"),
            )
            .body(())
            .unwrap();
        assert_eq!(
            extract_ws_upgrade_ticket(&req),
            Err(AuthError::ConflictingTickets)
        );

        // 8. Multiple Authorization headers -> fail closed!
        let req = HttpRequest::builder()
            .uri("ws://localhost:8080/")
            .header("Authorization", format!("Bearer {tok_a}"))
            .header("Authorization", format!("Bearer {tok_a}"))
            .body(())
            .unwrap();
        assert_eq!(
            extract_ws_upgrade_ticket(&req),
            Err(AuthError::ConflictingTickets)
        );

        // 9. URL query string MUST NEVER be accepted as a ticket carrier!
        let req = HttpRequest::builder()
            .uri(format!("ws://localhost:8080/?ticket={tok_a}&token={tok_a}"))
            .body(())
            .unwrap();
        assert_eq!(extract_ws_upgrade_ticket(&req).unwrap(), (None, None));
    }

    #[test]
    fn keyring_json_rejects_unknown_fields_excessive_skew_duplicate_json_keys_and_duplicate_kid() {
        let hs_b64 = URL_SAFE_NO_PAD.encode(sample_secret());
        let (_, ed_pub) = generate_ed25519_keypair();
        let ed_b64 = URL_SAFE_NO_PAD.encode(&ed_pub);

        // M3: unknown top-level fields (common JWT typo traps) must fail closed
        for bad_top in [
            format!(r#"{{"keys":[{{"alg":"HS256","key":"{hs_b64}"}}],"iss":"https://a.test"}}"#),
            format!(r#"{{"keys":[{{"alg":"HS256","key":"{hs_b64}"}}],"aud":"relay"}}"#),
            format!(r#"{{"keys":[{{"alg":"HS256","key":"{hs_b64}"}}],"clockSkewSecs":15}}"#),
        ] {
            assert!(
                matches!(
                    RoomTicketVerifier::from_keyring_json(&bad_top),
                    Err(AuthError::InvalidKeyring(_))
                ),
                "expected InvalidKeyring for unknown top-level field: {bad_top}"
            );
        }

        // M3: unknown key-entry fields must fail closed
        let bad_entry =
            format!(r#"{{"keys":[{{"kid":"k1","alg":"HS256","key":"{hs_b64}","secret":"x"}}]}}"#);
        assert!(matches!(
            RoomTicketVerifier::from_keyring_json(&bad_entry),
            Err(AuthError::InvalidKeyring(_))
        ));

        // m2: excessive clock_skew_secs (> 3600) must fail closed; 3600 is accepted
        assert!(matches!(
            RoomTicketVerifier::new(vec![VerificationKey::hs256(None, sample_secret()).unwrap()])
                .unwrap()
                .with_clock_skew_secs(MAX_CLOCK_SKEW_SECS + 1),
            Err(AuthError::InvalidKeyring(_))
        ));
        assert_eq!(
            RoomTicketVerifier::new(vec![VerificationKey::hs256(None, sample_secret()).unwrap()])
                .unwrap()
                .with_clock_skew_secs(MAX_CLOCK_SKEW_SECS)
                .unwrap()
                .clock_skew_secs(),
            MAX_CLOCK_SKEW_SECS
        );
        let ok_skew =
            format!(r#"{{"keys":[{{"alg":"HS256","key":"{hs_b64}"}}],"clock_skew_secs":3600}}"#);
        assert_eq!(
            RoomTicketVerifier::from_keyring_json(&ok_skew)
                .unwrap()
                .clock_skew_secs(),
            3600
        );
        for bad_skew in [3601u64, u64::MAX] {
            let json = format!(
                r#"{{"keys":[{{"alg":"HS256","key":"{hs_b64}"}}],"clock_skew_secs":{bad_skew}}}"#
            );
            assert!(
                matches!(
                    RoomTicketVerifier::from_keyring_json(&json),
                    Err(AuthError::InvalidKeyring(_))
                ),
                "expected InvalidKeyring for clock_skew_secs={bad_skew}"
            );
        }

        // m4: duplicate JSON keys in keyring root or entry must fail closed
        let dup_top = format!(
            r#"{{"keys":[{{"alg":"HS256","key":"{hs_b64}"}}],"issuer":"https://a","issuer":"https://b"}}"#
        );
        assert!(matches!(
            RoomTicketVerifier::from_keyring_json(&dup_top),
            Err(AuthError::InvalidKeyring(_))
        ));
        let dup_entry =
            format!(r#"{{"keys":[{{"alg":"HS256","key":"{hs_b64}","\u006bey":"{hs_b64}"}}]}}"#);
        assert!(matches!(
            RoomTicketVerifier::from_keyring_json(&dup_entry),
            Err(AuthError::InvalidKeyring(_))
        ));

        // m4: duplicate non-None kid for the same algorithm must fail closed
        let dup_kid_json = format!(
            r#"{{"keys":[{{"kid":"k1","alg":"HS256","key":"{hs_b64}"}},{{"kid":"k1","alg":"HS256","key":"{hs_b64}"}}]}}"#
        );
        assert!(matches!(
            RoomTicketVerifier::from_keyring_json(&dup_kid_json),
            Err(AuthError::InvalidKeyring(_))
        ));
        assert!(matches!(
            RoomTicketVerifier::new(vec![
                VerificationKey::hs256(Some("k1".into()), sample_secret()).unwrap(),
                VerificationKey::hs256(Some("k1".into()), sample_secret()).unwrap(),
            ]),
            Err(AuthError::InvalidKeyring(_))
        ));

        // Same kid across distinct algorithms (HS256 + EdDSA) and multiple None kids are valid
        let cross_alg_json = format!(
            r#"{{"keys":[{{"kid":"k1","alg":"HS256","key":"{hs_b64}"}},{{"kid":"k1","alg":"EdDSA","key":"{ed_b64}"}},{{"alg":"HS256","key":"{hs_b64}"}},{{"alg":"HS256","key":"{hs_b64}"}}]}}"#
        );
        assert_eq!(
            RoomTicketVerifier::from_keyring_json(&cross_alg_json)
                .unwrap()
                .key_count(),
            4
        );
    }

    #[test]
    fn rejects_control_chars_duplicate_jwt_keys_and_malformed_optional_aud() {
        let now = 1_700_000_100;
        let secret = sample_secret();
        let verifier =
            RoomTicketVerifier::new(vec![VerificationKey::hs256(None, secret.clone()).unwrap()])
                .unwrap();

        // m3: encode_signing_input rejects ASCII control chars in sub, jti, kid
        let mut bad_sub = sample_claims(now + 60);
        bad_sub.subject = "user\n123".into();
        assert_eq!(
            sign_room_ticket_hs256(&bad_sub, &secret, None),
            Err(AuthError::InvalidClaim("sub"))
        );

        let mut bad_jti = sample_claims(now + 60);
        bad_jti.token_id = Some("tok\r\n1".into());
        assert_eq!(
            sign_room_ticket_hs256(&bad_jti, &secret, None),
            Err(AuthError::InvalidClaim("jti"))
        );

        let valid_claims = sample_claims(now + 60);
        assert!(matches!(
            sign_room_ticket_hs256(&valid_claims, &secret, Some("kid\x00bad")),
            Err(AuthError::InvalidKey(_))
        ));

        // m3: verify_at rejects ASCII control chars in header kid, sub, jti
        let base_payload = serde_json::json!({
            "sub": "user-ok",
            "doc": sample_doc().to_hex(),
            "scope": sample_scope().to_hex(),
            "perms": ["read"],
            "exp": now + 60,
        })
        .to_string();
        let bad_hdr_kid_tok = raw_jwt_hs256(
            r#"{"alg":"HS256","kid":"k1\u000a"}"#,
            &base_payload,
            &secret,
        );
        assert!(matches!(
            verifier.verify_at(&bad_hdr_kid_tok, now),
            Err(AuthError::MalformedJwt(_))
        ));

        let bad_sub_tok = raw_jwt_hs256(
            r#"{"alg":"HS256"}"#,
            &serde_json::json!({
                "sub": "user\u{0007}1",
                "doc": sample_doc().to_hex(),
                "scope": sample_scope().to_hex(),
                "perms": ["read"],
                "exp": now + 60,
            })
            .to_string(),
            &secret,
        );
        assert_eq!(
            verifier.verify_at(&bad_sub_tok, now),
            Err(AuthError::InvalidClaim("sub"))
        );

        let bad_jti_tok = raw_jwt_hs256(
            r#"{"alg":"HS256"}"#,
            &serde_json::json!({
                "sub": "user-1",
                "doc": sample_doc().to_hex(),
                "scope": sample_scope().to_hex(),
                "perms": ["read"],
                "exp": now + 60,
                "jti": "tok\u{001b}1",
            })
            .to_string(),
            &secret,
        );
        assert_eq!(
            verifier.verify_at(&bad_jti_tok, now),
            Err(AuthError::InvalidClaim("jti"))
        );

        // m4: duplicate JSON keys in JWT header or payload (including unicode-escaped duplicates)
        let dup_hdr_tok = raw_jwt_hs256(
            r#"{"alg":"HS256","\u0061lg":"HS256"}"#,
            &base_payload,
            &secret,
        );
        assert!(matches!(
            verifier.verify_at(&dup_hdr_tok, now),
            Err(AuthError::MalformedJwt(_))
        ));

        let dup_payload_raw = format!(
            r#"{{"sub":"a","sub":"b","doc":"{}","scope":"{}","perms":["read"],"exp":{}}}"#,
            sample_doc().to_hex(),
            sample_scope().to_hex(),
            now + 60
        );
        let dup_payload_tok = raw_jwt_hs256(r#"{"alg":"HS256"}"#, &dup_payload_raw, &secret);
        assert!(matches!(
            verifier.verify_at(&dup_payload_tok, now),
            Err(AuthError::MalformedJwt(_))
        ));

        // m5: malformed `aud` rejected even when expected_audience is None
        for bad_aud in [
            serde_json::json!(123),
            serde_json::json!([]),
            serde_json::json!([""]),
            serde_json::json!(["ok", 42]),
            serde_json::json!(""),
            serde_json::json!("bad\naud"),
            serde_json::json!(["ok", "bad\raud"]),
        ] {
            let tok = raw_jwt_hs256(
                r#"{"alg":"HS256"}"#,
                &serde_json::json!({
                    "sub": "user-1",
                    "doc": sample_doc().to_hex(),
                    "scope": sample_scope().to_hex(),
                    "perms": ["read"],
                    "exp": now + 60,
                    "aud": bad_aud,
                })
                .to_string(),
                &secret,
            );
            assert_eq!(
                verifier.verify_at(&tok, now),
                Err(AuthError::InvalidClaim("aud")),
                "expected InvalidClaim(aud) for aud={bad_aud}"
            );
        }

        // Valid optional aud (string or non-empty string array) succeeds when expected_audience is None
        for good_aud in [serde_json::json!("relay"), serde_json::json!(["a", "b"])] {
            let tok = raw_jwt_hs256(
                r#"{"alg":"HS256"}"#,
                &serde_json::json!({
                    "sub": "user-1",
                    "doc": sample_doc().to_hex(),
                    "scope": sample_scope().to_hex(),
                    "perms": ["read"],
                    "exp": now + 60,
                    "aud": good_aud,
                })
                .to_string(),
                &secret,
            );
            assert!(verifier.verify_at(&tok, now).is_ok());
        }
    }

    #[test]
    fn structural_permission_parses_serializes_and_is_not_implied_by_write() {
        let now = 1_700_000_100;
        let secret = sample_secret();
        let (ed_pkcs8, ed_pub) = generate_ed25519_keypair();
        let verifier = RoomTicketVerifier::new(vec![
            VerificationKey::hs256(Some("hs-s".into()), secret.clone()).unwrap(),
            VerificationKey::ed25519(Some("ed-s".into()), ed_pub).unwrap(),
        ])
        .unwrap()
        .with_issuer("https://auth.example.com")
        .with_audience("arcanine-relay");

        // ["read", "write"] never implies structural.
        let rw = TicketPermissions::from_strings(["read", "write"]).unwrap();
        assert!(rw.read);
        assert!(rw.write);
        assert!(!rw.structural);
        assert!(!rw.allows_structural());
        assert!(!rw.authoring_privileges().structural);
        assert_eq!(rw.to_strings(), vec!["read", "write"]);

        // None of the other non-structural permissions imply structural.
        let all_non_structural =
            TicketPermissions::from_strings(["read", "write", "comment", "seal", "presence"])
                .unwrap();
        assert!(!all_non_structural.structural);
        assert!(!all_non_structural.allows_structural());

        // Explicit ["read", "write", "structural"] grants structural and round-trips.
        let rws = TicketPermissions::from_strings(["read", "write", "structural"]).unwrap();
        assert!(rws.read);
        assert!(rws.write);
        assert!(rws.structural);
        assert!(rws.allows_structural());
        assert!(rws.authoring_privileges().structural);
        assert_eq!(rws.to_strings(), vec!["read", "write", "structural"]);

        // Standalone ["structural"] grants structural without implying read/write/presence.
        let only_structural = TicketPermissions::from_strings(["structural"]).unwrap();
        assert!(only_structural.allows_structural());
        assert!(!only_structural.read);
        assert!(!only_structural.write);
        assert!(!only_structural.allows_presence());
        assert_eq!(only_structural.to_strings(), vec!["structural"]);

        // Unknown / case-mismatched perms still fail closed.
        for bad in ["STRUCTURAL", "structural_write", "admin", ""] {
            assert_eq!(
                TicketPermissions::from_strings(["read", bad]),
                Err(AuthError::InvalidClaim("perms")),
                "expected InvalidClaim(perms) for {bad:?}"
            );
        }

        // End-to-end HS256 & Ed25519 JWT signing + verification with structural=true vs false.
        let mut claims = sample_claims(now + 60);
        claims.permissions = rws;
        let hs_tok = sign_room_ticket_hs256(&claims, &secret, Some("hs-s")).unwrap();
        let ed_tok = sign_room_ticket_ed25519(&claims, &ed_pkcs8, Some("ed-s")).unwrap();
        let hs_auth = verifier.verify_at(&hs_tok, now).unwrap();
        let ed_auth = verifier.verify_at(&ed_tok, now).unwrap();
        assert!(hs_auth.permissions.structural);
        assert!(hs_auth.permissions.allows_structural());
        assert_eq!(ed_auth, hs_auth);

        // Raw JWT payloads with ["read", "write"] vs ["read", "write", "structural"] vs unknown.
        let raw_rw = raw_jwt_hs256(
            r#"{"alg":"HS256","kid":"hs-s"}"#,
            &serde_json::json!({
                "sub": "user-1",
                "doc": sample_doc().to_hex(),
                "scope": sample_scope().to_hex(),
                "perms": ["read", "write"],
                "exp": now + 60,
                "iss": "https://auth.example.com",
                "aud": "arcanine-relay",
            })
            .to_string(),
            &secret,
        );
        let auth_rw = verifier.verify_at(&raw_rw, now).unwrap();
        assert!(!auth_rw.permissions.allows_structural());

        let raw_rws = raw_jwt_hs256(
            r#"{"alg":"HS256","kid":"hs-s"}"#,
            &serde_json::json!({
                "sub": "seeder-1",
                "doc": sample_doc().to_hex(),
                "scope": sample_scope().to_hex(),
                "perms": ["read", "write", "structural"],
                "exp": now + 60,
                "iss": "https://auth.example.com",
                "aud": "arcanine-relay",
            })
            .to_string(),
            &secret,
        );
        let auth_rws = verifier.verify_at(&raw_rws, now).unwrap();
        assert!(auth_rws.permissions.allows_structural());

        let raw_unknown = raw_jwt_hs256(
            r#"{"alg":"HS256","kid":"hs-s"}"#,
            &serde_json::json!({
                "sub": "user-1",
                "doc": sample_doc().to_hex(),
                "scope": sample_scope().to_hex(),
                "perms": ["read", "write", "structural", "superuser"],
                "exp": now + 60,
                "iss": "https://auth.example.com",
                "aud": "arcanine-relay",
            })
            .to_string(),
            &secret,
        );
        assert_eq!(
            verifier.verify_at(&raw_unknown, now),
            Err(AuthError::InvalidClaim("perms"))
        );
    }
}
