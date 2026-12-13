//! Native PostgreSQL-backed request authorization state.
//!
//! The caller owns connection creation, TLS verification and credentials.
//! Install the versioned migration as a separate privileged operation.
//! The synchronous adapter is intended for blocking workers, not an async
//! runtime executor thread. No cache or permissive fallback is used.

use crate::error::{QAuthError, Result};
use crate::request::{RequestSecurityState, SecurityCheck};
use postgres::Client;
use std::sync::Mutex;

/// Schema migration for the initial experimental security state.
pub const SCHEMA_V1: &str = include_str!("../migrations/0001_security_state.sql");

/// PostgreSQL adapter. Each instance serializes use of its own connection;
/// row locks and a database uniqueness constraint coordinate across instances.
pub struct PostgresSecurityState {
    client: Mutex<Client>,
}

impl PostgresSecurityState {
    /// Wrap an already established, trusted PostgreSQL connection.
    /// A connection pool/worker supervisor may replace failed instances.
    pub fn new(client: Client) -> Self {
        Self {
            client: Mutex::new(client),
        }
    }
}

impl RequestSecurityState for PostgresSecurityState {
    fn check_and_consume(&self, check: &SecurityCheck<'_>) -> Result<bool> {
        let timestamp =
            i64::try_from(check.proof_timestamp_ms).map_err(|_| QAuthError::InvalidProof)?;
        let expires =
            i64::try_from(check.proof_expires_at_ms).map_err(|_| QAuthError::InvalidProof)?;
        let mut client = self
            .client
            .lock()
            .map_err(|_| QAuthError::RevocationError("Security state unavailable".into()))?;
        // The SQL function runs in one implicit transaction. No access is
        // granted unless the database confirms the nonce reservation.
        let row = client
            .query_one(
                "SELECT qauth_security.authorize_request(
                $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12
            )",
                &[
                    &check.tenant,
                    &check.issuer,
                    &check.subject,
                    &check.grant_id,
                    &&check.revocation_id[..],
                    &check.issued_at,
                    &check.not_before,
                    &check.token_expires_at,
                    &&check.client_id[..],
                    &&check.nonce[..],
                    &timestamp,
                    &expires,
                ],
            )
            .map_err(|_| QAuthError::RevocationError("Security state unavailable".into()))?;
        let allowed: Option<bool> = row
            .try_get(0)
            .map_err(|_| QAuthError::RevocationError("Invalid security state response".into()))?;
        Ok(allowed.unwrap_or(false))
    }
}
