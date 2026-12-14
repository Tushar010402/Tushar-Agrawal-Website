//! QToken implementation
//!
//! Implements the QToken format as specified in QTOKEN-FORMAT.md

use crate::crypto::{
    sha256, DualSignature, EncryptedData, EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys,
    DUAL_SIGNATURE_SIZE, KEY_ID_SIZE,
};
use crate::error::{ErrorCode, QAuthError, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Experimental hardened envelope version; legacy v1 is intentionally rejected.
pub const QTOKEN_VERSION: u8 = 0x03;

// Domain separators for the experimental v3 transcript. This is not the
// final standardized hybrid profile (provider conformance and review are pending).
const TOKEN_SIGNATURE_DOMAIN: &[u8] = b"QAuth/QToken/v3/signature\0";
const TOKEN_AAD_DOMAIN: &[u8] = b"QAuth/QToken/v3/aad\0";
const MAX_ENCRYPTED_PAYLOAD_SIZE: usize = u16::MAX as usize;
const AEAD_OVERHEAD: usize =
    crate::crypto::XCHACHA20_NONCE_SIZE + crate::crypto::XCHACHA20_TAG_SIZE;
const MAX_TOKEN_SIZE: usize =
    HEADER_SIZE + 2 + MAX_ENCRYPTED_PAYLOAD_SIZE + DUAL_SIGNATURE_SIZE + PROOF_BINDING_SIZE;
const MAX_ENCODED_TOKEN_SIZE: usize = (MAX_TOKEN_SIZE * 4).div_ceil(3);

/// Header size in bytes (fixed)
pub const HEADER_SIZE: usize = 42;

/// Proof binding size in bytes (fixed)
pub const PROOF_BINDING_SIZE: usize = 96;

/// Token types
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum TokenType {
    /// Short-lived access token
    Access = 0x01,
    /// Long-lived refresh token
    Refresh = 0x02,
    /// Identity/ID token
    Identity = 0x03,
    /// Device registration token
    Device = 0x04,
}

impl TokenType {
    fn from_byte(byte: u8) -> Result<Self> {
        match byte {
            0x01 => Ok(Self::Access),
            0x02 => Ok(Self::Refresh),
            0x03 => Ok(Self::Identity),
            0x04 => Ok(Self::Device),
            _ => Err(ErrorCode::InvalidType.into()),
        }
    }
}

/// QToken header (42 bytes fixed)
#[derive(Debug, Clone)]
pub struct QTokenHeader {
    /// Protocol version (experimental hardened v3)
    pub version: u8,
    /// Token type
    pub token_type: TokenType,
    /// Key ID (SHA-256 of issuer public keys)
    pub key_id: [u8; KEY_ID_SIZE],
    /// Creation timestamp (Unix milliseconds)
    pub timestamp: u64,
}

impl QTokenHeader {
    /// Create a new header
    pub fn new(token_type: TokenType, key_id: [u8; KEY_ID_SIZE]) -> Self {
        Self {
            version: QTOKEN_VERSION,
            token_type,
            key_id,
            timestamp: Utc::now().timestamp_millis() as u64,
        }
    }

    /// Serialize to bytes
    pub fn to_bytes(&self) -> [u8; HEADER_SIZE] {
        let mut bytes = [0u8; HEADER_SIZE];
        bytes[0] = self.version;
        bytes[1] = self.token_type as u8;
        bytes[2..34].copy_from_slice(&self.key_id);
        bytes[34..42].copy_from_slice(&self.timestamp.to_be_bytes());
        bytes
    }

    /// Deserialize from bytes
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < HEADER_SIZE {
            return Err(QAuthError::InvalidInput("Header too short".into()));
        }

        let version = bytes[0];
        if version != QTOKEN_VERSION {
            return Err(ErrorCode::InvalidVersion.into());
        }

        let token_type = TokenType::from_byte(bytes[1])?;

        let key_id: [u8; KEY_ID_SIZE] = bytes[2..34]
            .try_into()
            .map_err(|_| QAuthError::InvalidInput("Invalid key ID".into()))?;

        let timestamp = u64::from_be_bytes(
            bytes[34..42]
                .try_into()
                .map_err(|_| QAuthError::InvalidInput("Invalid timestamp".into()))?,
        );

        Ok(Self {
            version,
            token_type,
            key_id,
            timestamp,
        })
    }
}

/// QToken payload (encrypted in final token)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QTokenPayload {
    /// Subject identifier (user ID)
    #[serde(with = "serde_bytes")]
    pub sub: Vec<u8>,
    /// Issuer identifier
    pub iss: String,
    /// Audience(s)
    pub aud: Vec<String>,
    /// Expiration time (Unix seconds)
    pub exp: i64,
    /// Issued at (Unix seconds)
    pub iat: i64,
    /// Not before (Unix seconds)
    pub nbf: i64,
    /// Unique token identifier
    #[serde(with = "serde_bytes")]
    pub jti: [u8; 16],
    /// Revocation ID
    #[serde(with = "serde_bytes")]
    pub rid: [u8; 16],
    /// Policy reference URN
    pub pol: String,
    /// Context hash
    #[serde(with = "serde_bytes")]
    pub ctx: [u8; 32],
    /// Custom claims
    #[serde(default)]
    pub cst: HashMap<String, serde_json::Value>,
}

impl QTokenPayload {
    /// Create a new payload
    pub fn new(
        subject: Vec<u8>,
        issuer: String,
        audience: Vec<String>,
        policy_ref: String,
        validity_seconds: i64,
    ) -> Self {
        let now = Utc::now().timestamp();
        Self {
            sub: subject,
            iss: issuer,
            aud: audience,
            exp: now + validity_seconds,
            iat: now,
            nbf: now,
            jti: rand::random(),
            rid: rand::random(),
            pol: policy_ref,
            ctx: [0u8; 32],
            cst: HashMap::new(),
        }
    }

    /// Set custom claims
    pub fn with_claims(mut self, claims: HashMap<String, serde_json::Value>) -> Self {
        self.cst = claims;
        self
    }

    /// Set context hash
    pub fn with_context(mut self, ctx: [u8; 32]) -> Self {
        self.ctx = ctx;
        self
    }

    /// Serialize to CBOR bytes
    pub fn to_cbor(&self) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        ciborium::into_writer(self, &mut buf)
            .map_err(|e| QAuthError::SerializationError(e.to_string()))?;
        Ok(buf)
    }

    /// Deserialize from CBOR bytes
    pub fn from_cbor(bytes: &[u8]) -> Result<Self> {
        ciborium::from_reader(bytes).map_err(|e| QAuthError::SerializationError(e.to_string()))
    }

    /// Check if token is expired
    pub fn is_expired(&self) -> bool {
        Utc::now().timestamp() > self.exp
    }

    /// Check if token is not yet valid
    pub fn is_not_yet_valid(&self) -> bool {
        Utc::now().timestamp() < self.nbf
    }
}

/// Proof binding (device + client key binding)
#[derive(Debug, Clone)]
pub struct ProofBinding {
    /// SHA-256 of device public key
    pub device_key: [u8; 32],
    /// SHA-256 of client ephemeral public key
    pub client_key: [u8; 32],
    /// Salted hash of client IP (or zeros if disabled)
    pub ip_hash: [u8; 32],
}

impl ProofBinding {
    /// Verify the binding against the presenting client key (and the
    /// verified device key, if one is provided).
    pub fn verify(&self, client_key: &[u8; 32], device_key: Option<&[u8; 32]>) -> Result<()> {
        let expected_client_hash = sha256(client_key);
        if !crate::crypto::constant_time_eq(&self.client_key, &expected_client_hash) {
            return Err(ErrorCode::BindingMismatch.into());
        }
        if let Some(dk) = device_key {
            let expected_device_hash = sha256(dk);
            if !crate::crypto::constant_time_eq(&self.device_key, &expected_device_hash) {
                return Err(ErrorCode::BindingMismatch.into());
            }
        }
        Ok(())
    }

    /// Create a new proof binding
    pub fn new(device_key: [u8; 32], client_key: [u8; 32], ip_hash: Option<[u8; 32]>) -> Self {
        Self {
            device_key,
            client_key,
            ip_hash: ip_hash.unwrap_or([0u8; 32]),
        }
    }

    /// Serialize to bytes
    pub fn to_bytes(&self) -> [u8; PROOF_BINDING_SIZE] {
        let mut bytes = [0u8; PROOF_BINDING_SIZE];
        bytes[0..32].copy_from_slice(&self.device_key);
        bytes[32..64].copy_from_slice(&self.client_key);
        bytes[64..96].copy_from_slice(&self.ip_hash);
        bytes
    }

    /// Deserialize from bytes
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != PROOF_BINDING_SIZE {
            return Err(QAuthError::InvalidInput(
                "Invalid proof binding length".into(),
            ));
        }

        let device_key: [u8; 32] = bytes[0..32].try_into().unwrap();
        let client_key: [u8; 32] = bytes[32..64].try_into().unwrap();
        let ip_hash: [u8; 32] = bytes[64..96].try_into().unwrap();

        Ok(Self {
            device_key,
            client_key,
            ip_hash,
        })
    }
}

/// Complete QToken
pub struct QToken {
    /// Token header
    pub header: QTokenHeader,
    /// Encrypted payload
    pub(crate) encrypted_payload: EncryptedData,
    /// Dual signature
    pub(crate) signature: DualSignature,
    /// Proof binding
    pub binding: ProofBinding,
}

impl QToken {
    fn associated_data(header: &QTokenHeader, binding: &ProofBinding) -> Vec<u8> {
        let mut aad = Vec::with_capacity(TOKEN_AAD_DOMAIN.len() + HEADER_SIZE + PROOF_BINDING_SIZE);
        aad.extend_from_slice(TOKEN_AAD_DOMAIN);
        aad.extend_from_slice(&header.to_bytes());
        aad.extend_from_slice(&binding.to_bytes());
        aad
    }

    fn signature_message(
        header: &QTokenHeader,
        encrypted_payload: &EncryptedData,
        binding: &ProofBinding,
    ) -> Result<Vec<u8>> {
        let encrypted = encrypted_payload.to_bytes();
        let len = u16::try_from(encrypted.len())
            .map_err(|_| QAuthError::InvalidInput("Encrypted payload too large".into()))?;
        if encrypted.len() < AEAD_OVERHEAD {
            return Err(QAuthError::InvalidInput(
                "Encrypted payload too short".into(),
            ));
        }
        let mut message = Vec::with_capacity(
            TOKEN_SIGNATURE_DOMAIN.len() + HEADER_SIZE + 2 + encrypted.len() + PROOF_BINDING_SIZE,
        );
        message.extend_from_slice(TOKEN_SIGNATURE_DOMAIN);
        message.extend_from_slice(&header.to_bytes());
        message.extend_from_slice(&len.to_be_bytes());
        message.extend_from_slice(&encrypted);
        message.extend_from_slice(&binding.to_bytes());
        Ok(message)
    }

    /// Create a new QToken
    pub fn create(
        token_type: TokenType,
        payload: &QTokenPayload,
        binding: ProofBinding,
        signing_keys: &IssuerSigningKeys,
        encryption_key: &EncryptionKey,
    ) -> Result<Self> {
        // Create header
        let header = QTokenHeader::new(token_type, signing_keys.key_id());

        // Serialize payload to CBOR
        let payload_bytes = payload.to_cbor()?;

        // The wire length is u16; reject oversized claims before encryption.
        if payload_bytes.len() > MAX_ENCRYPTED_PAYLOAD_SIZE - AEAD_OVERHEAD {
            return Err(QAuthError::InvalidInput("Token payload too large".into()));
        }

        // Authenticate the complete binding as AEAD associated data, not just the header.
        let aad = Self::associated_data(&header, &binding);
        let encrypted_payload = encryption_key.encrypt(&payload_bytes, &aad)?;

        // Both issuer signatures cover the domain, header, length, ciphertext and binding.
        let message = Self::signature_message(&header, &encrypted_payload, &binding)?;
        let signature = signing_keys.sign(&message);
        if signature.to_bytes().len() != DUAL_SIGNATURE_SIZE {
            return Err(QAuthError::CryptoError);
        }

        Ok(Self {
            header,
            encrypted_payload,
            signature,
            binding,
        })
    }

    /// Serialize to bytes
    pub fn to_bytes(&self) -> Vec<u8> {
        let encrypted_bytes = self.encrypted_payload.to_bytes();
        let signature_bytes = self.signature.to_bytes();
        let binding_bytes = self.binding.to_bytes();

        let encrypted_len = encrypted_bytes.len() as u16;

        let total_size =
            HEADER_SIZE + 2 + encrypted_bytes.len() + signature_bytes.len() + PROOF_BINDING_SIZE;
        let mut bytes = Vec::with_capacity(total_size);

        // Header
        bytes.extend_from_slice(&self.header.to_bytes());
        // Encrypted payload length (2 bytes big-endian)
        bytes.extend_from_slice(&encrypted_len.to_be_bytes());
        // Encrypted payload
        bytes.extend_from_slice(&encrypted_bytes);
        // Signature
        bytes.extend_from_slice(&signature_bytes);
        // Proof binding
        bytes.extend_from_slice(&binding_bytes);

        bytes
    }

    /// Deserialize from bytes
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < HEADER_SIZE + 2 {
            return Err(QAuthError::InvalidInput("Token too short".into()));
        }

        // Parse header
        let header = QTokenHeader::from_bytes(&bytes[..HEADER_SIZE])?;

        // Parse encrypted payload length
        let encrypted_len = u16::from_be_bytes(
            bytes[HEADER_SIZE..HEADER_SIZE + 2]
                .try_into()
                .map_err(|_| QAuthError::InvalidInput("Invalid length".into()))?,
        ) as usize;

        let encrypted_start = HEADER_SIZE + 2;
        let encrypted_end = encrypted_start + encrypted_len;

        if encrypted_len < AEAD_OVERHEAD
            || bytes.len() != encrypted_end + DUAL_SIGNATURE_SIZE + PROOF_BINDING_SIZE
        {
            return Err(QAuthError::InvalidInput("Invalid token length".into()));
        }

        // Parse encrypted payload
        let encrypted_payload = EncryptedData::from_bytes(&bytes[encrypted_start..encrypted_end])?;

        // Parse signature
        let sig_start = encrypted_end;
        let sig_end = sig_start + DUAL_SIGNATURE_SIZE;
        let signature = DualSignature::from_bytes(&bytes[sig_start..sig_end])?;

        // Parse proof binding
        let binding = ProofBinding::from_bytes(&bytes[sig_end..])?;

        Ok(Self {
            header,
            encrypted_payload,
            signature,
            binding,
        })
    }

    /// Encode to base64url string
    pub fn encode(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.to_bytes())
    }

    /// Decode from base64url string
    pub fn decode(s: &str) -> Result<Self> {
        if s.len() > MAX_ENCODED_TOKEN_SIZE {
            return Err(QAuthError::InvalidInput("Encoded token too large".into()));
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(s)
            .map_err(|e| QAuthError::SerializationError(e.to_string()))?;
        Self::from_bytes(&bytes)
    }

    /// Verify the token signatures
    pub fn verify_signatures(&self, verifying_keys: &IssuerVerifyingKeys) -> Result<()> {
        if self.header.version != QTOKEN_VERSION {
            return Err(ErrorCode::InvalidVersion.into());
        }

        // Verify key ID matches
        if self.header.key_id != verifying_keys.key_id() {
            return Err(ErrorCode::InvalidIssuer.into());
        }

        // Use the identical transcript as issuance, including every binding byte.
        let message =
            Self::signature_message(&self.header, &self.encrypted_payload, &self.binding)?;

        // Verify dual signature
        verifying_keys
            .verify(&message, &self.signature)
            .map_err(|_| ErrorCode::SignatureFailed)?;

        Ok(())
    }

    /// Decrypt and extract the payload
    pub fn decrypt_payload(&self, encryption_key: &EncryptionKey) -> Result<QTokenPayload> {
        if self.header.version != QTOKEN_VERSION {
            return Err(ErrorCode::InvalidVersion.into());
        }
        let aad = Self::associated_data(&self.header, &self.binding);
        let payload_bytes = encryption_key
            .decrypt(&self.encrypted_payload, &aad)
            .map_err(|_| ErrorCode::DecryptionFailed)?;

        QTokenPayload::from_cbor(&payload_bytes)
    }

    /// Verify binding against provided keys
    pub fn verify_binding(
        &self,
        client_key: &[u8; 32],
        device_key: Option<&[u8; 32]>,
    ) -> Result<()> {
        self.binding.verify(client_key, device_key)
    }
}

/// Token builder for convenient token creation
pub struct QTokenBuilder {
    token_type: TokenType,
    subject: Vec<u8>,
    issuer: String,
    audience: Vec<String>,
    policy_ref: String,
    validity_seconds: i64,
    claims: HashMap<String, serde_json::Value>,
    context: [u8; 32],
    device_key: [u8; 32],
    client_key: [u8; 32],
    ip_hash: Option<[u8; 32]>,
}

impl QTokenBuilder {
    /// Create a new access token builder
    pub fn access_token() -> Self {
        Self {
            token_type: TokenType::Access,
            subject: Vec::new(),
            issuer: String::new(),
            audience: Vec::new(),
            policy_ref: String::new(),
            validity_seconds: 3600, // 1 hour default
            claims: HashMap::new(),
            context: [0u8; 32],
            device_key: [0u8; 32],
            client_key: [0u8; 32],
            ip_hash: None,
        }
    }

    /// Create a new refresh token builder
    pub fn refresh_token() -> Self {
        Self {
            token_type: TokenType::Refresh,
            validity_seconds: 7 * 24 * 3600, // 7 days default
            ..Self::access_token()
        }
    }

    /// Set token type
    pub fn token_type(mut self, tt: TokenType) -> Self {
        self.token_type = tt;
        self
    }

    /// Set subject
    pub fn subject(mut self, sub: Vec<u8>) -> Self {
        self.subject = sub;
        self
    }

    /// Set issuer
    pub fn issuer(mut self, iss: impl Into<String>) -> Self {
        self.issuer = iss.into();
        self
    }

    /// Add audience
    pub fn audience(mut self, aud: impl Into<String>) -> Self {
        self.audience.push(aud.into());
        self
    }

    /// Set policy reference
    pub fn policy_ref(mut self, pol: impl Into<String>) -> Self {
        self.policy_ref = pol.into();
        self
    }

    /// Set validity in seconds
    pub fn validity_seconds(mut self, seconds: i64) -> Self {
        self.validity_seconds = seconds;
        self
    }

    /// Add custom claim
    pub fn claim(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.claims.insert(key.into(), value);
        self
    }

    /// Set context hash
    pub fn context(mut self, ctx: [u8; 32]) -> Self {
        self.context = ctx;
        self
    }

    /// Set device key (will be hashed)
    pub fn device_key(mut self, key: &[u8]) -> Self {
        self.device_key = sha256(key);
        self
    }

    /// Set client key (will be hashed)
    pub fn client_key(mut self, key: &[u8]) -> Self {
        self.client_key = sha256(key);
        self
    }

    /// Bind this token to the combined Ed25519 and ML-DSA-65 client public keys.
    /// Required by the experimental hybrid request validator.
    pub fn hybrid_client(self, keys: &IssuerVerifyingKeys) -> Self {
        self.client_key(&keys.key_id())
    }

    /// Set IP hash
    pub fn ip_hash(mut self, hash: [u8; 32]) -> Self {
        self.ip_hash = Some(hash);
        self
    }

    /// Build the token
    pub fn build(
        self,
        signing_keys: &IssuerSigningKeys,
        encryption_key: &EncryptionKey,
    ) -> Result<QToken> {
        let payload = QTokenPayload::new(
            self.subject,
            self.issuer,
            self.audience,
            self.policy_ref,
            self.validity_seconds,
        )
        .with_claims(self.claims)
        .with_context(self.context);

        let binding = ProofBinding::new(self.device_key, self.client_key, self.ip_hash);

        QToken::create(
            self.token_type,
            &payload,
            binding,
            signing_keys,
            encryption_key,
        )
    }
}

/// Token validation result
pub struct ValidatedToken {
    /// Authenticated token header.
    pub header: QTokenHeader,
    /// Decrypted, validated claims.
    pub payload: QTokenPayload,
    /// Client key binding the request proof must match.
    pub binding: ProofBinding,
}

/// Token validator
pub struct QTokenValidator {
    verifying_keys: IssuerVerifyingKeys,
    encryption_key: EncryptionKey,
    expected_issuer: String,
    expected_audience: String,
    clock_skew_seconds: i64,
    context_id: [u8; 32],
}

impl QTokenValidator {
    /// Create a new validator
    pub fn new(
        verifying_keys: IssuerVerifyingKeys,
        encryption_key: EncryptionKey,
        expected_issuer: String,
        expected_audience: String,
    ) -> Self {
        let mut validator = Self {
            verifying_keys,
            encryption_key,
            expected_issuer,
            expected_audience,
            clock_skew_seconds: 60, // 1 minute default
            context_id: [0; 32],
        };
        validator.context_id = validator.compute_context_id();
        validator
    }

    /// Set allowed clock skew
    pub fn with_clock_skew(mut self, seconds: i64) -> Self {
        self.clock_skew_seconds = seconds;
        self.context_id = self.compute_context_id();
        self
    }

    /// Fingerprint of everything a successful validation depended on: issuer
    /// signing key ID, claims key, expected issuer, audience and skew. A cached
    /// verification result may be reused only under an identical fingerprint.
    pub fn context_id(&self) -> [u8; 32] {
        self.context_id
    }

    fn compute_context_id(&self) -> [u8; 32] {
        crate::crypto::sha256_multi(&[
            b"QAuth/validator-context/v3\0",
            &self.verifying_keys.key_id(),
            &sha256(&self.encryption_key.to_bytes()),
            &(self.expected_issuer.len() as u64).to_be_bytes(),
            self.expected_issuer.as_bytes(),
            &(self.expected_audience.len() as u64).to_be_bytes(),
            self.expected_audience.as_bytes(),
            &self.clock_skew_seconds.to_be_bytes(),
        ])
    }

    /// Re-check the time-dependent claims of a previously validated payload
    /// (used for cached verification results; every request re-checks time).
    pub fn check_times(&self, payload: &QTokenPayload) -> Result<()> {
        let now = Utc::now().timestamp();
        if now > payload.exp.saturating_add(self.clock_skew_seconds) {
            return Err(ErrorCode::TokenExpired.into());
        }
        if now < payload.nbf.saturating_sub(self.clock_skew_seconds)
            || now < payload.iat.saturating_sub(self.clock_skew_seconds)
        {
            return Err(ErrorCode::TokenNotYetValid.into());
        }
        Ok(())
    }

    /// Validate a token
    pub fn validate(&self, token: &QToken) -> Result<ValidatedToken> {
        self.validate_for_type(token, TokenType::Access)
    }

    /// Validate an explicitly selected token purpose; resource APIs must use Access.
    /// This validates token claims, not a complete authenticated request.
    pub fn validate_for_type(
        &self,
        token: &QToken,
        expected_type: TokenType,
    ) -> Result<ValidatedToken> {
        if token.header.token_type != expected_type {
            return Err(ErrorCode::InvalidType.into());
        }
        if !(0..=300).contains(&self.clock_skew_seconds) {
            return Err(QAuthError::InvalidInput("Invalid token clock skew".into()));
        }
        // 1. Verify signatures
        token.verify_signatures(&self.verifying_keys)?;

        // 2. Decrypt payload
        let payload = token.decrypt_payload(&self.encryption_key)?;

        // 3-4. Expiration and not-before (with clock skew)
        self.check_times(&payload)?;

        if payload.exp <= payload.iat
            || payload.exp <= payload.nbf
            || payload.sub.is_empty()
            || payload.pol.is_empty()
            || token.binding.client_key == [0u8; 32]
        {
            return Err(QAuthError::InvalidInput(
                "Invalid required token claims or binding".into(),
            ));
        }

        // 5. Verify issuer
        if self.expected_issuer.is_empty() || payload.iss != self.expected_issuer {
            return Err(ErrorCode::InvalidIssuer.into());
        }

        // 6. Verify audience
        if self.expected_audience.is_empty() || !payload.aud.contains(&self.expected_audience) {
            return Err(ErrorCode::InvalidAudience.into());
        }

        Ok(ValidatedToken {
            header: token.header.clone(),
            payload,
            binding: token.binding.clone(),
        })
    }

    /// Validate a token string
    pub fn validate_string(&self, token_str: &str) -> Result<ValidatedToken> {
        let token = QToken::decode(token_str)?;
        self.validate(&token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_keys() -> (IssuerSigningKeys, EncryptionKey) {
        let signing_keys = IssuerSigningKeys::generate();
        let encryption_key = EncryptionKey::generate();
        (signing_keys, encryption_key)
    }

    #[test]
    fn test_token_creation_and_validation() {
        let (signing_keys, encryption_key) = setup_keys();

        // Create token
        let token = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:default")
            .client_key(b"client-public-key")
            .device_key(b"device-public-key")
            .validity_seconds(3600)
            .claim("email", serde_json::json!("user@example.com"))
            .build(&signing_keys, &encryption_key)
            .unwrap();

        // Verify signatures
        let verifying_keys = IssuerVerifyingKeys::from_bytes(
            &signing_keys.ed25519.public_key_bytes(),
            &signing_keys.mldsa.public_key_bytes(),
        )
        .unwrap();

        assert!(token.verify_signatures(&verifying_keys).is_ok());

        // Decrypt payload
        let payload = token.decrypt_payload(&encryption_key).unwrap();
        assert_eq!(payload.sub, b"user-123");
        assert_eq!(payload.iss, "https://auth.example.com");
    }

    #[test]
    fn test_token_serialization() {
        let (signing_keys, encryption_key) = setup_keys();

        let token = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:default")
            .client_key(b"client-key")
            .build(&signing_keys, &encryption_key)
            .unwrap();

        // Encode and decode
        let encoded = token.encode();
        let decoded = QToken::decode(&encoded).unwrap();

        // Verify bytes round-trip correctly
        assert_eq!(token.to_bytes(), decoded.to_bytes());

        // Verify decoded token
        let verifying_keys = IssuerVerifyingKeys::from_bytes(
            &signing_keys.ed25519.public_key_bytes(),
            &signing_keys.mldsa.public_key_bytes(),
        )
        .unwrap();

        assert!(decoded.verify_signatures(&verifying_keys).is_ok());
    }

    #[test]
    fn test_binding_is_authenticated_by_signatures_and_aead() {
        let (signing_keys, encryption_key) = setup_keys();
        let token = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:default")
            .client_key(b"test-client")
            .device_key(b"test-device")
            .ip_hash([7u8; 32])
            .build(&signing_keys, &encryption_key)
            .unwrap();
        let verifying_keys = IssuerVerifyingKeys::from_bytes(
            &signing_keys.ed25519.public_key_bytes(),
            &signing_keys.mldsa.public_key_bytes(),
        )
        .unwrap();
        let bytes = token.to_bytes();
        let decoded = QToken::from_bytes(&bytes).unwrap();
        assert!(decoded.verify_signatures(&verifying_keys).is_ok());
        assert!(decoded.decrypt_payload(&encryption_key).is_ok());

        // Every byte of the binding must be authenticated.
        for index in 0..PROOF_BINDING_SIZE {
            let mut altered = bytes.clone();
            altered[bytes.len() - PROOF_BINDING_SIZE + index] ^= 1;
            let altered_token = QToken::from_bytes(&altered).unwrap();
            assert!(altered_token.verify_signatures(&verifying_keys).is_err());
            assert!(altered_token.decrypt_payload(&encryption_key).is_err());
        }
    }

    #[test]
    fn test_hardened_envelope_rejects_legacy_and_invalid_lengths() {
        let (signing_keys, encryption_key) = setup_keys();
        let token = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:default")
            .client_key(b"test-client")
            .build(&signing_keys, &encryption_key)
            .unwrap();
        let bytes = token.to_bytes();
        assert!(QToken::from_bytes(&bytes).is_ok());
        let mut legacy = bytes.clone();
        legacy[0] = 0x01;
        assert!(QToken::from_bytes(&legacy).is_err());
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(QToken::from_bytes(&trailing).is_err());
        assert!(QToken::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        let mut short_ciphertext = bytes.clone();
        short_ciphertext[HEADER_SIZE..HEADER_SIZE + 2].copy_from_slice(&0u16.to_be_bytes());
        assert!(QToken::from_bytes(&short_ciphertext).is_err());
        assert!(QToken::decode(&"A".repeat(MAX_ENCODED_TOKEN_SIZE + 1)).is_err());
    }

    #[test]
    fn test_oversized_claim_is_rejected() {
        let (signing_keys, encryption_key) = setup_keys();
        let result = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:default")
            .client_key(b"test-client")
            .claim(
                "large",
                serde_json::json!("x".repeat(MAX_ENCRYPTED_PAYLOAD_SIZE)),
            )
            .build(&signing_keys, &encryption_key);
        assert!(result.is_err());
    }

    #[test]
    fn test_full_validation() {
        let (signing_keys, encryption_key) = setup_keys();

        let token = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:default")
            .client_key(b"client-key")
            .build(&signing_keys, &encryption_key)
            .unwrap();

        let verifying_keys = IssuerVerifyingKeys::from_bytes(
            &signing_keys.ed25519.public_key_bytes(),
            &signing_keys.mldsa.public_key_bytes(),
        )
        .unwrap();

        let validator = QTokenValidator::new(
            verifying_keys,
            EncryptionKey::from_bytes(encryption_key.to_bytes()),
            "https://auth.example.com".into(),
            "https://api.example.com".into(),
        );

        let validated = validator.validate(&token).unwrap();
        assert_eq!(validated.payload.sub, b"user-123");
    }

    #[test]
    fn test_access_validator_rejects_other_token_types() {
        let (signing_keys, encryption_key) = setup_keys();
        let verifying_keys = IssuerVerifyingKeys::from_bytes(
            &signing_keys.ed25519.public_key_bytes(),
            &signing_keys.mldsa.public_key_bytes(),
        )
        .unwrap();
        let validator = QTokenValidator::new(
            verifying_keys,
            EncryptionKey::from_bytes(encryption_key.to_bytes()),
            "https://auth.example.com".into(),
            "https://api.example.com".into(),
        );
        for token_type in [TokenType::Refresh, TokenType::Identity, TokenType::Device] {
            let token = QTokenBuilder::access_token()
                .token_type(token_type)
                .subject(b"user-123".to_vec())
                .issuer("https://auth.example.com")
                .audience("https://api.example.com")
                .policy_ref("urn:qauth:policy:default")
                .client_key(b"client-key")
                .build(&signing_keys, &encryption_key)
                .unwrap();
            assert!(validator.validate(&token).is_err());
            assert!(validator.validate_for_type(&token, token_type).is_ok());
        }
    }

    #[test]
    fn test_wrong_audience_fails() {
        let (signing_keys, encryption_key) = setup_keys();

        let token = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:default")
            .client_key(b"client-key")
            .build(&signing_keys, &encryption_key)
            .unwrap();

        let verifying_keys = IssuerVerifyingKeys::from_bytes(
            &signing_keys.ed25519.public_key_bytes(),
            &signing_keys.mldsa.public_key_bytes(),
        )
        .unwrap();

        let validator = QTokenValidator::new(
            verifying_keys,
            EncryptionKey::from_bytes(encryption_key.to_bytes()),
            "https://auth.example.com".into(),
            "https://wrong-api.example.com".into(), // Wrong audience
        );

        let result = validator.validate(&token);
        assert!(matches!(
            result,
            Err(QAuthError::TokenValidation {
                code: ErrorCode::InvalidAudience
            })
        ));
    }

    #[test]
    fn test_expired_token_fails() {
        let (signing_keys, encryption_key) = setup_keys();

        let token = QTokenBuilder::access_token()
            .subject(b"user-123".to_vec())
            .issuer("https://auth.example.com")
            .audience("https://api.example.com")
            .policy_ref("urn:qauth:policy:default")
            .client_key(b"client-key")
            .validity_seconds(-3600) // Already expired
            .build(&signing_keys, &encryption_key)
            .unwrap();

        let verifying_keys = IssuerVerifyingKeys::from_bytes(
            &signing_keys.ed25519.public_key_bytes(),
            &signing_keys.mldsa.public_key_bytes(),
        )
        .unwrap();

        let validator = QTokenValidator::new(
            verifying_keys,
            EncryptionKey::from_bytes(encryption_key.to_bytes()),
            "https://auth.example.com".into(),
            "https://api.example.com".into(),
        );

        let result = validator.validate(&token);
        assert!(matches!(
            result,
            Err(QAuthError::TokenValidation {
                code: ErrorCode::TokenExpired
            })
        ));
    }
}
