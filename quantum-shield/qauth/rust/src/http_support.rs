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

/// Request metrics and structured access logging shared by the QAuth HTTP
/// services. Labels come from a fixed route list (bounded cardinality); no
/// query strings, headers or bodies are recorded, so no secret reaches logs
/// or metrics.
pub struct Observer {
    service: &'static str,
    routes: &'static [&'static str],
    counts: std::sync::Mutex<std::collections::BTreeMap<(String, u16), u64>>,
    latency: std::sync::Mutex<std::collections::BTreeMap<String, (u64, u64)>>,
    access_log: bool,
}

impl Observer {
    /// `routes` are the exact paths reported as labels; anything else is "other".
    pub fn new(service: &'static str, routes: &'static [&'static str]) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            service,
            routes,
            counts: std::sync::Mutex::new(Default::default()),
            latency: std::sync::Mutex::new(Default::default()),
            access_log: env::var("QAUTH_ACCESS_LOG").ok().as_deref() != Some("0"),
        })
    }

    fn label(&self, path: &str) -> &'static str {
        self.routes
            .iter()
            .copied()
            .find(|r| *r == path)
            .unwrap_or("other")
    }

    fn record(&self, route: &str, status: u16, micros: u64) {
        if let Ok(mut c) = self.counts.lock() {
            *c.entry((route.to_owned(), status)).or_default() += 1;
        }
        if let Ok(mut l) = self.latency.lock() {
            let e = l.entry(route.to_owned()).or_default();
            e.0 += 1;
            e.1 = e.1.saturating_add(micros);
        }
    }

    /// Prometheus text exposition, plus caller-supplied gauges
    /// `(name, help, value)`.
    pub fn render(&self, gauges: &[(&str, &str, f64)]) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        let svc = self.service;
        out.push_str("# HELP qauth_http_requests_total HTTP requests by route and status.\n");
        out.push_str("# TYPE qauth_http_requests_total counter\n");
        if let Ok(c) = self.counts.lock() {
            for ((route, status), n) in c.iter() {
                let _ = writeln!(
                    out,
                    "qauth_http_requests_total{{service=\"{svc}\",route=\"{route}\",status=\"{status}\"}} {n}"
                );
            }
        }
        out.push_str("# HELP qauth_http_request_seconds Request latency by route.\n");
        out.push_str("# TYPE qauth_http_request_seconds summary\n");
        if let Ok(l) = self.latency.lock() {
            for (route, (n, micros)) in l.iter() {
                let _ = writeln!(
                    out,
                    "qauth_http_request_seconds_sum{{service=\"{svc}\",route=\"{route}\"}} {:.6}",
                    *micros as f64 / 1e6
                );
                let _ = writeln!(
                    out,
                    "qauth_http_request_seconds_count{{service=\"{svc}\",route=\"{route}\"}} {n}"
                );
            }
        }
        for (name, help, value) in gauges {
            let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} gauge");
            let _ = writeln!(out, "{name}{{service=\"{svc}\"}} {value}");
        }
        out
    }
}

/// Middleware: request ID header, metrics and one JSON access-log line per
/// request (timestamp, request ID, method, route label, status, latency).
pub async fn observe(
    axum::extract::State(observer): axum::extract::State<std::sync::Arc<Observer>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let started = Instant::now();
    let method = request.method().as_str().to_owned();
    let route = observer.label(request.uri().path());
    let request_id = hex::encode(rand::random::<[u8; 12]>());
    let mut response = next.run(request).await;
    let status = response.status().as_u16();
    let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    observer.record(route, status, micros);
    if let Ok(v) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert("x-request-id", v);
    }
    if observer.access_log {
        eprintln!(
            "{}",
            json!({
                "ts": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                "service": observer.service,
                "request_id": request_id,
                "method": method,
                "route": route,
                "status": status,
                "latency_ms": micros as f64 / 1000.0,
            })
        );
    }
    response
}

/// Serve `/metrics` on a separate loopback listener (`QAUTH_METRICS_BIND`),
/// never on the public listener. `gauges` is evaluated per scrape.
pub async fn serve_metrics<F>(observer: std::sync::Arc<Observer>, gauges: F) -> Result<()>
where
    F: Fn() -> Vec<(&'static str, &'static str, f64)> + Send + Sync + 'static,
{
    let Ok(bind) = env::var("QAUTH_METRICS_BIND") else {
        return Ok(());
    };
    let addr: std::net::SocketAddr = bind.parse().map_err(|_| invalid())?;
    if !addr.ip().is_loopback() {
        return Err(QAuthError::InvalidInput(
            "QAUTH_METRICS_BIND must be loopback".into(),
        ));
    }
    let gauges = std::sync::Arc::new(gauges);
    let app = axum::Router::new().route(
        "/metrics",
        axum::routing::get(move || {
            let observer = observer.clone();
            let gauges = gauges.clone();
            async move {
                let body = observer.render(&gauges());
                let mut r = (
                    StatusCode::OK,
                    [("content-type", "text/plain; version=0.0.4")],
                    body,
                )
                    .into_response();
                apply_security_headers(&mut r);
                r
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|_| QAuthError::InvalidInput("metrics listener unavailable".into()))?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn observer_labels_and_renders_without_unbounded_labels() {
        let o = Observer::new("test", &["/a", "/b"]);
        o.record(o.label("/a"), 200, 1500);
        o.record(o.label("/a"), 200, 500);
        o.record(o.label("/secret?token=x"), 404, 10);
        let text = o.render(&[("qauth_test_gauge", "A gauge.", 3.0)]);
        assert!(text.contains(r#"route="/a",status="200"} 2"#));
        assert!(text.contains(r#"route="other",status="404"} 1"#));
        assert!(!text.contains("secret"));
        assert!(
            text.contains(r#"qauth_http_request_seconds_sum{service="test",route="/a"} 0.002000"#)
        );
        assert!(text.contains(r#"qauth_test_gauge{service="test"} 3"#));
    }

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
