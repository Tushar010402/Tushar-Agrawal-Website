//! Shared hardening helpers for the QAuth HTTP binaries (feature
//! `http-service`): bounded configuration parsing, a global token-bucket
//! limiter, JSON responses with security headers, JSON 404/405 fallbacks and
//! graceful-shutdown signal handling.
use std::env;
use std::time::Instant;

use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::error::{QAuthError, Result};

fn invalid() -> QAuthError {
    QAuthError::InvalidProof
}

/// Headers every QAuth HTTP response carries (JSON and HTML alike).
pub fn apply_security_headers(r: &mut Response) {
    let h = r.headers_mut();
    h.insert("cache-control", HeaderValue::from_static("no-store"));
    h.insert("pragma", HeaderValue::from_static("no-cache"));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    if !h.contains_key("content-security-policy") {
        h.insert(
            "content-security-policy",
            HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
        );
    }
}

/// JSON response with the standard security headers.
pub fn response(status: StatusCode, value: Value) -> Response {
    let mut r = (status, Json(value)).into_response();
    apply_security_headers(&mut r);
    r
}

/// Parse an optional numeric setting with a default and inclusive bounds.
/// Unparsable or out-of-range values are configuration errors.
pub fn bounded(name: &str, default: u64, min: u64, max: u64) -> Result<u64> {
    let value = match env::var(name) {
        Ok(v) => v.parse::<u64>().map_err(|_| invalid())?,
        Err(env::VarError::NotPresent) => default,
        Err(_) => return Err(invalid()),
    };
    if value < min || value > max {
        return Err(invalid());
    }
    Ok(value)
}

/// Global token bucket for the v3 endpoints: protects the database from
/// floods. Per-client limits need the client address, which only the trusted
/// TLS proxy knows; enforce those there.
pub struct RateLimiter {
    per_second: f64,
    burst: f64,
    state: std::sync::Mutex<(f64, Instant)>,
}

impl RateLimiter {
    /// Bucket refilled at `per_second`, holding at most `burst` tokens.
    pub fn new(per_second: u32, burst: u32) -> Self {
        Self {
            per_second: f64::from(per_second),
            burst: f64::from(burst),
            state: std::sync::Mutex::new((f64::from(burst), Instant::now())),
        }
    }

    /// Take one token now; false means the caller should answer 429.
    pub fn try_acquire(&self) -> bool {
        self.try_acquire_at(Instant::now())
    }

    /// Take one token at a given instant (monotonic; earlier instants never mint tokens).
    pub fn try_acquire_at(&self, now: Instant) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let (tokens, last) = *state;
        // Never move time backwards: a racing earlier instant must not mint tokens later.
        let now = now.max(last);
        let refill = now.saturating_duration_since(last).as_secs_f64() * self.per_second;
        let available = (tokens + refill).min(self.burst);
        if available >= 1.0 {
            *state = (available - 1.0, now);
            true
        } else {
            *state = (available, now);
            false
        }
    }
}

/// JSON 404 fallback.
pub async fn not_found() -> Response {
    response(StatusCode::NOT_FOUND, json!({"error":"not_found"}))
}

/// JSON 405 fallback.
pub async fn method_not_allowed() -> Response {
    response(
        StatusCode::METHOD_NOT_ALLOWED,
        json!({"error":"method_not_allowed"}),
    )
}

/// Resolves on SIGTERM (Unix) or Ctrl-C.
pub async fn shutdown_signal() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            },
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = interrupt => {},
        _ = terminate => {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn rate_limiter_allows_burst_then_refills() {
        let limiter = RateLimiter::new(10, 3);
        let t0 = Instant::now();
        assert!(limiter.try_acquire_at(t0));
        assert!(limiter.try_acquire_at(t0));
        assert!(limiter.try_acquire_at(t0));
        assert!(!limiter.try_acquire_at(t0));
        // 10 tokens/s: one token after 100 ms, never more than the burst.
        assert!(limiter.try_acquire_at(t0 + Duration::from_millis(110)));
        assert!(!limiter.try_acquire_at(t0 + Duration::from_millis(120)));
        let later = t0 + Duration::from_secs(60);
        for _ in 0..3 {
            assert!(limiter.try_acquire_at(later));
        }
        assert!(!limiter.try_acquire_at(later));
    }

    #[test]
    fn rate_limiter_tolerates_clock_reordering() {
        let limiter = RateLimiter::new(1, 1);
        let t0 = Instant::now() + Duration::from_secs(5);
        assert!(limiter.try_acquire_at(t0));
        // An earlier instant (threads racing) must not mint tokens.
        assert!(!limiter.try_acquire_at(t0 - Duration::from_secs(1)));
        assert!(!limiter.try_acquire_at(t0));
        assert!(limiter.try_acquire_at(t0 + Duration::from_millis(1001)));
    }
}
