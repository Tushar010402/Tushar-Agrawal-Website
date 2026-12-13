//! Operator control plane for registration, key enrollment and withdrawal.
//!
//! Every operation calls an audited `SECURITY DEFINER` function from
//! migration 0007; this module never writes tables directly. Connect as a
//! login role whose only membership is `qauth_admin_runtime`. There is no
//! network administration endpoint: operator authentication is the database
//! authentication (verified TLS + credentials), and the audit actor is the
//! database `session_user`.
use postgres::types::ToSql;
use postgres::Client;
use serde_json::{json, Value};

use crate::authorization::verify_enrollment_proof;
use crate::crypto::IssuerVerifyingKeys;
use crate::error::{QAuthError, Result};

/// QAuth subject for an OIDC identity: `oidc:` + lowercase hex SHA-256 over
/// the domain-separated, length-prefixed (issuer, sub) pair. Stable per
/// provider, distinct across providers, and no raw IdP identifier in tokens.
pub fn oidc_subject(oidc_issuer: &str, oidc_sub: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"QAuth/oidc-subject/v1\0");
    for part in [oidc_issuer, oidc_sub] {
        h.update((part.len() as u32).to_be_bytes());
        h.update(part.as_bytes());
    }
    format!("oidc:{}", hex::encode(h.finalize()))
}

/// One-way withdrawal targets. Withdrawing an application, redirect
/// registration or client key also revokes its grants (migration 0003).
pub enum Withdrawal<'a> {
    /// Whole tenant/issuer scope.
    Scope,
    /// One subject (raw identifier bytes; only a digest is audited).
    Subject(&'a [u8]),
    /// One client key everywhere in the scope.
    Client([u8; 32]),
    /// One application and every grant issued through it.
    Application(&'a str),
    /// One exact redirect/audience/policy registration.
    Redirect {
        /// Application the registration belongs to.
        application_id: &'a str,
        /// Exact redirect URI.
        redirect_uri: &'a str,
        /// Exact audience.
        audience: &'a str,
        /// Exact policy reference.
        policy_ref: &'a str,
    },
    /// One key's enrollment in its application.
    ClientKey([u8; 32]),
    /// One grant (session); its tokens stop authorizing immediately.
    Grant(&'a str),
}

impl Withdrawal<'_> {
    fn kind_and_key(&self) -> (&'static str, Value) {
        match self {
            Withdrawal::Scope => ("scope", json!({})),
            Withdrawal::Subject(s) => ("subject", json!({ "subject_hex": hex::encode(s) })),
            Withdrawal::Client(id) => ("client", json!({ "key_id": hex::encode(id) })),
            Withdrawal::Application(a) => ("application", json!({ "application_id": a })),
            Withdrawal::Redirect {
                application_id,
                redirect_uri,
                audience,
                policy_ref,
            } => (
                "redirect",
                json!({
                    "application_id": application_id,
                    "redirect_uri": redirect_uri,
                    "audience": audience,
                    "policy_ref": policy_ref,
                }),
            ),
            Withdrawal::ClientKey(id) => ("client_key", json!({ "key_id": hex::encode(id) })),
            Withdrawal::Grant(g) => ("grant", json!({ "grant_id": g })),
        }
    }
}

/// Parse hybrid client public keys from canonical unpadded base64url, as
/// emitted by the native client (`public_keys`). Non-canonical encodings and
/// wrong lengths are rejected.
pub fn parse_client_public_keys(ed25519: &str, mldsa65: &str) -> Result<IssuerVerifyingKeys> {
    crate::keyfile::parse_public_keys(ed25519, mldsa65)
}

/// Result of an audit chain verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditChainStatus {
    /// First event that does not verify; `None` when the chain is intact.
    pub first_bad_event_id: Option<i64>,
    /// Events checked.
    pub events: i64,
    /// Head of the chain (ship off-host to detect tail truncation).
    pub head_event_id: i64,
    /// Head hash, lowercase hex.
    pub head_sha256: String,
}

/// Verify the whole audit chain. Connect as `qauth_auditor_runtime`.
pub fn audit_verify(db: &mut Client) -> Result<AuditChainStatus> {
    let r = db
        .query_one(
            "SELECT first_bad_event_id, events, head_event_id, head_sha256
             FROM qauth_security.audit_verify_chain()",
            &[],
        )
        .map_err(admin_error)?;
    Ok(AuditChainStatus {
        first_bad_event_id: r.get(0),
        events: r.get(1),
        head_event_id: r.get(2),
        head_sha256: r.get(3),
    })
}

/// Export up to `limit` (1..=10000) audit events after `after`, with their
/// chain hashes, as JSON objects. Connect as `qauth_auditor_runtime`.
pub fn audit_export(db: &mut Client, after: i64, limit: i32) -> Result<Vec<Value>> {
    let rows = db
        .query(
            "SELECT event_id, recorded_at_ms, actor, action, tenant, issuer, target::text,
                    prev_sha256, row_sha256
             FROM qauth_security.audit_export($1,$2)",
            &[&after, &limit],
        )
        .map_err(admin_error)?;
    rows.iter()
        .map(|r| {
            let target: String = r.get(6);
            Ok(json!({
                "event_id": r.get::<_, i64>(0),
                "recorded_at_ms": r.get::<_, i64>(1),
                "actor": r.get::<_, String>(2),
                "action": r.get::<_, String>(3),
                "tenant": r.get::<_, String>(4),
                "issuer": r.get::<_, String>(5),
                "target": serde_json::from_str::<Value>(&target)
                    .map_err(|_| QAuthError::InvalidInput("audit target".into()))?,
                "prev_sha256": r.get::<_, String>(7),
                "row_sha256": r.get::<_, String>(8),
            }))
        })
        .collect()
}

/// Operator session bound to one tenant/issuer scope.
pub struct AdminService<'a> {
    db: &'a mut Client,
    tenant: &'a str,
    issuer: &'a str,
}

fn admin_error(e: postgres::Error) -> QAuthError {
    // Messages raised by the 0007 functions are operator-facing and contain
    // no secrets; everything else is reported by SQLSTATE only.
    match e.as_db_error() {
        Some(db) if db.code().code() == "P0001" => QAuthError::InvalidInput(db.message().into()),
        Some(db) => {
            QAuthError::InvalidInput(format!("rejected by database ({})", db.code().code()))
        },
        None => QAuthError::RevocationError("Database unavailable".into()),
    }
}

impl<'a> AdminService<'a> {
    /// Bind an authenticated operator connection to one scope.
    pub fn new(db: &'a mut Client, tenant: &'a str, issuer: &'a str) -> Self {
        Self { db, tenant, issuer }
    }

    fn call(&mut self, function: &str, extra: &[&(dyn ToSql + Sync)]) -> Result<()> {
        let mut params: Vec<&(dyn ToSql + Sync)> = vec![&self.tenant, &self.issuer];
        params.extend_from_slice(extra);
        let placeholders = (1..=params.len())
            .map(|i| format!("${i}"))
            .collect::<Vec<_>>()
            .join(",");
        self.db
            .execute(
                &format!("SELECT qauth_security.{function}({placeholders})"),
                &params,
            )
            .map_err(admin_error)?;
        Ok(())
    }

    /// Register the tenant/issuer scope itself.
    pub fn create_scope(&mut self) -> Result<()> {
        self.call("admin_create_scope", &[])
    }

    /// Register a subject identifier mapped by the trusted identity adapter.
    pub fn create_subject(&mut self, subject: &[u8]) -> Result<()> {
        self.call("admin_create_subject", &[&subject])
    }

    /// Register an application.
    pub fn create_application(&mut self, application_id: &str) -> Result<()> {
        self.call("admin_create_application", &[&application_id])
    }

    /// Register one exact redirect/audience/policy combination.
    pub fn add_redirect(
        &mut self,
        application_id: &str,
        redirect_uri: &str,
        audience: &str,
        policy_ref: &str,
    ) -> Result<()> {
        self.call(
            "admin_add_redirect",
            &[&application_id, &redirect_uri, &audience, &policy_ref],
        )
    }

    /// Enroll a client key after verifying its hybrid proof of possession.
    /// Returns the enrolled key ID. A proof is single use; a key ID that was
    /// ever enrolled cannot be enrolled again.
    pub fn enroll_client_key(
        &mut self,
        application_id: &str,
        client: &IssuerVerifyingKeys,
        proof: &str,
    ) -> Result<[u8; 32]> {
        let verified =
            verify_enrollment_proof(client, self.tenant, self.issuer, application_id, proof)?;
        let key_id = verified.key_id;
        self.call(
            "admin_enroll_client_key",
            &[
                &application_id,
                &&key_id[..],
                &&verified.nonce[..],
                &verified.expires_at_ms,
            ],
        )?;
        Ok(key_id)
    }

    /// Validate a policy document for this scope and publish it as a new,
    /// inactive version. Returns (version, document SHA-256 hex). The exact
    /// validated text is what gets stored.
    pub fn publish_policy(&mut self, policy_ref: &str, document: &str) -> Result<(i32, String)> {
        let policy = crate::policy::Policy::parse_validated(document, policy_ref, self.issuer)
            .map_err(|e| match e {
                QAuthError::PolicyError(m) => {
                    QAuthError::InvalidInput(format!("policy rejected: {m}"))
                },
                other => other,
            })?;
        let row = self
            .db
            .query_one(
                "SELECT qauth_security.admin_publish_policy($1,$2,$3,$4,$5)",
                &[
                    &self.tenant,
                    &self.issuer,
                    &policy_ref,
                    &policy.version,
                    &document,
                ],
            )
            .map_err(admin_error)?;
        Ok((
            row.get(0),
            hex::encode(crate::crypto::sha256(document.as_bytes())),
        ))
    }

    /// Activate (or roll back to) a published version. `expected_sha256_hex`
    /// must be the digest of the document the operator reviewed.
    pub fn activate_policy(
        &mut self,
        policy_ref: &str,
        version: i32,
        expected_sha256_hex: &str,
    ) -> Result<()> {
        let digest = hex::decode(expected_sha256_hex)
            .ok()
            .filter(|d| d.len() == 32)
            .ok_or_else(|| {
                QAuthError::InvalidInput("document_sha256 must be 64 hex characters".into())
            })?;
        self.call("admin_activate_policy", &[&policy_ref, &version, &digest])
    }

    /// Every published version in the scope, with the active flag.
    pub fn list_policies(&mut self) -> Result<Vec<Value>> {
        let rows = self
            .db
            .query(
                "SELECT policy_ref, version, label, document_sha256, published_at, published_by, active
                 FROM qauth_security.admin_list_policies($1,$2)",
                &[&self.tenant, &self.issuer],
            )
            .map_err(admin_error)?;
        Ok(rows
            .iter()
            .map(|r| {
                json!({
                    "policy_ref": r.get::<_, String>(0),
                    "version": r.get::<_, i32>(1),
                    "label": r.get::<_, String>(2),
                    "document_sha256": r.get::<_, String>(3),
                    "published_at": r.get::<_, i64>(4),
                    "published_by": r.get::<_, String>(5),
                    "active": r.get::<_, bool>(6),
                })
            })
            .collect())
    }

    /// The exact document of one version (for review before activation).
    pub fn get_policy(&mut self, policy_ref: &str, version: i32) -> Result<(String, String)> {
        let row = self
            .db
            .query_opt(
                "SELECT document, document_sha256 FROM qauth_security.admin_get_policy($1,$2,$3,$4)",
                &[&self.tenant, &self.issuer, &policy_ref, &version],
            )
            .map_err(admin_error)?
            .ok_or_else(|| QAuthError::InvalidInput("no such policy version".into()))?;
        Ok((row.get(0), row.get(1)))
    }

    /// Disaster recovery: fence a restored database (see
    /// `admin_restore_fence`). Returns the number of grants revoked.
    pub fn restore_fence(&mut self, restore_point: i64, revoke_all_grants: bool) -> Result<i64> {
        self.db
            .query_one(
                "SELECT qauth_security.admin_restore_fence($1,$2)",
                &[&restore_point, &revoke_all_grants],
            )
            .map(|r| r.get(0))
            .map_err(admin_error)
    }

    /// Withdraw a remembered OIDC-adapter consent and revoke the subject's
    /// grants issued through that application/audience/policy.
    pub fn withdraw_consent(
        &mut self,
        subject: &[u8],
        application_id: &str,
        audience: &str,
        policy_ref: &str,
    ) -> Result<()> {
        self.call(
            "admin_withdraw_consent",
            &[&subject, &application_id, &audience, &policy_ref],
        )
    }

    /// Withdraw (one-way) a registration, key, subject, scope or grant.
    pub fn withdraw(&mut self, target: &Withdrawal<'_>) -> Result<()> {
        let (kind, key) = target.kind_and_key();
        let key = key.to_string();
        self.db
            .execute(
                "SELECT qauth_security.admin_withdraw($1,$2,$3,$4::text::jsonb)",
                &[&kind, &self.tenant, &self.issuer, &key],
            )
            .map_err(admin_error)?;
        Ok(())
    }
}
