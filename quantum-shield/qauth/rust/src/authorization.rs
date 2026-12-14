//! Experimental authorization-code service core (native PostgreSQL).
//!
//! This is a trusted backend API, NOT a public HTTP handler or an IdP.
//! A verified identity/consent adapter must call issue_code only after
//! authentication, state/nonce, CSRF, consent and enrollment checks.
//! Applications, exact redirects, audiences, policies and client keys are
//! administratively enrolled. No user-supplied subject or policy is trusted.

use crate::crypto::{
    constant_time_eq, sha256, EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys,
};
use crate::error::{QAuthError, Result};
use crate::request::{token_reference, HybridRequestProof, RequestInput};
use crate::token::{ProofBinding, QToken, QTokenPayload, TokenType};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use postgres::{Client, Transaction};
use rand::{rngs::OsRng, RngCore};
use std::sync::Mutex;
use url::Url;
use zeroize::Zeroizing;

mod enrollment;
mod identity;
mod sessions;
pub use enrollment::{
    create_enrollment_proof, verify_enrollment_proof, VerifiedEnrollment, ENROLLMENT_PURPOSE,
};
pub use identity::{sign_identity_assertion, IdentityAssertion, IDENTITY_SCHEMA_V4};
pub use sessions::{create_session_proof, SessionOperation, SessionRequest, SESSION_SCHEMA_V3};

/// Install once, after the security-state migration.
pub const AUTHORIZATION_SCHEMA_V2: &str =
    include_str!("../migrations/0002_authorization_codes.sql");
const CODE_TTL: i64 = 60;
const ACCESS_TTL: i64 = 600;
const GRANT_TTL: i64 = 30 * 24 * 3600;
const CODE_DOMAIN: &[u8] = b"QAuth/authorization-code/digest/v3\0";
const EXCHANGE_DOMAIN: &[u8] = b"QAuth/authorization-code/exchange/v3\0";

fn denied() -> QAuthError {
    QAuthError::InvalidProof
}
fn database_error(_: postgres::Error) -> QAuthError {
    QAuthError::RevocationError("Authorization state unavailable".into())
}

fn https_uri(value: &str, max: usize) -> Result<()> {
    if value.is_empty() || value.len() > max || value.bytes().any(|b| !b.is_ascii_graphic()) {
        return Err(denied());
    }
    let uri = Url::parse(value).map_err(|_| denied())?;
    if uri.scheme() != "https"
        || uri.host_str().is_none()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.fragment().is_some()
        || uri.as_str() != value
    {
        return Err(denied());
    }
    Ok(())
}

fn application_id(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    {
        return Err(denied());
    }
    Ok(())
}

fn secret32() -> Result<Zeroizing<[u8; 32]>> {
    let mut bytes = Zeroizing::new([0; 32]);
    OsRng
        .try_fill_bytes(&mut *bytes)
        .map_err(|_| QAuthError::CryptoError)?;
    Ok(bytes)
}

fn decode_32(value: &str) -> Result<Zeroizing<Vec<u8>>> {
    if value.len() != 43 {
        return Err(denied());
    }
    let decoded = Zeroizing::new(URL_SAFE_NO_PAD.decode(value).map_err(|_| denied())?);
    if decoded.len() != 32 || URL_SAFE_NO_PAD.encode(decoded.as_slice()) != value {
        return Err(denied());
    }
    Ok(decoded)
}

/// Generate a high-entropy PKCE verifier (43 unpadded base64url characters).
pub fn generate_pkce_verifier() -> Result<Zeroizing<String>> {
    let bytes = secret32()?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(*bytes)))
}

/// Compute the mandatory RFC 7636 S256 challenge. No plain challenge support.
pub fn pkce_s256(verifier: &str) -> Result<String> {
    if !(43..=128).contains(&verifier.len())
        || !verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    {
        return Err(denied());
    }
    Ok(URL_SAFE_NO_PAD.encode(sha256(verifier.as_bytes())))
}

fn code_digest(code: &str) -> Result<[u8; 32]> {
    let decoded = decode_32(code)?;
    let mut transcript = Zeroizing::new(Vec::with_capacity(CODE_DOMAIN.len() + 32));
    transcript.extend_from_slice(CODE_DOMAIN);
    transcript.extend_from_slice(&decoded);
    Ok(sha256(&transcript))
}

fn db_clock(tx: &mut Transaction<'_>) -> Result<i64> {
    tx.query_one(
        "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint",
        &[],
    )
    .map_err(database_error)?
    .try_get(0)
    .map_err(database_error)
}

/// Trusted authorization input. This is constructed only by an identity
/// adapter AFTER verified authentication, user consent and transaction checks.
/// The service checks enrollment and policy/redirect registration in PostgreSQL.
pub struct VerifiedAuthorization<'a> {
    /// Verified user identifier, not a value accepted from a browser form.
    pub subject: &'a [u8],
    /// Registered logical client application.
    pub application_id: &'a str,
    /// Exact registered HTTPS callback.
    pub redirect_uri: &'a str,
    /// Approved resource audience.
    pub audience: &'a str,
    /// Approved server policy reference.
    pub policy_ref: &'a str,
    /// The enrolled combined client public-key identifier.
    pub client_id: [u8; 32],
    /// Base64url SHA-256 challenge from the authenticated authorization transaction.
    pub code_challenge: &'a str,
}

/// Parameters of a client token exchange. No user identity, audience or policy
/// can be supplied here; those are recovered from the registered code.
pub struct CodeExchange<'a> {
    /// One-time opaque authorization code.
    pub code: &'a str,
    /// Original PKCE verifier.
    pub verifier: &'a str,
    /// Logical client ID.
    pub application_id: &'a str,
    /// Exact callback from the original authorization transaction.
    pub redirect_uri: &'a str,
}

/// Construct a purpose-separated exchange proof over an unambiguous canonical
/// semantic request. This is not a signature of arbitrary HTTP JSON; HTTP
/// middleware must parse exactly one of each field and bind the real endpoint.
fn exchange_transcript(
    tenant: &str,
    issuer: &str,
    request: &CodeExchange<'_>,
) -> Result<Zeroizing<Vec<u8>>> {
    application_id(request.application_id)?;
    https_uri(request.redirect_uri, 2048)?;
    let challenge = pkce_s256(request.verifier)?;
    let digest = code_digest(request.code)?;
    let mut bytes = Zeroizing::new(EXCHANGE_DOMAIN.to_vec());
    for field in [
        tenant,
        issuer,
        request.application_id,
        request.redirect_uri,
        &challenge,
    ] {
        if field.is_empty() || field.len() > 2048 {
            return Err(denied());
        }
        bytes.extend_from_slice(&(field.len() as u32).to_be_bytes());
        bytes.extend_from_slice(field.as_bytes());
    }
    bytes.extend_from_slice(&digest);
    Ok(bytes)
}

/// Sign a code exchange using the independently enrolled hybrid client keys.
pub fn create_code_exchange_proof(
    client: &IssuerSigningKeys,
    tenant: &str,
    issuer: &str,
    token_endpoint: &str,
    request: &CodeExchange<'_>,
) -> Result<String> {
    https_uri(token_endpoint, 2048)?;
    let body = exchange_transcript(tenant, issuer, request)?;
    let input = RequestInput {
        method: "POST",
        target: token_endpoint,
        body: Some(&body[..]),
    };
    // Fixed purpose string prevents cross-use as a resource QToken proof.
    Ok(HybridRequestProof::create(client, "QAuth/code-exchange/v3", &input)?.encode())
}

/// Access token returned only after the authorization transaction commits.
/// Not Debug or Serialize to avoid accidental credential logging.
pub struct IssuedAccessToken {
    /// Encoded QToken, kept in a zeroizing container.
    pub access_token: Zeroizing<String>,
    /// Lifetime in seconds.
    pub expires_in: i64,
    /// Rotating, opaque refresh secret. Never log or persist plaintext.
    pub refresh_token: Zeroizing<String>,
    /// Persisted grant ID (not itself a credential).
    pub grant_id: String,
}

/// Trusted per-tenant authorization-service context. Database connection,
/// issuer signing key and decryption key are supplied by the deployment.
/// Use bounded blocking workers; never call on an async executor thread.
pub struct AuthorizationService<'a> {
    tenant: &'a str,
    issuer: &'a str,
    token_endpoint: &'a str,
    signing: &'a IssuerSigningKeys,
    encryption: &'a EncryptionKey,
    db: Mutex<Client>,
}

impl<'a> AuthorizationService<'a> {
    /// Construct a tenant-scoped instance with an authenticated database connection.
    pub fn new(
        tenant: &'a str,
        issuer: &'a str,
        token_endpoint: &'a str,
        signing: &'a IssuerSigningKeys,
        encryption: &'a EncryptionKey,
        db: Client,
    ) -> Result<Self> {
        if tenant.is_empty() || tenant.len() > 128 {
            return Err(denied());
        }
        https_uri(issuer, 512)?;
        https_uri(token_endpoint, 2048)?;
        Ok(Self {
            tenant,
            issuer,
            token_endpoint,
            signing,
            encryption,
            db: Mutex::new(db),
        })
    }

    /// Give the connection back, e.g. to a pool. Every operation commits or
    /// rolls back its own transaction before returning, so no transaction is
    /// open. Fails if a panic poisoned the connection lock; drop it then.
    pub fn into_client(self) -> Result<Client> {
        self.db
            .into_inner()
            .map_err(|_| QAuthError::RevocationError("Authorization state unavailable".into()))
    }

    /// Create a short-lived one-time code for an already verified interaction.
    /// Return only to the trusted redirect handler after database commit.
    pub fn issue_code(&self, verified: &VerifiedAuthorization<'_>) -> Result<Zeroizing<String>> {
        self.issue_code_internal(verified, None)
    }

    fn issue_code_internal(
        &self,
        verified: &VerifiedAuthorization<'_>,
        assertion: Option<&identity::AssertionReplay<'_>>,
    ) -> Result<Zeroizing<String>> {
        application_id(verified.application_id)?;
        https_uri(verified.redirect_uri, 2048)?;
        if verified.subject.is_empty()
            || verified.subject.len() > 256
            || verified.policy_ref.is_empty()
            || verified.policy_ref.len() > 512
            || verified.audience.is_empty()
            || verified.audience.len() > 512
        {
            return Err(denied());
        }
        let challenge = decode_32(verified.code_challenge)?;
        let random = secret32()?;
        let code = Zeroizing::new(URL_SAFE_NO_PAD.encode(*random));
        let digest = code_digest(&code)?;
        let mut db = self.db.lock().map_err(|_| denied())?;
        let mut tx = db.transaction().map_err(database_error)?;
        // Shared locks serialize issuance with registration and identity changes.
        let eligible = tx
            .query_opt(
                "SELECT 1 FROM qauth_security.application_redirects r
             JOIN qauth_security.applications a USING(tenant,issuer,application_id)
             JOIN qauth_security.enrolled_application_keys k USING(tenant,issuer,application_id)
             JOIN qauth_security.clients c USING(tenant,issuer,client_id)
             JOIN qauth_security.scopes sc USING(tenant,issuer)
             JOIN qauth_security.subjects s USING(tenant,issuer)
             WHERE r.tenant=$1 AND r.issuer=$2 AND r.application_id=$3
               AND r.redirect_uri=$4 AND r.audience=$5 AND r.policy_ref=$6
               AND k.client_id=$7 AND s.subject=$8
               AND r.active AND a.active AND k.active AND c.active AND sc.active AND s.active
             FOR SHARE OF r,a,k,c,sc,s",
                &[
                    &self.tenant,
                    &self.issuer,
                    &verified.application_id,
                    &verified.redirect_uri,
                    &verified.audience,
                    &verified.policy_ref,
                    &&verified.client_id[..],
                    &verified.subject,
                ],
            )
            .map_err(database_error)?;
        if eligible.is_none() {
            return Err(denied());
        }
        let now = db_clock(&mut tx)? / 1000;
        let expiry = now.checked_add(CODE_TTL).ok_or_else(denied)?;
        if let Some(a) = assertion {
            if now < a.issued_at || now >= a.expires_at {
                return Err(denied());
            }
            if tx
                .execute(
                    "INSERT INTO qauth_security.identity_assertion_replays
                 (tenant,issuer,adapter_id,assertion_id,expires_at)
                 VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
                    &[
                        &self.tenant,
                        &self.issuer,
                        &&a.adapter_id[..],
                        &&a.assertion_id[..],
                        &a.expires_at,
                    ],
                )
                .map_err(database_error)?
                != 1
            {
                return Err(denied());
            }
            let after = db_clock(&mut tx)? / 1000;
            if after < now || after >= a.expires_at || after >= expiry {
                return Err(denied());
            }
        }
        tx.execute(
            "INSERT INTO qauth_security.authorization_codes
             (tenant,issuer,code_digest,application_id,redirect_uri,audience,policy_ref,
              subject,client_id,challenge,created_at,expires_at)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
            &[
                &self.tenant,
                &self.issuer,
                &&digest[..],
                &verified.application_id,
                &verified.redirect_uri,
                &verified.audience,
                &verified.policy_ref,
                &verified.subject,
                &&verified.client_id[..],
                &challenge.as_slice(),
                &now,
                &expiry,
            ],
        )
        .map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        Ok(code)
    }

    /// Verify PKCE and both client signatures, lock the one-time code, and
    /// atomically consume it, create the grant and register the issued token.
    /// No raw authorization code or raw token is persisted.
    pub fn exchange(
        &self,
        request: &CodeExchange<'_>,
        client: &IssuerVerifyingKeys,
        proof: &str,
    ) -> Result<IssuedAccessToken> {
        let body = exchange_transcript(self.tenant, self.issuer, request)?;
        let input = RequestInput {
            method: "POST",
            target: self.token_endpoint,
            body: Some(&body[..]),
        };
        let verified_proof = HybridRequestProof::decode(proof)?;
        let proof_expires =
            verified_proof.verify(client, &token_reference("QAuth/code-exchange/v3"), &input)?;
        let proof_expiry = i64::try_from(proof_expires).map_err(|_| denied())?;
        let digest = code_digest(request.code)?;
        let challenge = sha256(request.verifier.as_bytes());
        let client_id = client.key_id();

        let mut db = self.db.lock().map_err(|_| denied())?;
        let mut tx = db.transaction().map_err(database_error)?;
        // Exact matching and row locks; concurrent successful redemption is impossible.
        let row = tx.query_opt(
            "SELECT x.subject,x.audience,x.policy_ref,x.challenge,x.expires_at,x.created_at
             FROM qauth_security.authorization_codes x
             JOIN qauth_security.application_redirects r
               USING(tenant,issuer,application_id,redirect_uri,audience,policy_ref)
             JOIN qauth_security.applications a USING(tenant,issuer,application_id)
             JOIN qauth_security.enrolled_application_keys k USING(tenant,issuer,client_id,application_id)
             JOIN qauth_security.clients c USING(tenant,issuer,client_id)
             JOIN qauth_security.scopes sc USING(tenant,issuer)
             JOIN qauth_security.subjects s USING(tenant,issuer,subject)
             WHERE x.tenant=$1 AND x.issuer=$2 AND x.code_digest=$3
               AND x.application_id=$4 AND x.redirect_uri=$5 AND x.client_id=$6
               AND x.consumed_at IS NULL
               AND r.active AND a.active AND k.active AND c.active AND sc.active AND s.active
             FOR UPDATE OF x FOR SHARE OF r,a,k,c,sc,s",
            &[&self.tenant,&self.issuer,&&digest[..],&request.application_id,
              &request.redirect_uri,&&client_id[..]],
        ).map_err(database_error)?.ok_or_else(denied)?;
        let subject: Vec<u8> = row.try_get(0).map_err(database_error)?;
        let audience: String = row.try_get(1).map_err(database_error)?;
        let policy: String = row.try_get(2).map_err(database_error)?;
        let stored_challenge: Vec<u8> = row.try_get(3).map_err(database_error)?;
        let code_expiry: i64 = row.try_get(4).map_err(database_error)?;
        let code_created: i64 = row.try_get(5).map_err(database_error)?;
        let now_ms = db_clock(&mut tx)?;
        let now = now_ms / 1000;
        if now < code_created
            || now >= code_expiry
            || now_ms > proof_expiry
            || now_ms < proof_expiry.saturating_sub(120_000)
            || !constant_time_eq(&stored_challenge, &challenge)
        {
            return Err(denied());
        }

        let grant_random = secret32()?;
        let grant = hex::encode(&grant_random[..16]);
        let grant_expiry = now.checked_add(GRANT_TTL).ok_or_else(denied)?;
        let expiry = now.checked_add(ACCESS_TTL).ok_or_else(denied)?;
        let mut payload = QTokenPayload::new(
            subject.clone(),
            self.issuer.to_owned(),
            vec![audience],
            policy,
            ACCESS_TTL,
        );
        // One authoritative database clock for persisted and signed claims.
        payload.iat = now;
        payload.nbf = now;
        payload.exp = expiry;
        payload
            .cst
            .insert("tenant".into(), serde_json::json!(self.tenant));
        payload
            .cst
            .insert("grant".into(), serde_json::json!(&grant));
        payload.cst.insert(
            "application_id".into(),
            serde_json::json!(request.application_id),
        );
        let token = QToken::create(
            TokenType::Access,
            &payload,
            ProofBinding::new([0; 32], sha256(&client_id), None),
            self.signing,
            self.encryption,
        )?;
        let encoded = Zeroizing::new(token.encode());

        // Recheck after signing. Failed/expired exchanges do not commit a grant.
        let commit_time_ms = db_clock(&mut tx)?;
        let consumed = commit_time_ms / 1000;
        if consumed < now
            || consumed >= code_expiry
            || commit_time_ms > proof_expiry
            || commit_time_ms < proof_expiry.saturating_sub(120_000)
        {
            return Err(denied());
        }
        if tx
            .execute(
                "UPDATE qauth_security.authorization_codes SET consumed_at=$4
             WHERE tenant=$1 AND issuer=$2 AND code_digest=$3 AND consumed_at IS NULL",
                &[&self.tenant, &self.issuer, &&digest[..], &consumed],
            )
            .map_err(database_error)?
            != 1
        {
            return Err(denied());
        }
        tx.execute(
            "INSERT INTO qauth_security.grants
             (tenant,issuer,grant_id,subject,client_id,created_at,expires_at)
             VALUES($1,$2,$3,$4,$5,$6,$7)",
            &[
                &self.tenant,
                &self.issuer,
                &grant,
                &subject,
                &&client_id[..],
                &now,
                &grant_expiry,
            ],
        )
        .map_err(database_error)?;
        tx.execute(
            "INSERT INTO qauth_security.issued_tokens
             (tenant,issuer,revocation_id,grant_id,issued_at,not_before,expires_at)
             VALUES($1,$2,$3,$4,$5,$5,$6)",
            &[
                &self.tenant,
                &self.issuer,
                &&payload.rid[..],
                &grant,
                &now,
                &expiry,
            ],
        )
        .map_err(database_error)?;
        let refresh_token = sessions::insert_initial_session(
            &mut tx,
            self.tenant,
            self.issuer,
            &grant,
            request.application_id,
            request.redirect_uri,
            &payload.aud[0],
            &payload.pol,
            now,
            grant_expiry,
        )?;
        tx.commit().map_err(database_error)?;
        Ok(IssuedAccessToken {
            access_token: encoded,
            refresh_token,
            expires_in: ACCESS_TTL,
            grant_id: grant,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_rfc7636_vector_and_strict_syntax() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_s256(verifier).unwrap(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert!(pkce_s256("short").is_err());
        assert!(pkce_s256(&"=".repeat(43)).is_err());
        let generated = generate_pkce_verifier().unwrap();
        assert_eq!(generated.len(), 43);
        assert!(pkce_s256(&generated).is_ok());
    }

    #[test]
    fn reject_invalid_https_registration() {
        assert!(https_uri("https://example.test/callback", 2048).is_ok());
        for uri in [
            "http://example.test/callback",
            "https://user@example.test/",
            "https://example.test/#fragment",
            "https://example.test/ callback",
        ] {
            assert!(https_uri(uri, 2048).is_err());
        }
    }

    #[test]
    fn exchange_proof_binds_registered_context() {
        let keys = IssuerSigningKeys::generate();
        let public = IssuerVerifyingKeys::from_bytes(
            &keys.ed25519.public_key_bytes(),
            &keys.mldsa.public_key_bytes(),
        )
        .unwrap();
        let code = URL_SAFE_NO_PAD.encode([7u8; 32]);
        let verifier = generate_pkce_verifier().unwrap();
        let mut request = CodeExchange {
            code: &code,
            verifier: &verifier,
            application_id: "app",
            redirect_uri: "https://example.test/callback",
        };
        let issuer = "https://issuer.test/";
        let endpoint = "https://issuer.test/token";
        let proof =
            create_code_exchange_proof(&keys, "tenant", issuer, endpoint, &request).unwrap();
        let proof = HybridRequestProof::decode(&proof).unwrap();
        let body = exchange_transcript("tenant", issuer, &request).unwrap();
        let input = RequestInput {
            method: "POST",
            target: endpoint,
            body: Some(&body[..]),
        };
        assert!(proof
            .verify(&public, &token_reference("QAuth/code-exchange/v3"), &input)
            .is_ok());
        assert!(proof
            .verify(&public, &token_reference("unrelated-purpose"), &input)
            .is_err());
        request.application_id = "another-app";
        let body = exchange_transcript("tenant", issuer, &request).unwrap();
        let input = RequestInput {
            method: "POST",
            target: endpoint,
            body: Some(&body[..]),
        };
        assert!(proof
            .verify(&public, &token_reference("QAuth/code-exchange/v3"), &input)
            .is_err());
    }
}
