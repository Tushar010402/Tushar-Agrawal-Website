//! Experimental hybrid request authorization gate.
//!
//! This module is not a complete identity service. Its security depends on a
//! trusted issuer, trusted routing and policy context, and an authoritative
//! state adapter implementing the atomic contract below. No fallback to
//! classical proofs, missing revocation checks, or missing replay checks.

use crate::crypto::{
    constant_time_eq, sha256, DualSignature, IssuerSigningKeys, IssuerVerifyingKeys,
    DUAL_SIGNATURE_SIZE,
};
use crate::error::{QAuthError, Result};
use crate::policy::{Effect, EvaluationContext, PolicyEngine};
use crate::token::{ProofBinding, QToken, QTokenPayload, QTokenValidator};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const PROOF_DOMAIN: &[u8] = b"QAuth/hybrid-request/v3\0";
const PROOF_VERSION: u8 = 3;
const PROOF_MAX_AGE_MS: u64 = 60_000;
const MAX_METHOD_BYTES: usize = 32;
const MAX_TARGET_BYTES: usize = 8192;
const PROOF_BYTES: usize = 1 + 8 + 16 + DUAL_SIGNATURE_SIZE;
const PROOF_ENCODED_MAX: usize = (PROOF_BYTES * 4).div_ceil(3);

/// Request data captured at the trusted HTTP enforcement boundary.
/// The target is the exact HTTPS scheme, authority, path and query; the
/// deployment must define and test canonicalization across proxies.
pub struct RequestInput<'a> {
    /// Actual HTTP method, not a client assertion about the method.
    pub method: &'a str,
    /// Exact external target, including query.
    pub target: &'a str,
    /// Actual raw body bytes, distinguishing absent from empty.
    pub body: Option<&'a [u8]>,
}

fn now_ms() -> Result<u64> {
    u64::try_from(Utc::now().timestamp_millis()).map_err(|_| QAuthError::InvalidProof)
}

fn transcript(
    timestamp: u64,
    nonce: &[u8; 16],
    client_id: &[u8; 32],
    token_digest: &[u8; 32],
    request: &RequestInput<'_>,
) -> Result<Vec<u8>> {
    if request.method.is_empty()
        || request.method.len() > MAX_METHOD_BYTES
        || !request
            .method
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b == b'-')
        || request.target.len() > MAX_TARGET_BYTES
        || !request.target.starts_with("https://")
        || request.target.contains('#')
        || request
            .target
            .bytes()
            .any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err(QAuthError::InvalidProof);
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(PROOF_DOMAIN);
    bytes.push(PROOF_VERSION);
    bytes.extend_from_slice(&timestamp.to_be_bytes());
    bytes.extend_from_slice(nonce);
    bytes.extend_from_slice(client_id);
    bytes.extend_from_slice(&(request.method.len() as u32).to_be_bytes());
    bytes.extend_from_slice(request.method.as_bytes());
    bytes.extend_from_slice(&(request.target.len() as u32).to_be_bytes());
    bytes.extend_from_slice(request.target.as_bytes());
    bytes.push(u8::from(request.body.is_some()));
    bytes.extend_from_slice(&sha256(request.body.unwrap_or_default()));
    bytes.extend_from_slice(token_digest);
    Ok(bytes)
}

/// Versioned request proof containing both signature components.
pub struct HybridRequestProof {
    timestamp: u64,
    nonce: [u8; 16],
    signature: DualSignature,
}

impl HybridRequestProof {
    /// Sign an exact request with both client private keys. The existing
    /// IssuerSigningKeys container is reused as a hybrid keypair type; clients
    /// must generate independent keys and never receive issuer private keys.
    pub fn create(
        client: &IssuerSigningKeys,
        token: &str,
        request: &RequestInput<'_>,
    ) -> Result<Self> {
        let timestamp = now_ms()?;
        let nonce = rand::random();
        let message = transcript(
            timestamp,
            &nonce,
            &client.key_id(),
            &token_reference(token),
            request,
        )?;
        let signature = client.sign(&message);
        if signature.to_bytes().len() != DUAL_SIGNATURE_SIZE {
            return Err(QAuthError::CryptoError);
        }
        Ok(Self {
            timestamp,
            nonce,
            signature,
        })
    }

    /// Encode the fixed-size proof as unpadded base64url.
    pub fn encode(&self) -> String {
        let mut bytes = Vec::with_capacity(PROOF_BYTES);
        bytes.push(PROOF_VERSION);
        bytes.extend_from_slice(&self.timestamp.to_be_bytes());
        bytes.extend_from_slice(&self.nonce);
        bytes.extend_from_slice(&self.signature.to_bytes());
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// Reject wrong versions, malformed or noncanonical proof encodings.
    pub fn decode(encoded: &str) -> Result<Self> {
        if encoded.len() != PROOF_ENCODED_MAX {
            return Err(QAuthError::InvalidProof);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| QAuthError::InvalidProof)?;
        if bytes.len() != PROOF_BYTES
            || bytes[0] != PROOF_VERSION
            || URL_SAFE_NO_PAD.encode(&bytes) != encoded
        {
            return Err(QAuthError::InvalidProof);
        }
        let timestamp = u64::from_be_bytes(
            bytes[1..9]
                .try_into()
                .map_err(|_| QAuthError::InvalidProof)?,
        );
        let nonce = bytes[9..25]
            .try_into()
            .map_err(|_| QAuthError::InvalidProof)?;
        let signature = DualSignature::from_bytes(&bytes[25..])?;
        Ok(Self {
            timestamp,
            nonce,
            signature,
        })
    }

    #[cfg_attr(not(feature = "postgres-state"), allow(dead_code))]
    pub(crate) fn nonce(&self) -> [u8; 16] {
        self.nonce
    }

    /// Used by the purpose-bound proofs (code exchange, sessions, enrollment).
    #[cfg_attr(not(feature = "postgres-state"), allow(dead_code))]
    pub(crate) fn verify(
        &self,
        client: &IssuerVerifyingKeys,
        token_digest: &[u8; 32],
        request: &RequestInput<'_>,
    ) -> Result<u64> {
        self.verify_for(client, &client.key_id(), token_digest, request)
    }

    /// As verify, with the caller-computed key ID of `client` (the gate
    /// derives it once per request; it is a hash over both public keys).
    fn verify_for(
        &self,
        client: &IssuerVerifyingKeys,
        client_id: &[u8; 32],
        token_digest: &[u8; 32],
        request: &RequestInput<'_>,
    ) -> Result<u64> {
        if now_ms()?.abs_diff(self.timestamp) > PROOF_MAX_AGE_MS {
            return Err(QAuthError::InvalidProof);
        }
        let message = transcript(
            self.timestamp,
            &self.nonce,
            client_id,
            token_digest,
            request,
        )?;
        client
            .verify(&message, &self.signature)
            .map_err(|_| QAuthError::InvalidProof)?;
        self.timestamp
            .checked_add(PROOF_MAX_AGE_MS)
            .ok_or(QAuthError::InvalidProof)
    }
}

/// Length of an encoded token reference (unpadded base64url of SHA-256).
pub const TOKEN_REFERENCE_ENCODED_LEN: usize = 43;

/// Reference to an exact encoded access token: SHA-256 of its encoded form.
/// The request proof transcript already commits to this digest, so a proof is
/// valid for a full and a referenced presentation of the same token alike.
pub fn token_reference(encoded_token: &str) -> [u8; 32] {
    sha256(encoded_token.as_bytes())
}

/// Encode a token reference (or a client key ID) as unpadded base64url.
pub fn encode_reference(reference: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(reference)
}

/// Decode a canonical 43-character base64url reference.
pub fn decode_reference(encoded: &str) -> Result<[u8; 32]> {
    if encoded.len() != TOKEN_REFERENCE_ENCODED_LEN {
        return Err(QAuthError::InvalidProof);
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| QAuthError::InvalidProof)?;
    let reference: [u8; 32] = bytes.try_into().map_err(|_| QAuthError::InvalidProof)?;
    if encode_reference(&reference) != encoded {
        return Err(QAuthError::InvalidProof);
    }
    Ok(reference)
}

/// How the access token arrives on a resource request (experimental compact
/// presentation; see spec/EXPERIMENTAL-COMPACT-PRESENTATION.md).
pub enum TokenPresentation<'a> {
    /// The complete encoded token.
    Full(&'a str),
    /// SHA-256 of an exact encoded token this verifier has already fully
    /// verified. Unknown references are refused with PresentationRequired.
    Reference(&'a [u8; 32]),
}

#[derive(Clone)]
struct CachedToken {
    context: [u8; 32],
    issuer_key_id: [u8; 32],
    payload: Arc<QTokenPayload>,
    binding: ProofBinding,
}

/// Bounded per-process cache of immutable token verification results:
/// signatures, decryption and claim structure, keyed by the exact token digest
/// and the validator fingerprint. It never caches authorization outcomes:
/// time, binding, request proof, policy, revocation and replay are evaluated
/// on every request. Entries are inserted only after a fully successful
/// authorization. When full, expired entries are dropped; if still full, new
/// results are simply not cached (the client keeps presenting full tokens).
pub struct TokenVerificationCache {
    entries: Mutex<HashMap<[u8; 32], CachedToken>>,
    capacity: usize,
}

impl TokenVerificationCache {
    /// Create a cache holding at most `capacity` verified tokens.
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            capacity,
        }
    }

    /// Issuer signing key ID of a cached token, so the caller can select (and
    /// confirm the continued validity of) the key set before authorizing.
    pub fn issuer_key_id(&self, reference: &[u8; 32]) -> Option<[u8; 32]> {
        self.entries
            .lock()
            .ok()?
            .get(reference)
            .map(|e| e.issuer_key_id)
    }

    /// Number of cached verification results.
    pub fn len(&self) -> usize {
        self.entries.lock().map(|e| e.len()).unwrap_or(0)
    }

    /// True when nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drop every cached result (for example after an issuer key change).
    pub fn clear(&self) {
        if let Ok(mut e) = self.entries.lock() {
            e.clear();
        }
    }

    fn get(&self, reference: &[u8; 32], context: &[u8; 32]) -> Option<CachedToken> {
        let entries = self.entries.lock().ok()?;
        let entry = entries.get(reference)?;
        constant_time_eq(&entry.context, context).then(|| entry.clone())
    }

    fn insert(&self, reference: [u8; 32], entry: CachedToken) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        if entries.len() >= self.capacity && !entries.contains_key(&reference) {
            let now = Utc::now().timestamp();
            entries.retain(|_, e| e.payload.exp > now);
            if entries.len() >= self.capacity {
                return;
            }
        }
        entries.insert(reference, entry);
    }
}

/// Bounded per-process cache of client hybrid public keys by key ID. The key
/// ID is SHA-256 over both public keys (domain separated), so a cached entry
/// is exactly the key set the ID commits to; tokens bind the key ID.
pub struct ClientKeyCache {
    entries: Mutex<HashMap<[u8; 32], IssuerVerifyingKeys>>,
    capacity: usize,
}

impl ClientKeyCache {
    /// Create a cache holding at most `capacity` client key sets.
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            capacity,
        }
    }

    /// Look up a key set by its hybrid key ID.
    pub fn get(&self, key_id: &[u8; 32]) -> Option<IssuerVerifyingKeys> {
        self.entries.lock().ok()?.get(key_id).cloned()
    }

    /// Remember a key set (call only after it authorized a request).
    pub fn insert(&self, keys: &IssuerVerifyingKeys) {
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() < self.capacity || entries.contains_key(&keys.key_id()) {
                entries.insert(keys.key_id(), keys.clone());
            }
        }
    }

    /// Number of cached key sets.
    pub fn len(&self) -> usize {
        self.entries.lock().map(|e| e.len()).unwrap_or(0)
    }

    /// True when nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Authenticated identities for one authoritative state transaction.
pub struct SecurityCheck<'a> {
    /// Tenant selected by trusted resource routing.
    pub tenant: &'a str,
    /// Verified issuer.
    pub issuer: &'a str,
    /// Verified subject.
    pub subject: &'a [u8],
    /// Verified grant identifier (32 lowercase hexadecimal characters).
    pub grant_id: &'a str,
    /// Verified token revocation ID.
    pub revocation_id: &'a [u8; 16],
    /// Verified token issuance timestamp (seconds).
    pub issued_at: i64,
    /// Verified token not-before timestamp (seconds).
    pub not_before: i64,
    /// Verified token expiration timestamp (seconds).
    pub token_expires_at: i64,
    /// Hybrid client key ID.
    pub client_id: [u8; 32],
    /// Signed proof nonce.
    pub nonce: [u8; 16],
    /// Signed proof timestamp in milliseconds.
    pub proof_timestamp_ms: u64,
    /// Last allowed proof acceptance instant (milliseconds, inclusive).
    pub proof_expires_at_ms: u64,
    /// Issuer key ID from the verified token header (or the cached
    /// verification). Durable state refuses keys its registry marks
    /// compromised, so compromise applies on every instance at once.
    pub issuer_key_id: [u8; 32],
}

/// Authoritative state adapter; production requires durable shared state.
/// Implementations MUST atomically check current token/subject/client/grant
/// revocation, expiration, and nonce uniqueness, then reserve the nonce
/// through its full acceptance window. Return false for a denial, Err for
/// dependency failure, never true for an unavailable or uncertain lookup.
pub trait RequestSecurityState: Send + Sync {
    /// Perform the check and nonce reservation as one atomic operation.
    fn check_and_consume(&self, check: &SecurityCheck<'_>) -> Result<bool>;
}

/// Optional binding inputs derived from verified server-side observations.
#[derive(Default)]
pub struct TrustedBindings<'a> {
    /// Device key from verified enrollment/attestation, never raw untrusted headers.
    pub device_key: Option<&'a [u8; 32]>,
    /// IP binding hash computed by a trusted server according to issuer policy.
    pub ip_hash: Option<&'a [u8; 32]>,
}

/// Authorization evidence returned only by the complete gate.
pub struct AuthorizedRequest {
    claims: QTokenPayload,
}

impl AuthorizedRequest {
    /// Verified token claims of the authorized request.
    pub fn claims(&self) -> &QTokenPayload {
        &self.claims
    }
}

/// High-level experimental resource request validator.
pub struct RequestValidator<'a> {
    tokens: &'a QTokenValidator,
    policies: &'a PolicyEngine,
    state: &'a dyn RequestSecurityState,
    tenant: &'a str,
    cache: Option<&'a TokenVerificationCache>,
}

impl<'a> RequestValidator<'a> {
    /// Construct with tenant-scoped trusted policies and authoritative state.
    pub fn new(
        tokens: &'a QTokenValidator,
        policies: &'a PolicyEngine,
        state: &'a dyn RequestSecurityState,
        tenant: &'a str,
    ) -> Result<Self> {
        if tenant.is_empty() {
            return Err(QAuthError::InvalidInput("Empty tenant".into()));
        }
        Ok(Self {
            tokens,
            policies,
            state,
            tenant,
            cache: None,
        })
    }

    /// Enable the experimental compact presentation: successful full
    /// verifications are cached and references to them are accepted.
    pub fn with_cache(mut self, cache: &'a TokenVerificationCache) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Validate a resource request. Policy action/resource/environment and
    /// device/MFA/IP evidence must come from trusted server context, not
    /// client-controlled headers. Subject attributes are reconstructed from
    /// authenticated token claims. No business handler should execute unless
    /// this returns success.
    pub fn authorize(
        &self,
        encoded_token: &str,
        encoded_proof: &str,
        client: &IssuerVerifyingKeys,
        request: &RequestInput<'_>,
        bindings: TrustedBindings<'_>,
        context: EvaluationContext,
    ) -> Result<AuthorizedRequest> {
        self.authorize_presented(
            TokenPresentation::Full(encoded_token),
            encoded_proof,
            client,
            request,
            bindings,
            context,
        )
    }

    /// Validate a resource request whose token is presented in full or by
    /// reference. A reference reuses only the cached immutable verification
    /// (signatures, decryption, claim structure) of the identical token under
    /// the identical validator fingerprint; every other check runs as for a
    /// full presentation.
    pub fn authorize_presented(
        &self,
        presentation: TokenPresentation<'_>,
        encoded_proof: &str,
        client: &IssuerVerifyingKeys,
        request: &RequestInput<'_>,
        bindings: TrustedBindings<'_>,
        mut context: EvaluationContext,
    ) -> Result<AuthorizedRequest> {
        let (reference, verified) = match presentation {
            TokenPresentation::Full(encoded_token) => {
                let token = QToken::decode(encoded_token)?;
                let validated = self.tokens.validate(&token)?;
                (
                    token_reference(encoded_token),
                    CachedToken {
                        context: self.tokens.context_id(),
                        issuer_key_id: validated.header.key_id,
                        payload: Arc::new(validated.payload),
                        binding: validated.binding,
                    },
                )
            },
            TokenPresentation::Reference(reference) => {
                let cache = self
                    .cache
                    .ok_or(QAuthError::PresentationRequired("token"))?;
                let cached = cache
                    .get(reference, &self.tokens.context_id())
                    .ok_or(QAuthError::PresentationRequired("token"))?;
                self.tokens.check_times(&cached.payload)?;
                (*reference, cached)
            },
        };
        let payload: &QTokenPayload = &verified.payload;
        let binding = &verified.binding;
        if payload.cst.get("tenant").and_then(|v| v.as_str()) != Some(self.tenant) {
            return Err(QAuthError::InvalidProof);
        }
        let grant_id = payload
            .cst
            .get("grant")
            .and_then(|v| v.as_str())
            .filter(|v| {
                v.len() == 32
                    && v.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .ok_or(QAuthError::InvalidProof)?;
        let client_id = client.key_id();
        if binding.device_key != [0u8; 32] && bindings.device_key.is_none() {
            return Err(QAuthError::InvalidProof);
        }
        binding.verify(&client_id, bindings.device_key)?;
        if binding.ip_hash != [0u8; 32] {
            let observed = bindings.ip_hash.ok_or(QAuthError::InvalidProof)?;
            if !constant_time_eq(&binding.ip_hash, observed) {
                return Err(QAuthError::InvalidProof);
            }
        }
        let proof = HybridRequestProof::decode(encoded_proof)?;
        let expires = proof.verify_for(client, &client_id, &reference, request)?;

        context.subject = Default::default();
        context.subject.id =
            String::from_utf8(payload.sub.clone()).map_err(|_| QAuthError::InvalidProof)?;
        context.subject.attributes = payload.cst.clone();
        context.subject.email = payload
            .cst
            .get("email")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        if let Some(roles) = payload.cst.get("roles").and_then(|v| v.as_array()) {
            context.subject.roles = roles
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        if let Some(groups) = payload.cst.get("groups").and_then(|v| v.as_array()) {
            context.subject.groups = groups
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        context.request.method = Some(request.method.to_owned());
        context.request.timestamp = Utc::now();
        if context.resource.path.is_empty() || context.request.action.is_empty() {
            return Err(QAuthError::PolicyError(
                "Missing trusted resource or action".into(),
            ));
        }
        let policy = self
            .policies
            .get_policy(&payload.pol)
            .ok_or_else(|| QAuthError::PolicyError("Unregistered policy".into()))?;
        if policy.issuer != payload.iss {
            return Err(QAuthError::PolicyError("Policy issuer mismatch".into()));
        }
        let decision = self.policies.evaluate(&payload.pol, &context)?;
        if decision.effect != Effect::Allow {
            return Err(QAuthError::PolicyError("Access denied".into()));
        }
        // No successful decision when the state backend is unavailable.
        let check = SecurityCheck {
            tenant: self.tenant,
            issuer: &payload.iss,
            subject: &payload.sub,
            grant_id,
            revocation_id: &payload.rid,
            issued_at: payload.iat,
            not_before: payload.nbf,
            token_expires_at: payload.exp,
            client_id,
            nonce: proof.nonce,
            proof_timestamp_ms: proof.timestamp,
            proof_expires_at_ms: expires,
            issuer_key_id: verified.issuer_key_id,
        };
        if now_ms()?.abs_diff(proof.timestamp) > PROOF_MAX_AGE_MS
            || Utc::now().timestamp() >= payload.exp
            || !self.state.check_and_consume(&check)?
        {
            return Err(QAuthError::InvalidProof);
        }
        if let Some(cache) = self.cache {
            cache.insert(reference, verified.clone());
        }
        Ok(AuthorizedRequest {
            claims: payload.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::EncryptionKey;
    use crate::token::QTokenBuilder;
    use std::collections::HashSet;
    use std::sync::Mutex;

    #[derive(Default)]
    struct TestState(Mutex<HashSet<([u8; 32], [u8; 16])>>);

    impl RequestSecurityState for TestState {
        fn check_and_consume(&self, check: &SecurityCheck<'_>) -> Result<bool> {
            Ok(self
                .0
                .lock()
                .map_err(|_| QAuthError::InvalidProof)?
                .insert((check.client_id, check.nonce)))
        }
    }

    fn public(keys: &IssuerSigningKeys) -> IssuerVerifyingKeys {
        IssuerVerifyingKeys::from_bytes(
            &keys.ed25519.public_key_bytes(),
            &keys.mldsa.public_key_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn hybrid_gate_requires_binding_policy_and_fresh_proof() {
        let issuer = IssuerSigningKeys::generate();
        let client = IssuerSigningKeys::generate();
        let client_public = public(&client);
        let enc = EncryptionKey::generate();
        let token = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:test")
            .claim("tenant", serde_json::json!("tenant-a"))
            .claim(
                "grant",
                serde_json::json!("0123456789abcdef0123456789abcdef"),
            )
            .hybrid_client(&client_public)
            .build(&issuer, &enc)
            .unwrap()
            .encode();
        let tokens = QTokenValidator::new(
            public(&issuer),
            enc,
            "https://auth.example.com".into(),
            "https://api.example.com".into(),
        );
        let mut policies = PolicyEngine::new();
        policies
            .load_policy_json(
                r#"{
            "id":"urn:qauth:policy:test","version":"2026-12-13",
            "issuer":"https://auth.example.com",
            "rules":[{"effect":"allow","resources":["projects/*"],"actions":["read"]}]
        }"#,
            )
            .unwrap();
        let state = TestState::default();
        let gate = RequestValidator::new(&tokens, &policies, &state, "tenant-a").unwrap();
        let input = RequestInput {
            method: "GET",
            target: "https://api.example.com/projects/1",
            body: None,
        };
        let proof = HybridRequestProof::create(&client, &token, &input)
            .unwrap()
            .encode();
        let mut context = EvaluationContext::default();
        context.resource.path = "projects/1".into();
        context.request.action = "read".into();
        let other = IssuerSigningKeys::generate();
        assert!(gate
            .authorize(
                &token,
                &proof,
                &public(&other),
                &input,
                TrustedBindings::default(),
                context.clone()
            )
            .is_err());
        let changed = RequestInput {
            method: "GET",
            target: "https://api.example.com/projects/2",
            body: None,
        };
        assert!(gate
            .authorize(
                &token,
                &proof,
                &client_public,
                &changed,
                TrustedBindings::default(),
                context.clone()
            )
            .is_err());
        let mut denied = context.clone();
        denied.request.action = "delete".into();
        assert!(gate
            .authorize(
                &token,
                &proof,
                &client_public,
                &input,
                TrustedBindings::default(),
                denied
            )
            .is_err());
        let wrong_tenant = RequestValidator::new(&tokens, &policies, &state, "tenant-b").unwrap();
        assert!(wrong_tenant
            .authorize(
                &token,
                &proof,
                &client_public,
                &input,
                TrustedBindings::default(),
                context.clone()
            )
            .is_err());
        assert!(gate
            .authorize(
                &token,
                &proof,
                &client_public,
                &input,
                TrustedBindings::default(),
                context.clone()
            )
            .is_ok());
        assert!(gate
            .authorize(
                &token,
                &proof,
                &client_public,
                &input,
                TrustedBindings::default(),
                context
            )
            .is_err());
    }

    struct Fixture {
        issuer: IssuerSigningKeys,
        client: IssuerSigningKeys,
        enc: [u8; 32],
        policies: PolicyEngine,
    }

    fn fixture() -> Fixture {
        let mut policies = PolicyEngine::new();
        policies
            .load_policy_json(
                r#"{"id":"urn:qauth:policy:test","version":"1","issuer":"https://auth.example.com",
                "rules":[{"effect":"allow","resources":["payments"],"actions":["pay"]}]}"#,
            )
            .unwrap();
        Fixture {
            issuer: IssuerSigningKeys::generate(),
            client: IssuerSigningKeys::generate(),
            enc: EncryptionKey::generate().to_bytes(),
            policies,
        }
    }

    fn token_for(f: &Fixture) -> String {
        QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:test")
            .claim("tenant", serde_json::json!("tenant-a"))
            .claim(
                "grant",
                serde_json::json!("0123456789abcdef0123456789abcdef"),
            )
            .hybrid_client(&public(&f.client))
            .build(&f.issuer, &EncryptionKey::from_bytes(f.enc))
            .unwrap()
            .encode()
    }

    fn validator(f: &Fixture, audience: &str) -> QTokenValidator {
        QTokenValidator::new(
            public(&f.issuer),
            EncryptionKey::from_bytes(f.enc),
            "https://auth.example.com".into(),
            audience.into(),
        )
    }

    fn pay_context() -> EvaluationContext {
        let mut context = EvaluationContext::default();
        context.resource.path = "payments".into();
        context.request.action = "pay".into();
        context
    }

    const BODY: &[u8] = br#"{"amount_minor":1250,"currency":"EUR","recipient":"acct-7"}"#;

    fn pay(body: &[u8]) -> RequestInput<'_> {
        RequestInput {
            method: "POST",
            target: "https://api.example.com/payments",
            body: Some(body),
        }
    }

    #[test]
    fn token_reference_encoding_is_canonical() {
        let r = token_reference("token");
        let e = encode_reference(&r);
        assert_eq!(e.len(), TOKEN_REFERENCE_ENCODED_LEN);
        assert_eq!(decode_reference(&e).unwrap(), r);
        assert!(decode_reference(&e[..42]).is_err());
        assert!(decode_reference(&format!("{e}A")).is_err());
        // Non-canonical final character (spare bits set) is refused.
        let mut bad = e.clone().into_bytes();
        bad[42] = if bad[42] == b'A' { b'B' } else { b'A' };
        let bad = String::from_utf8(bad).unwrap();
        assert!(decode_reference(&bad).is_err() || decode_reference(&bad).unwrap() != r);
    }

    #[test]
    fn compact_reference_requires_a_prior_full_success_and_keeps_every_live_check() {
        let f = fixture();
        let token = token_for(&f);
        let reference = token_reference(&token);
        let tokens = validator(&f, "https://api.example.com");
        let state = TestState::default();
        let cache = TokenVerificationCache::new(16);
        let gate = RequestValidator::new(&tokens, &f.policies, &state, "tenant-a")
            .unwrap()
            .with_cache(&cache);
        let client = public(&f.client);
        let proof = |body: &[u8]| {
            HybridRequestProof::create(&f.client, &token, &pay(body))
                .unwrap()
                .encode()
        };
        let by_ref = |proof: &str, input: &RequestInput<'_>| {
            gate.authorize_presented(
                TokenPresentation::Reference(&reference),
                proof,
                &client,
                input,
                TrustedBindings::default(),
                pay_context(),
            )
        };

        // 1. Unknown reference: a presentation request, never an acceptance.
        let p1 = proof(BODY);
        assert!(matches!(
            by_ref(&p1, &pay(BODY)),
            Err(QAuthError::PresentationRequired("token"))
        ));
        // 2. A failed full authorization (tampered body) caches nothing.
        assert!(gate
            .authorize(
                &token,
                &p1,
                &client,
                &pay(b"{\"amount_minor\":999999}"),
                TrustedBindings::default(),
                pay_context()
            )
            .is_err());
        assert!(cache.is_empty());
        // 3. The miss did not consume the nonce: the same proof now succeeds
        //    with the full token (client retry needs no new signature).
        assert!(gate
            .authorize(
                &token,
                &p1,
                &client,
                &pay(BODY),
                TrustedBindings::default(),
                pay_context()
            )
            .is_ok());
        assert_eq!(cache.len(), 1);
        // 4. A fresh proof by reference succeeds ...
        let p2 = proof(BODY);
        assert!(by_ref(&p2, &pay(BODY)).is_ok());
        // ... and is single-use (replay refused by the state).
        assert!(by_ref(&p2, &pay(BODY)).is_err());
        // 5. Body, target and key binding are still enforced by reference.
        let p3 = proof(BODY);
        assert!(by_ref(&p3, &pay(b"{}")).is_err());
        let other = IssuerSigningKeys::generate();
        let p4 = HybridRequestProof::create(&other, &token, &pay(BODY))
            .unwrap()
            .encode();
        assert!(gate
            .authorize_presented(
                TokenPresentation::Reference(&reference),
                &p4,
                &public(&other),
                &pay(BODY),
                TrustedBindings::default(),
                pay_context()
            )
            .is_err());
        // 6. Policy is evaluated live.
        let p5 = proof(BODY);
        let mut denied = pay_context();
        denied.request.action = "refund".into();
        assert!(matches!(
            gate.authorize_presented(
                TokenPresentation::Reference(&reference),
                &p5,
                &client,
                &pay(BODY),
                TrustedBindings::default(),
                denied
            ),
            Err(QAuthError::PolicyError(_))
        ));
        // 7. A validator with a different context (audience) cannot use it.
        let elsewhere = validator(&f, "https://other.example.com");
        let other_gate = RequestValidator::new(&elsewhere, &f.policies, &state, "tenant-a")
            .unwrap()
            .with_cache(&cache);
        let p6 = proof(BODY);
        assert!(matches!(
            other_gate.authorize_presented(
                TokenPresentation::Reference(&reference),
                &p6,
                &client,
                &pay(BODY),
                TrustedBindings::default(),
                pay_context()
            ),
            Err(QAuthError::PresentationRequired("token"))
        ));
        // 8. Without a cache, references are never accepted.
        let plain = RequestValidator::new(&tokens, &f.policies, &state, "tenant-a").unwrap();
        assert!(matches!(
            plain.authorize_presented(
                TokenPresentation::Reference(&reference),
                &p6,
                &client,
                &pay(BODY),
                TrustedBindings::default(),
                pay_context()
            ),
            Err(QAuthError::PresentationRequired("token"))
        ));
    }

    #[test]
    fn verification_caches_are_bounded() {
        let f = fixture();
        let tokens = validator(&f, "https://api.example.com");
        let state = TestState::default();
        let cache = TokenVerificationCache::new(1);
        let gate = RequestValidator::new(&tokens, &f.policies, &state, "tenant-a")
            .unwrap()
            .with_cache(&cache);
        for _ in 0..3 {
            let token = token_for(&f);
            let proof = HybridRequestProof::create(&f.client, &token, &pay(BODY))
                .unwrap()
                .encode();
            assert!(gate
                .authorize(
                    &token,
                    &proof,
                    &public(&f.client),
                    &pay(BODY),
                    TrustedBindings::default(),
                    pay_context()
                )
                .is_ok());
        }
        assert_eq!(cache.len(), 1);
        let keys = ClientKeyCache::new(1);
        keys.insert(&public(&f.client));
        keys.insert(&public(&f.issuer));
        assert_eq!(keys.len(), 1);
        assert!(keys.get(&f.client.key_id()).is_some());
        assert!(keys.get(&f.issuer.key_id()).is_none());
    }
}
