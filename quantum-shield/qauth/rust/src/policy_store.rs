//! Active-policy cache for resource services (migration 0009).
//!
//! The store keeps an immutable snapshot of the ACTIVE version of every
//! policy in one tenant/issuer scope. A request uses the snapshot if it is
//! younger than `refresh`; otherwise the store reloads from the database.
//! Every loaded document must hash to its stored SHA-256 and pass
//! [`Policy::parse_validated`] for its own registration; anything else is
//! left out of the snapshot, so requests under that policy are denied (never
//! evaluated with ignored conditions). If the database cannot be read, the
//! previous snapshot is used only while it is younger than `max_stale`;
//! after that the store fails closed with an unavailability error (503).
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::crypto::sha256;
use crate::error::{QAuthError, Result};
use crate::policy::{Policy, PolicyEngine};

/// One active policy version as stored.
pub struct PolicyRow {
    /// Policy reference (`pol` claim).
    pub policy_ref: String,
    /// Active version number.
    pub version: i32,
    /// Exact JSON document.
    pub document: String,
    /// Stored SHA-256 of the document.
    pub document_sha256: Vec<u8>,
}

/// Immutable view used for a request.
pub struct PolicySnapshot {
    /// Engine holding only validated, active policies.
    pub engine: PolicyEngine,
    /// Loaded (policy_ref, version) pairs.
    pub loaded: Vec<(String, i32)>,
    /// Active versions that were refused (digest mismatch or invalid).
    pub refused: Vec<(String, i32)>,
    fetched: Instant,
}

/// Refreshing, fail-closed store of active policies for one scope.
pub struct PolicyStore {
    issuer: String,
    refresh: Duration,
    max_stale: Duration,
    current: RwLock<Option<Arc<PolicySnapshot>>>,
}

impl PolicyStore {
    /// `refresh` must not exceed `max_stale`.
    pub fn new(issuer: &str, refresh: Duration, max_stale: Duration) -> Result<Self> {
        if refresh.is_zero() || refresh > max_stale {
            return Err(QAuthError::InvalidInput("policy refresh/staleness".into()));
        }
        Ok(Self {
            issuer: issuer.to_owned(),
            refresh,
            max_stale,
            current: RwLock::new(None),
        })
    }

    /// Build a snapshot from rows, refusing tampered or invalid documents.
    pub fn build(&self, rows: Vec<PolicyRow>, now: Instant) -> PolicySnapshot {
        let mut engine = PolicyEngine::new();
        let mut loaded = Vec::new();
        let mut refused = Vec::new();
        for row in rows {
            let intact = row.document_sha256.len() == 32
                && crate::crypto::constant_time_eq(
                    &sha256(row.document.as_bytes()),
                    &row.document_sha256,
                );
            match (
                intact,
                Policy::parse_validated(&row.document, &row.policy_ref, &self.issuer),
            ) {
                (true, Ok(policy)) => {
                    engine.load_policy(policy);
                    loaded.push((row.policy_ref, row.version));
                },
                _ => refused.push((row.policy_ref, row.version)),
            }
        }
        PolicySnapshot {
            engine,
            loaded,
            refused,
            fetched: now,
        }
    }

    /// Current snapshot, reloading through `load` when it is older than
    /// `refresh`. Fails closed once no snapshot younger than `max_stale`
    /// exists and the database cannot be read.
    pub fn snapshot_with<F>(&self, now: Instant, load: F) -> Result<Arc<PolicySnapshot>>
    where
        F: FnOnce() -> Result<Vec<PolicyRow>>,
    {
        let unavailable = || QAuthError::RevocationError("Policy state unavailable".into());
        let existing = self.current.read().map_err(|_| unavailable())?.clone();
        if let Some(s) = &existing {
            if now.saturating_duration_since(s.fetched) < self.refresh {
                return Ok(s.clone());
            }
        }
        match load() {
            Ok(rows) => {
                let fresh = Arc::new(self.build(rows, now));
                for (policy, version) in &fresh.refused {
                    // Names and versions only; never document contents.
                    eprintln!("QAuth policy {policy} version {version} refused: digest or validation failure");
                }
                *self.current.write().map_err(|_| unavailable())? = Some(fresh.clone());
                Ok(fresh)
            },
            Err(_) => match existing {
                Some(s) if now.saturating_duration_since(s.fetched) <= self.max_stale => Ok(s),
                _ => Err(unavailable()),
            },
        }
    }
}

/// Read the active versions for a scope (resource role: EXECUTE on
/// `qauth_security.active_policies`).
#[cfg(feature = "postgres-state")]
pub fn load_active_policies(
    client: &mut postgres::Client,
    tenant: &str,
    issuer: &str,
) -> Result<Vec<PolicyRow>> {
    let rows = client
        .query(
            "SELECT policy_ref, version, document, document_sha256
             FROM qauth_security.active_policies($1, $2)",
            &[&tenant, &issuer],
        )
        .map_err(|_| QAuthError::RevocationError("Policy state unavailable".into()))?;
    Ok(rows
        .iter()
        .map(|r| PolicyRow {
            policy_ref: r.get(0),
            version: r.get(1),
            document: r.get(2),
            document_sha256: r.get(3),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISS: &str = "https://qauth.example.test/";

    fn row(policy_ref: &str, version: i32, effect: &str) -> PolicyRow {
        let document = format!(
            r#"{{"id":"{policy_ref}","version":"v{version}","issuer":"{ISS}","rules":[{{"effect":"{effect}","resources":["*"],"actions":["*"]}}]}}"#
        );
        PolicyRow {
            policy_ref: policy_ref.into(),
            version,
            document_sha256: sha256(document.as_bytes()).to_vec(),
            document,
        }
    }

    #[test]
    fn refuses_tampered_and_invalid_documents() {
        let store = PolicyStore::new(ISS, Duration::from_secs(5), Duration::from_secs(30)).unwrap();
        let mut tampered = row("urn:b", 1, "allow");
        tampered.document = tampered.document.replace("allow", "deny");
        let mut wrong_issuer = row("urn:c", 1, "allow");
        wrong_issuer.document = wrong_issuer.document.replace(ISS, "https://evil.example/");
        wrong_issuer.document_sha256 = sha256(wrong_issuer.document.as_bytes()).to_vec();
        let snap = store.build(
            vec![row("urn:a", 3, "allow"), tampered, wrong_issuer],
            Instant::now(),
        );
        assert_eq!(snap.loaded, vec![("urn:a".to_string(), 3)]);
        assert_eq!(snap.refused.len(), 2);
        assert!(snap.engine.get_policy("urn:a").is_some());
        assert!(snap.engine.get_policy("urn:b").is_none());
        assert!(snap.engine.get_policy("urn:c").is_none());
    }

    #[test]
    fn refreshes_and_fails_closed_after_max_staleness() {
        let store = PolicyStore::new(ISS, Duration::from_secs(5), Duration::from_secs(30)).unwrap();
        let t0 = Instant::now();
        let first = store
            .snapshot_with(t0, || Ok(vec![row("urn:a", 1, "allow")]))
            .unwrap();
        assert_eq!(first.loaded[0].1, 1);
        // Fresh: no reload attempted.
        let again = store
            .snapshot_with(t0 + Duration::from_secs(2), || panic!("must not reload"))
            .unwrap();
        assert_eq!(again.loaded[0].1, 1);
        // Stale: reload picks up the newly activated version.
        let next = store
            .snapshot_with(t0 + Duration::from_secs(6), || {
                Ok(vec![row("urn:a", 2, "deny")])
            })
            .unwrap();
        assert_eq!(next.loaded[0].1, 2);
        // Database down: the last snapshot is used within max_stale ...
        let t1 = t0 + Duration::from_secs(6);
        let held = store
            .snapshot_with(t1 + Duration::from_secs(20), || {
                Err(QAuthError::RevocationError("down".into()))
            })
            .unwrap();
        assert_eq!(held.loaded[0].1, 2);
        // ... and refused after it.
        let refused = store.snapshot_with(t1 + Duration::from_secs(31), || {
            Err(QAuthError::RevocationError("down".into()))
        });
        assert!(matches!(refused, Err(QAuthError::RevocationError(_))));
        // A store that never loaded has nothing to fall back on.
        let cold = PolicyStore::new(ISS, Duration::from_secs(5), Duration::from_secs(30)).unwrap();
        assert!(cold
            .snapshot_with(t0, || Err(QAuthError::RevocationError("down".into())))
            .is_err());
        assert!(PolicyStore::new(ISS, Duration::from_secs(60), Duration::from_secs(30)).is_err());
    }
}
