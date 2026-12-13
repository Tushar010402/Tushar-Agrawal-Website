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

/// Every schema migration, in the order it must be applied. Apply each one
/// exactly once, as the schema owner, in a separate privileged operation.
pub const MIGRATIONS: [(&str, &str); 7] = [
    ("0001_security_state", SCHEMA_V1),
    (
        "0002_authorization_codes",
        include_str!("../migrations/0002_authorization_codes.sql"),
    ),
    (
        "0003_sessions",
        include_str!("../migrations/0003_sessions.sql"),
    ),
    (
        "0004_identity_assertions",
        include_str!("../migrations/0004_identity_assertions.sql"),
    ),
    (
        "0005_role_boundaries",
        include_str!("../migrations/0005_role_boundaries.sql"),
    ),
    (
        "0006_bounded_retention",
        include_str!("../migrations/0006_bounded_retention.sql"),
    ),
    (
        "0007_admin_audit",
        include_str!("../migrations/0007_admin_audit.sql"),
    ),
];

/// Connect to the authoritative PostgreSQL writer for runtime use.
///
/// `config` is a libpq-style connection string. TLS is required and the
/// server certificate is verified with the platform trust store. Only when
/// `dev_loopback_no_tls` is set (disposable local fixtures) is plaintext
/// allowed, and then every host must be a loopback IP address. Read-only
/// standbys are refused; statement and lock timeouts are bounded. Errors are
/// generic so connection details never reach logs or clients.
#[cfg(feature = "postgres-tls")]
pub fn connect_authoritative(config: &str, dev_loopback_no_tls: bool) -> Result<Client> {
    use postgres::config::{Host, SslMode, TargetSessionAttrs};
    use postgres::{Config, NoTls};
    use std::net::IpAddr;
    use std::time::Duration;

    let db_error = || QAuthError::RevocationError("Database unavailable".into());
    let mut cfg: Config = config.parse().map_err(|_| db_error())?;
    cfg.connect_timeout(Duration::from_secs(5));
    cfg.target_session_attrs(TargetSessionAttrs::ReadWrite);
    cfg.options("-c statement_timeout=5000 -c lock_timeout=3000");
    if dev_loopback_no_tls {
        let loopback = |h: &Host| match h {
            Host::Tcp(host) => host
                .parse::<IpAddr>()
                .map(|ip| ip.is_loopback())
                .unwrap_or(false),
            #[allow(unreachable_patterns)]
            _ => false,
        };
        if cfg.get_hosts().is_empty()
            || !cfg.get_hosts().iter().all(loopback)
            || cfg.get_hostaddrs().iter().any(|ip| !ip.is_loopback())
        {
            return Err(db_error());
        }
        cfg.ssl_mode(SslMode::Disable);
        cfg.connect(NoTls).map_err(|_| db_error())
    } else {
        cfg.ssl_mode(SslMode::Require);
        let tls = native_tls::TlsConnector::builder()
            .build()
            .map_err(|_| db_error())?;
        cfg.connect(postgres_native_tls::MakeTlsConnector::new(tls))
            .map_err(|_| db_error())
    }
}

/// Smallest retention margin the database accepts (one hour).
pub const MIN_RETENTION_MARGIN_SECONDS: i32 = 3600;

/// Rows removed by [`purge_expired_state`], per state table.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RetentionReport {
    /// Proof nonces past their acceptance window.
    pub proof_nonces: u64,
    /// One-time identity assertion replay records.
    pub identity_assertion_replays: u64,
    /// Expired authorization codes.
    pub authorization_codes: u64,
    /// Expired access-token allowlist records.
    pub issued_tokens: u64,
    /// Refresh secrets of grants past absolute expiry.
    pub refresh_secrets: u64,
    /// Sessions of grants past absolute expiry.
    pub grant_sessions: u64,
    /// Grants past absolute expiry.
    pub grants: u64,
    /// Bounded passes executed.
    pub passes: u32,
}

impl RetentionReport {
    fn add(&mut self, state: &str, deleted: i64) -> Result<u64> {
        let n = u64::try_from(deleted).map_err(|_| retention_error())?;
        let slot = match state {
            "proof_nonces" => &mut self.proof_nonces,
            "identity_assertion_replays" => &mut self.identity_assertion_replays,
            "authorization_codes" => &mut self.authorization_codes,
            "issued_tokens" => &mut self.issued_tokens,
            "refresh_secrets" => &mut self.refresh_secrets,
            "grant_sessions" => &mut self.grant_sessions,
            "grants" => &mut self.grants,
            _ => return Err(retention_error()),
        };
        *slot = slot.checked_add(n).ok_or_else(retention_error)?;
        Ok(n)
    }
}

fn retention_error() -> QAuthError {
    QAuthError::RevocationError("Retention pass failed".into())
}

/// Delete replay/reuse state that can no longer affect any decision, in
/// bounded passes, until a pass deletes nothing or `max_passes` is reached.
///
/// Connect as a role holding only EXECUTE on
/// `qauth_security.purge_expired_state` (see deploy/roles.sql). The database
/// enforces the margin floor, refuses to run after a backwards clock step and
/// raises the deletion watermark before deleting anything. Each pass commits
/// on its own, so an interrupted run is safe to repeat.
pub fn purge_expired_state(
    client: &mut Client,
    margin_seconds: i32,
    batch_limit: i32,
    max_passes: u32,
) -> Result<RetentionReport> {
    if margin_seconds < MIN_RETENTION_MARGIN_SECONDS || batch_limit < 1 || max_passes == 0 {
        return Err(retention_error());
    }
    let mut report = RetentionReport::default();
    for _ in 0..max_passes {
        let rows = client
            .query(
                "SELECT state, deleted FROM qauth_security.purge_expired_state($1, $2)",
                &[&margin_seconds, &batch_limit],
            )
            .map_err(|_| retention_error())?;
        report.passes += 1;
        let mut pass_total = 0u64;
        for row in rows {
            let state: String = row.try_get(0).map_err(|_| retention_error())?;
            let deleted: i64 = row.try_get(1).map_err(|_| retention_error())?;
            pass_total = pass_total.saturating_add(report.add(&state, deleted)?);
        }
        if pass_total == 0 {
            break;
        }
    }
    Ok(report)
}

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
