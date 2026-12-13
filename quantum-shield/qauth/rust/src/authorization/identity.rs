//! One-time signed identity handoff from a pinned, trusted authentication adapter.
//! This is not OIDC, WebAuthn, or password verification. The adapter must perform
//! those checks, transaction binding and consent before signing.
use super::*;
use crate::crypto::{DualSignature, DUAL_SIGNATURE_SIZE};
use serde::{Deserialize, Serialize};

const ASSERTION_DOMAIN: &[u8] = b"QAuth/trusted-identity-handoff/v3\0";
const MAX_PAYLOAD: usize = 8192;
const MAX_LIFETIME: i64 = 120;

/// Apply after migration 0003.
pub const IDENTITY_SCHEMA_V4: &str = include_str!("../../migrations/0004_identity_assertions.sql");

/// Claims constructed by an independently authenticated, trusted identity adapter.
/// Not a credential supplied by the browser. No arbitrary extra claims are accepted.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityAssertion {
    /// Adapter identifier, pinned in the authorization service configuration.
    pub adapter: String,
    /// Target QAuth issuer, including its exact canonical URI.
    pub issuer: String,
    /// Target tenant.
    pub tenant: String,
    /// Verified subject from the identity provider, mapped by the adapter.
    pub subject: String,
    /// Registered application.
    pub application_id: String,
    /// Exact callback.
    pub redirect_uri: String,
    /// Approved resource audience.
    pub audience: String,
    /// Approved policy.
    pub policy_ref: String,
    /// Enrolled hybrid key ID, lowercase hex.
    pub client_id: String,
    /// PKCE S256 challenge.
    pub code_challenge: String,
    /// Fresh random 128-bit ID, lowercase hex.
    pub assertion_id: String,
    /// Unix seconds.
    pub issued_at: i64,
    /// Unix seconds; maximum 120-second lifetime.
    pub expires_at: i64,
}

pub(super) struct AssertionReplay<'a> {
    pub adapter_id: &'a [u8; 32],
    pub assertion_id: [u8; 16],
    pub issued_at: i64,
    pub expires_at: i64,
}

fn fixed_hex<const N: usize>(text: &str) -> Result<[u8; N]> {
    if text.len() != N * 2
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(denied());
    }
    hex::decode(text)
        .map_err(|_| denied())?
        .try_into()
        .map_err(|_| denied())
}

fn signed_message(payload: &[u8]) -> Result<Vec<u8>> {
    if payload.is_empty() || payload.len() > MAX_PAYLOAD {
        return Err(denied());
    }
    let mut bytes = ASSERTION_DOMAIN.to_vec();
    bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

/// Adapter-side signing. The adapter must keep its independent signing keys
/// out of browser and client processes. Verify human identity before calling.
pub fn sign_identity_assertion(
    keys: &IssuerSigningKeys,
    claims: &IdentityAssertion,
) -> Result<String> {
    let bytes = Zeroizing::new(serde_json::to_vec(claims).map_err(|_| denied())?);
    let signature = keys.sign(&signed_message(&bytes)?).to_bytes();
    if signature.len() != DUAL_SIGNATURE_SIZE {
        return Err(QAuthError::CryptoError);
    }
    Ok(format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(&*bytes),
        URL_SAFE_NO_PAD.encode(signature)
    ))
}

fn verify_assertion(encoded: &str, keys: &IssuerVerifyingKeys) -> Result<IdentityAssertion> {
    if encoded.len() > (MAX_PAYLOAD * 4).div_ceil(3) + (DUAL_SIGNATURE_SIZE * 4).div_ceil(3) + 1 {
        return Err(denied());
    }
    let (body, sig) = encoded.split_once('.').ok_or_else(denied)?;
    if sig.contains('.') {
        return Err(denied());
    }
    let payload = Zeroizing::new(URL_SAFE_NO_PAD.decode(body).map_err(|_| denied())?);
    let signature = URL_SAFE_NO_PAD.decode(sig).map_err(|_| denied())?;
    if URL_SAFE_NO_PAD.encode(&*payload) != body || URL_SAFE_NO_PAD.encode(&signature) != sig {
        return Err(denied());
    }
    let signature = DualSignature::from_bytes(&signature)?;
    keys.verify(&signed_message(&payload)?, &signature)
        .map_err(|_| denied())?;
    serde_json::from_slice(&payload).map_err(|_| denied())
}

impl<'a> AuthorizationService<'a> {
    /// Verify a pinned adapter's one-time hybrid assertion, and atomically
    /// consume its ID when creating the authorization code. No subject is
    /// trusted merely because an HTTP caller supplies it.
    pub fn issue_code_from_assertion(
        &self,
        encoded: &str,
        expected_adapter: &str,
        adapter_keys: &IssuerVerifyingKeys,
    ) -> Result<Zeroizing<String>> {
        let claims = verify_assertion(encoded, adapter_keys)?;
        if expected_adapter.is_empty()
            || claims.adapter != expected_adapter
            || claims.issuer != self.issuer
            || claims.tenant != self.tenant
            || claims.issued_at < 0
            || claims.expires_at <= claims.issued_at
            || claims.expires_at - claims.issued_at > MAX_LIFETIME
        {
            return Err(denied());
        }
        let adapter_id = adapter_keys.key_id();
        let replay = AssertionReplay {
            adapter_id: &adapter_id,
            assertion_id: fixed_hex(&claims.assertion_id)?,
            issued_at: claims.issued_at,
            expires_at: claims.expires_at,
        };
        let verified = VerifiedAuthorization {
            subject: claims.subject.as_bytes(),
            application_id: &claims.application_id,
            redirect_uri: &claims.redirect_uri,
            audience: &claims.audience,
            policy_ref: &claims.policy_ref,
            client_id: fixed_hex(&claims.client_id)?,
            code_challenge: &claims.code_challenge,
        };
        self.issue_code_internal(&verified, Some(&replay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_signature_is_pinned() {
        let keys = IssuerSigningKeys::generate();
        let pubkeys = IssuerVerifyingKeys::from_bytes(
            &keys.ed25519.public_key_bytes(),
            &keys.mldsa.public_key_bytes(),
        )
        .unwrap();
        let claims = IdentityAssertion {
            adapter: "trusted".into(),
            issuer: "https://issuer.test/".into(),
            tenant: "test".into(),
            subject: "subject".into(),
            application_id: "app".into(),
            redirect_uri: "https://app.test/callback".into(),
            audience: "resource".into(),
            policy_ref: "policy".into(),
            client_id: "0".repeat(64),
            code_challenge: "challenge".into(),
            assertion_id: "1".repeat(32),
            issued_at: 100,
            expires_at: 160,
        };
        let encoded = sign_identity_assertion(&keys, &claims).unwrap();
        assert_eq!(
            verify_assertion(&encoded, &pubkeys).unwrap().subject,
            "subject"
        );
        let other = IssuerSigningKeys::generate();
        let other = IssuerVerifyingKeys::from_bytes(
            &other.ed25519.public_key_bytes(),
            &other.mldsa.public_key_bytes(),
        )
        .unwrap();
        assert!(verify_assertion(&encoded, &other).is_err());
    }
}
