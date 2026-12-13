//! One bounded retention run for QAuth replay/reuse state (migration 0006).
//!
//! Run from a scheduler (cron, systemd timer, Kubernetes CronJob) as a login
//! role whose only privilege is membership in `qauth_retention_runtime`.
//! Configuration comes from the environment only; nothing is read from argv:
//!
//! - `QAUTH_RETENTION_DATABASE_URL` (required): libpq connection string to the
//!   authoritative writer. TLS with certificate verification is mandatory.
//! - `QAUTH_RETENTION_MARGIN_SECONDS` (default 86400, minimum 3600): how long
//!   after expiry a record is kept. Choose it larger than the worst clock
//!   step-back you would tolerate before failing closed.
//! - `QAUTH_RETENTION_BATCH` (default 1000, 1..=100000): rows per table per pass.
//! - `QAUTH_RETENTION_MAX_PASSES` (default 100): upper bound on passes per run.
//! - `QAUTH_DEV_DB_NO_TLS=1`: disposable local fixtures only (loopback hosts).
//!
//! Prints a JSON report of deleted row counts. Exit status 1 means the run
//! failed or was refused (for example after a database clock step-back); no
//! detail is printed, investigate with database logs.
use std::env;

use qauth::postgres_state::{connect_authoritative, purge_expired_state};
use serde_json::json;
use zeroize::Zeroizing;

fn setting<T: std::str::FromStr>(name: &str, default: T) -> Result<T, ()> {
    match env::var(name) {
        Ok(v) => v.parse().map_err(|_| ()),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(_) => Err(()),
    }
}

fn run() -> Result<serde_json::Value, ()> {
    let url = Zeroizing::new(env::var("QAUTH_RETENTION_DATABASE_URL").map_err(|_| ())?);
    let margin: i32 = setting("QAUTH_RETENTION_MARGIN_SECONDS", 86_400)?;
    let batch: i32 = setting("QAUTH_RETENTION_BATCH", 1_000)?;
    let passes: u32 = setting("QAUTH_RETENTION_MAX_PASSES", 100)?;
    if !(1..=100_000).contains(&batch) || !(1..=10_000).contains(&passes) {
        return Err(());
    }
    let dev_no_tls = env::var("QAUTH_DEV_DB_NO_TLS").ok().as_deref() == Some("1");
    let mut client = connect_authoritative(&url, dev_no_tls).map_err(|_| ())?;
    let r = purge_expired_state(&mut client, margin, batch, passes).map_err(|_| ())?;
    Ok(json!({
        "proof_nonces": r.proof_nonces,
        "identity_assertion_replays": r.identity_assertion_replays,
        "authorization_codes": r.authorization_codes,
        "issued_tokens": r.issued_tokens,
        "refresh_secrets": r.refresh_secrets,
        "grant_sessions": r.grant_sessions,
        "grants": r.grants,
        "passes": r.passes,
        "complete": r.passes < passes,
    }))
}

fn main() {
    match run() {
        Ok(report) => println!("{report}"),
        Err(()) => {
            eprintln!("QAuth retention run failed or was refused");
            std::process::exit(1);
        },
    }
}
