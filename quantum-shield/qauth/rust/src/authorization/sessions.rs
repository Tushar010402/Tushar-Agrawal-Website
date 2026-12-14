//! Sender-constrained refresh rotation and grant logout.
use super::*;

const IDLE_TTL: i64 = 7 * 24 * 3600;
const REFRESH_DOMAIN: &[u8] = b"QAuth/refresh-secret/digest/v3\0";
const SESSION_DOMAIN: &[u8] = b"QAuth/session-operation/v3\0";

/// Apply after authorization migration 0002.
pub const SESSION_SCHEMA_V3: &str = include_str!("../../migrations/0003_sessions.sql");

/// Supported session operation. Separate proof domains forbid substitution.
#[derive(Clone, Copy)]
pub enum SessionOperation {
    /// Rotate a refresh secret and issue a new access token.
    Refresh,
    /// Revoke the grant and its entire refresh family.
    Logout,
}

impl SessionOperation {
    fn purpose(self) -> &'static str {
        match self {
            Self::Refresh => "QAuth/refresh/v3",
            Self::Logout => "QAuth/logout/v3",
        }
    }
}

/// Client-supplied session input; the subject, grant, audience and policy
/// are recovered from the authoritative database, never from request fields.
pub struct SessionRequest<'a> {
    /// Current opaque refresh credential.
    pub refresh_token: &'a str,
    /// Logical enrolled application.
    pub application_id: &'a str,
}

fn refresh_digest(secret: &str) -> Result<[u8; 32]> {
    let raw = decode_32(secret)?;
    let mut data = Zeroizing::new(REFRESH_DOMAIN.to_vec());
    data.extend_from_slice(&raw);
    Ok(sha256(&data))
}

fn new_refresh() -> Result<(Zeroizing<String>, [u8; 32])> {
    let raw = secret32()?;
    let encoded = Zeroizing::new(URL_SAFE_NO_PAD.encode(*raw));
    let digest = refresh_digest(&encoded)?;
    Ok((encoded, digest))
}

fn session_transcript(
    tenant: &str,
    issuer: &str,
    request: &SessionRequest<'_>,
    operation: SessionOperation,
) -> Result<Zeroizing<Vec<u8>>> {
    application_id(request.application_id)?;
    let mut data = Zeroizing::new(SESSION_DOMAIN.to_vec());
    for field in [tenant, issuer, request.application_id, operation.purpose()] {
        if field.is_empty() || field.len() > 2048 {
            return Err(denied());
        }
        data.extend_from_slice(&(field.len() as u32).to_be_bytes());
        data.extend_from_slice(field.as_bytes());
    }
    data.extend_from_slice(&refresh_digest(request.refresh_token)?);
    Ok(data)
}

/// Sign a refresh or logout request using the enrolled hybrid client keys.
/// Logout uses the configured token endpoint as its semantic proof target,
/// with a distinct signed operation. The HTTP adapter must bind that endpoint.
pub fn create_session_proof(
    client: &IssuerSigningKeys,
    tenant: &str,
    issuer: &str,
    token_endpoint: &str,
    request: &SessionRequest<'_>,
    operation: SessionOperation,
) -> Result<String> {
    https_uri(token_endpoint, 2048)?;
    let data = session_transcript(tenant, issuer, request, operation)?;
    let input = RequestInput {
        method: "POST",
        target: token_endpoint,
        body: Some(&data[..]),
    };
    Ok(HybridRequestProof::create(client, operation.purpose(), &input)?.encode())
}

// One column per argument keeps the SQL binding auditable against migration 0003.
#[allow(clippy::too_many_arguments)]
pub(super) fn insert_initial_session(
    tx: &mut Transaction<'_>,
    tenant: &str,
    issuer: &str,
    grant: &str,
    app: &str,
    redirect: &str,
    audience: &str,
    policy: &str,
    now: i64,
    absolute: i64,
) -> Result<Zeroizing<String>> {
    let idle = now.checked_add(IDLE_TTL).ok_or_else(denied)?.min(absolute);
    let (secret, digest) = new_refresh()?;
    tx.execute(
        "INSERT INTO qauth_security.grant_sessions
        (tenant,issuer,grant_id,application_id,redirect_uri,audience,policy_ref,idle_expires_at)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
        &[
            &tenant, &issuer, &grant, &app, &redirect, &audience, &policy, &idle,
        ],
    )
    .map_err(database_error)?;
    tx.execute(
        "INSERT INTO qauth_security.refresh_secrets
        (tenant,issuer,secret_digest,grant_id,issued_at,expires_at) VALUES($1,$2,$3,$4,$5,$6)",
        &[&tenant, &issuer, &&digest[..], &grant, &now, &idle],
    )
    .map_err(database_error)?;
    Ok(secret)
}

struct SessionRow {
    subject: Vec<u8>,
    grant: String,
    audience: String,
    policy: String,
    absolute: i64,
    idle: i64,
    issued: i64,
    expires: i64,
    consumed: Option<i64>,
}

impl<'a> AuthorizationService<'a> {
    /// Rotate a refresh secret. A newly signed use of an already consumed
    /// refresh secret revokes the whole family; a replay of the identical
    /// proof nonce is rejected without revoking a legitimate session.
    pub fn refresh(
        &self,
        request: &SessionRequest<'_>,
        client: &IssuerVerifyingKeys,
        proof: &str,
    ) -> Result<IssuedAccessToken> {
        self.session_operation(request, client, proof, SessionOperation::Refresh)?
            .ok_or_else(denied)
    }

    /// Sender-constrained logout. Revokes all access and refresh credentials
    /// belonging to the grant. A successful response contains no secret.
    pub fn logout(
        &self,
        request: &SessionRequest<'_>,
        client: &IssuerVerifyingKeys,
        proof: &str,
    ) -> Result<()> {
        self.session_operation(request, client, proof, SessionOperation::Logout)?;
        Ok(())
    }

    fn session_operation(
        &self,
        request: &SessionRequest<'_>,
        client: &IssuerVerifyingKeys,
        proof: &str,
        operation: SessionOperation,
    ) -> Result<Option<IssuedAccessToken>> {
        let data = session_transcript(self.tenant, self.issuer, request, operation)?;
        let input = RequestInput {
            method: "POST",
            target: self.token_endpoint,
            body: Some(&data[..]),
        };
        let proof = HybridRequestProof::decode(proof)?;
        let proof_expiry =
            i64::try_from(proof.verify(client, &token_reference(operation.purpose()), &input)?)
                .map_err(|_| denied())?;
        let nonce = proof.nonce();
        let digest = refresh_digest(request.refresh_token)?;
        let client_id = client.key_id();
        let mut db = self.db.lock().map_err(|_| denied())?;
        let mut tx = db.transaction().map_err(database_error)?;

        // Match exact enrolled client/app and authoritative grant metadata.
        // Updating the grant takes a lock conflicting with resource checks.
        let row = tx.query_opt(
            "SELECT g.subject,g.grant_id,se.audience,se.policy_ref,g.expires_at,
                    se.idle_expires_at,rt.issued_at,rt.expires_at,rt.consumed_at
             FROM qauth_security.refresh_secrets rt
             JOIN qauth_security.grant_sessions se USING(tenant,issuer,grant_id)
             JOIN qauth_security.grants g USING(tenant,issuer,grant_id)
             JOIN qauth_security.application_redirects r
                USING(tenant,issuer,application_id,redirect_uri,audience,policy_ref)
             JOIN qauth_security.applications a USING(tenant,issuer,application_id)
             JOIN qauth_security.enrolled_application_keys k USING(tenant,issuer,application_id,client_id)
             JOIN qauth_security.clients c USING(tenant,issuer,client_id)
             JOIN qauth_security.subjects s USING(tenant,issuer,subject)
             JOIN qauth_security.scopes sc USING(tenant,issuer)
             WHERE rt.tenant=$1 AND rt.issuer=$2 AND rt.secret_digest=$3
                AND g.client_id=$4 AND se.application_id=$5
                AND g.active AND r.active AND a.active AND k.active AND c.active AND s.active AND sc.active
             FOR UPDATE OF g,se,rt FOR SHARE OF r,a,k,c,s,sc",
            &[&self.tenant,&self.issuer,&&digest[..],&&client_id[..],&request.application_id],
        ).map_err(database_error)?.ok_or_else(denied)?;
        let session = SessionRow {
            subject: row.try_get(0).map_err(database_error)?,
            grant: row.try_get(1).map_err(database_error)?,
            audience: row.try_get(2).map_err(database_error)?,
            policy: row.try_get(3).map_err(database_error)?,
            absolute: row.try_get(4).map_err(database_error)?,
            idle: row.try_get(5).map_err(database_error)?,
            issued: row.try_get(6).map_err(database_error)?,
            expires: row.try_get(7).map_err(database_error)?,
            consumed: row.try_get(8).map_err(database_error)?,
        };
        let ms = db_clock(&mut tx)?;
        let now = ms / 1000;
        if ms > proof_expiry
            || ms < proof_expiry.saturating_sub(120_000)
            || now < session.issued
            || now >= session.absolute
            || now >= session.idle
        {
            return Err(denied());
        }

        // The same nonce ledger is used for resource and session proofs.
        // No refresh reuse signal is acted on before authenticating the proof.
        if tx.execute(
            "INSERT INTO qauth_security.proof_nonces(tenant,issuer,client_id,nonce,expires_at_ms)
             VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
            &[&self.tenant,&self.issuer,&&client_id[..],&&nonce[..],&proof_expiry],
        ).map_err(database_error)? != 1 { return Err(denied()); }
        let ms = db_clock(&mut tx)?;
        let now = ms / 1000;
        if ms > proof_expiry
            || ms < proof_expiry.saturating_sub(120_000)
            || now < session.issued
            || now >= session.absolute
            || now >= session.idle
        {
            return Err(denied());
        }

        if session.consumed.is_some() || matches!(operation, SessionOperation::Logout) {
            // A fresh, authenticated presentation of a spent secret is reuse.
            // Commit the revocation before returning the generic denial.
            tx.execute(
                "UPDATE qauth_security.grants SET active=false WHERE tenant=$1 AND issuer=$2 AND grant_id=$3",
                &[&self.tenant,&self.issuer,&session.grant],
            ).map_err(database_error)?;
            tx.commit().map_err(database_error)?;
            return if matches!(operation, SessionOperation::Logout) {
                Ok(None)
            } else {
                Err(denied())
            };
        }
        if now >= session.expires {
            return Err(denied());
        }
        let idle = now
            .checked_add(IDLE_TTL)
            .ok_or_else(denied)?
            .min(session.absolute);
        let expires = now.checked_add(ACCESS_TTL).ok_or_else(denied)?.min(idle);
        if expires <= now {
            return Err(denied());
        }
        let mut payload = QTokenPayload::new(
            session.subject,
            self.issuer.to_owned(),
            vec![session.audience],
            session.policy,
            expires - now,
        );
        payload.iat = now;
        payload.nbf = now;
        payload.exp = expires;
        payload
            .cst
            .insert("tenant".into(), serde_json::json!(self.tenant));
        payload
            .cst
            .insert("grant".into(), serde_json::json!(&session.grant));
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
        let (next, next_digest) = new_refresh()?;
        let ms = db_clock(&mut tx)?;
        let consumed = ms / 1000;
        if ms > proof_expiry
            || ms < proof_expiry.saturating_sub(120_000)
            || consumed < now
            || consumed >= session.expires
            || consumed >= session.idle
            || consumed >= expires
        {
            return Err(denied());
        }
        if tx
            .execute(
                "UPDATE qauth_security.refresh_secrets SET consumed_at=$4
             WHERE tenant=$1 AND issuer=$2 AND secret_digest=$3 AND consumed_at IS NULL",
                &[&self.tenant, &self.issuer, &&digest[..], &consumed],
            )
            .map_err(database_error)?
            != 1
        {
            return Err(denied());
        }
        tx.execute(
            "UPDATE qauth_security.grant_sessions SET idle_expires_at=$4
             WHERE tenant=$1 AND issuer=$2 AND grant_id=$3",
            &[&self.tenant, &self.issuer, &session.grant, &idle],
        )
        .map_err(database_error)?;
        tx.execute(
            "INSERT INTO qauth_security.refresh_secrets(tenant,issuer,secret_digest,grant_id,issued_at,expires_at)
             VALUES($1,$2,$3,$4,$5,$6)",
            &[&self.tenant,&self.issuer,&&next_digest[..],&session.grant,&now,&idle],
        ).map_err(database_error)?;
        tx.execute(
            "INSERT INTO qauth_security.issued_tokens(tenant,issuer,revocation_id,grant_id,issued_at,not_before,expires_at)
             VALUES($1,$2,$3,$4,$5,$5,$6)",
            &[&self.tenant,&self.issuer,&&payload.rid[..],&session.grant,&now,&expires],
        ).map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        Ok(Some(IssuedAccessToken {
            access_token: encoded,
            refresh_token: next,
            expires_in: expires - now,
            grant_id: session.grant,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secret_domains_and_operation_binding() {
        let (secret, digest) = new_refresh().unwrap();
        assert_eq!(secret.len(), 43);
        assert_eq!(refresh_digest(&secret).unwrap(), digest);
        assert_ne!(super::super::code_digest(&secret).unwrap(), digest);
        let request = SessionRequest {
            refresh_token: &secret,
            application_id: "test",
        };
        assert_ne!(
            &*session_transcript(
                "t",
                "https://issuer.test/",
                &request,
                SessionOperation::Refresh
            )
            .unwrap(),
            &*session_transcript(
                "t",
                "https://issuer.test/",
                &request,
                SessionOperation::Logout
            )
            .unwrap()
        );
    }
}
