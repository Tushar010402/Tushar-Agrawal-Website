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
pub const MIGRATIONS: [(&str, &str); 12] = [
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
    (
        "0008_oidc_adapter",
        include_str!("../migrations/0008_oidc_adapter.sql"),
    ),
    (
        "0009_policy_versions",
        include_str!("../migrations/0009_policy_versions.sql"),
    ),
    (
        "0010_issuer_keys",
        include_str!("../migrations/0010_issuer_keys.sql"),
    ),
    (
        "0011_audit_chain_restore",
        include_str!("../migrations/0011_audit_chain_restore.sql"),
    ),
    (
        "0012_key_status_gate",
        include_str!("../migrations/0012_key_status_gate.sql"),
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
    /// Expired OIDC adapter browser transactions.
    pub browser_transactions: u64,
    /// Expired, unconsumed or consumed key-enrollment tickets.
    pub pending_enrollments: u64,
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
            "browser_transactions" => &mut self.browser_transactions,
            "pending_enrollments" => &mut self.pending_enrollments,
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
                "SELECT state, deleted FROM qauth_security.purge_expired_state($1, $2)
                 UNION ALL
                 SELECT state, deleted FROM qauth_security.purge_expired_adapter_state($1, $2)",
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

    /// Give the connection back, e.g. to a pool. Each check runs as one
    /// autocommit statement, so no transaction is open afterwards.
    pub fn into_client(self) -> Result<Client> {
        self.client
            .into_inner()
            .map_err(|_| QAuthError::RevocationError("Security state unavailable".into()))
    }
}

/// Bounded pool of connections to the authoritative writer, all opened with
/// [`connect_authoritative`] for ONE database role. Use one pool per role.
///
/// Callers return a connection with [`ConnectionPool::put`] only when the
/// last operation did not fail with a database error; anything else is
/// dropped. Idle connections older than `max_idle_age` are closed instead of
/// reused, so a server-side idle disconnect does not surface as a request
/// failure. At most `max_idle` connections are kept.
#[cfg(feature = "postgres-tls")]
const POOL_PROBE_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// The pool must be dropped on a blocking thread (not inside an async
/// runtime): each synchronous `postgres::Client` owns a runtime of its own.
#[cfg(feature = "postgres-tls")]
pub struct ConnectionPool {
    config: zeroize::Zeroizing<String>,
    dev_loopback_no_tls: bool,
    idle: Mutex<Vec<(Client, std::time::Instant)>>,
    max_idle: usize,
    max_idle_age: std::time::Duration,
}

#[cfg(feature = "postgres-tls")]
impl ConnectionPool {
    /// Create an empty pool; connections are opened on demand.
    pub fn new(
        config: zeroize::Zeroizing<String>,
        dev_loopback_no_tls: bool,
        max_idle: usize,
        max_idle_age: std::time::Duration,
    ) -> Self {
        Self {
            config,
            dev_loopback_no_tls,
            idle: Mutex::new(Vec::new()),
            max_idle,
            max_idle_age,
        }
    }

    /// Reuse a fresh idle connection or open a new one.
    pub fn get(&self) -> Result<Client> {
        loop {
            let candidate = self
                .idle
                .lock()
                .map_err(|_| QAuthError::RevocationError("Database unavailable".into()))?
                .pop();
            match candidate {
                Some((mut client, since))
                    if !client.is_closed() && since.elapsed() <= self.max_idle_age =>
                {
                    // A database restart is only noticed on the next round trip.
                    // Probe connections that sat idle; hot reuse pays nothing.
                    if since.elapsed() > POOL_PROBE_AFTER
                        && client.is_valid(std::time::Duration::from_secs(2)).is_err()
                    {
                        continue;
                    }
                    return Ok(client);
                },
                Some(_) => continue, // stale or closed: drop it and look again
                None => return connect_authoritative(&self.config, self.dev_loopback_no_tls),
            }
        }
    }

    /// Return a healthy connection. Closed connections and overflow are dropped.
    pub fn put(&self, client: Client) {
        if client.is_closed() {
            return;
        }
        if let Ok(mut idle) = self.idle.lock() {
            let max_age = self.max_idle_age;
            idle.retain(|(c, since)| !c.is_closed() && since.elapsed() <= max_age);
            if idle.len() < self.max_idle {
                idle.push((client, std::time::Instant::now()));
            }
        }
    }

    /// Connections currently idle in the pool.
    pub fn idle_len(&self) -> usize {
        self.idle.lock().map(|v| v.len()).unwrap_or(0)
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
        let key_id = hex::encode(check.issuer_key_id);
        // The SQL function runs in one implicit transaction. No access is
        // granted unless the database confirms the nonce reservation and
        // that the registry does not mark the issuer key compromised.
        let row = client
            .query_one(
                "SELECT qauth_security.authorize_request_keyed(
                $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13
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
                    &key_id,
                ],
            )
            .map_err(|_| QAuthError::RevocationError("Security state unavailable".into()))?;
        let allowed: Option<bool> = row
            .try_get(0)
            .map_err(|_| QAuthError::RevocationError("Invalid security state response".into()))?;
        Ok(allowed.unwrap_or(false))
    }
}
