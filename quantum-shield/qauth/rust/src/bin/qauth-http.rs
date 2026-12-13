//! Experimental loopback HTTP service, behind a trusted TLS reverse proxy.
//! No built-in login, no public registration, no demo identity bypass.
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use qauth::authorization::{AuthorizationService, CodeExchange, IssuedAccessToken, SessionRequest};
use qauth::crypto::{EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys, MLDSA_PUBLIC_KEY_SIZE};
use qauth::error::{QAuthError, Result};
use qauth::policy::{EvaluationContext, PolicyEngine};
use qauth::postgres_state::{ConnectionPool, PostgresSecurityState};
use qauth::request::{RequestInput, RequestValidator, TrustedBindings};
use qauth::token::QTokenValidator;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    env, fs,
    net::SocketAddr,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use url::Url;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicKeys {
    ed25519: String,
    mldsa65: String,
}

fn invalid() -> QAuthError {
    QAuthError::InvalidProof
}

fn decode_exact(s: &str, n: usize) -> Result<Zeroizing<Vec<u8>>> {
    if s.len() != (n * 4).div_ceil(3) {
        return Err(invalid());
    }
    let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(s).map_err(|_| invalid())?);
    if bytes.len() != n || URL_SAFE_NO_PAD.encode(&*bytes) != s {
        return Err(invalid());
    }
    Ok(bytes)
}

fn public_keys(keys: &PublicKeys) -> Result<IssuerVerifyingKeys> {
    let ed = decode_exact(&keys.ed25519, 32)?;
    let pq = decode_exact(&keys.mldsa65, MLDSA_PUBLIC_KEY_SIZE)?;
    IssuerVerifyingKeys::from_bytes(ed.as_slice().try_into().map_err(|_| invalid())?, &pq)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SigningFile {
    ed25519: String,
    mldsa65: String,
    ed25519_secret: String,
    mldsa65_secret: String,
}

impl Drop for SigningFile {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.ed25519_secret.zeroize();
        self.mldsa65_secret.zeroize();
    }
}

fn read_private(path: &str, max: u64) -> Result<Zeroizing<Vec<u8>>> {
    let mut file = fs::File::open(Path::new(path)).map_err(|_| invalid())?;
    let meta = file.metadata().map_err(|_| invalid())?;
    if !meta.is_file() || meta.len() > max {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(invalid());
        }
    }
    use std::io::Read;
    let mut out = Zeroizing::new(Vec::new());
    (&mut file)
        .take(max + 1)
        .read_to_end(&mut out)
        .map_err(|_| invalid())?;
    if out.len() as u64 > max {
        return Err(invalid());
    }
    Ok(out)
}

fn load_signing(path: &str) -> Result<IssuerSigningKeys> {
    let file = read_private(path, 32_768)?;
    let keys: SigningFile = serde_json::from_slice(&file).map_err(|_| invalid())?;
    let ed = decode_exact(&keys.ed25519, 32)?;
    let pq = decode_exact(&keys.mldsa65, MLDSA_PUBLIC_KEY_SIZE)?;
    let ed_secret = decode_exact(&keys.ed25519_secret, 32)?;
    let pq_secret = decode_exact(&keys.mldsa65_secret, qauth::crypto::MLDSA_SECRET_KEY_SIZE)?;
    IssuerSigningKeys::from_bytes(&ed, &ed_secret, &pq, &pq_secret)
}

fn setting(name: &str) -> Result<String> {
    env::var(name).map_err(|_| invalid())
}
fn https_endpoint(s: &str, path: &str) -> Result<()> {
    let u = Url::parse(s).map_err(|_| invalid())?;
    if u.scheme() != "https"
        || u.host_str().is_none()
        || u.path() != path
        || u.query().is_some()
        || u.fragment().is_some()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.as_str() != s
    {
        return Err(invalid());
    }
    Ok(())
}

struct Service {
    tenant: String,
    issuer: String,
    token_endpoint: String,
    resource_endpoint: String,
    audience: String,
    adapter: String,
    issuer_keys: IssuerSigningKeys,
    encryption: EncryptionKey,
    adapter_keys: IssuerVerifyingKeys,
    issuer_pool: ConnectionPool,
    resource_pool: ConnectionPool,
    policy: PolicyEngine,
    slots: Arc<Semaphore>,
    limiter: RateLimiter,
    deadline: Duration,
}

/// Global token bucket for the v3 endpoints: protects the database from
/// floods. Per-client limits need the client address, which only the trusted
/// TLS proxy knows; enforce those there.
struct RateLimiter {
    per_second: f64,
    burst: f64,
    state: std::sync::Mutex<(f64, Instant)>,
}

impl RateLimiter {
    fn new(per_second: u32, burst: u32) -> Self {
        Self {
            per_second: f64::from(per_second),
            burst: f64::from(burst),
            state: std::sync::Mutex::new((f64::from(burst), Instant::now())),
        }
    }

    fn try_acquire(&self) -> bool {
        self.try_acquire_at(Instant::now())
    }

    fn try_acquire_at(&self, now: Instant) -> bool {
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

fn bounded(name: &str, default: u64, min: u64, max: u64) -> Result<u64> {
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

/// Return a connection to its pool unless the operation failed at the
/// database layer (then the connection state is unknown and it is dropped).
fn reusable<T>(result: &Result<T>) -> bool {
    !matches!(result, Err(QAuthError::RevocationError(_)))
}

impl Service {
    fn load() -> Result<Self> {
        let issuer = setting("QAUTH_ISSUER")?;
        let token_endpoint = setting("QAUTH_TOKEN_ENDPOINT")?;
        let resource_endpoint = setting("QAUTH_RESOURCE_ENDPOINT")?;
        https_endpoint(&issuer, "/")?;
        https_endpoint(&token_endpoint, "/v3/token")?;
        https_endpoint(&resource_endpoint, "/v3/resource")?;
        let issuer_url = Url::parse(&issuer).map_err(|_| invalid())?;
        if Url::parse(&token_endpoint).map_err(|_| invalid())?.origin() != issuer_url.origin() {
            return Err(invalid());
        }
        let tenant = setting("QAUTH_TENANT")?;
        let audience = setting("QAUTH_AUDIENCE")?;
        let adapter = setting("QAUTH_IDENTITY_ADAPTER")?;
        if tenant.is_empty()
            || tenant.len() > 128
            || audience.is_empty()
            || audience.len() > 512
            || adapter.is_empty()
            || adapter.len() > 128
        {
            return Err(invalid());
        }
        let issuer_keys = load_signing(&setting("QAUTH_SIGNING_KEY_FILE")?)?;
        let enc = read_private(&setting("QAUTH_ENCRYPTION_KEY_FILE")?, 128)?;
        let raw = std::str::from_utf8(&enc).map_err(|_| invalid())?.trim();
        let encryption_bytes = decode_exact(raw, 32)?;
        let encryption = EncryptionKey::from_bytes(
            encryption_bytes
                .as_slice()
                .try_into()
                .map_err(|_| invalid())?,
        );
        let adapter_file =
            fs::read(&setting("QAUTH_ADAPTER_PUBLIC_KEY_FILE")?).map_err(|_| invalid())?;
        if adapter_file.len() > 8192 {
            return Err(invalid());
        }
        let adapter_keys =
            public_keys(&serde_json::from_slice(&adapter_file).map_err(|_| invalid())?)?;
        if adapter_keys.key_id() == issuer_keys.key_id() {
            return Err(invalid());
        }
        let policy_text =
            fs::read_to_string(setting("QAUTH_POLICY_FILE")?).map_err(|_| invalid())?;
        if policy_text.len() > 262_144 {
            return Err(invalid());
        }
        let mut policy = PolicyEngine::new();
        policy.load_policy_json(&policy_text)?;
        let issuance_db = Zeroizing::new(setting("QAUTH_ISSUANCE_DATABASE_URL")?);
        let resource_db = Zeroizing::new(setting("QAUTH_RESOURCE_DATABASE_URL")?);
        let dev_no_tls = env::var("QAUTH_DEV_DB_NO_TLS").ok().as_deref() == Some("1");
        let workers = bounded("QAUTH_MAX_BLOCKING", 16, 1, 256)? as usize;
        let rps = bounded("QAUTH_RATE_LIMIT_RPS", 200, 1, 100_000)? as u32;
        let burst = bounded("QAUTH_RATE_LIMIT_BURST", 400, 1, 1_000_000)? as u32;
        let deadline =
            Duration::from_millis(bounded("QAUTH_REQUEST_DEADLINE_MS", 15_000, 1_000, 60_000)?);
        let idle_age = Duration::from_secs(bounded("QAUTH_DB_IDLE_SECONDS", 60, 1, 3600)?);
        Ok(Self {
            tenant,
            issuer,
            token_endpoint,
            resource_endpoint,
            audience,
            adapter,
            issuer_keys,
            encryption,
            adapter_keys,
            issuer_pool: ConnectionPool::new(issuance_db, dev_no_tls, workers, idle_age),
            resource_pool: ConnectionPool::new(resource_db, dev_no_tls, workers, idle_age),
            policy,
            slots: Arc::new(Semaphore::new(workers)),
            limiter: RateLimiter::new(rps, burst),
            deadline,
        })
    }

    /// Run issuer-side work on a pooled issuance connection.
    fn with_issuer<T>(
        &self,
        work: impl FnOnce(&AuthorizationService<'_>) -> Result<T>,
    ) -> Result<T> {
        let auth = AuthorizationService::new(
            &self.tenant,
            &self.issuer,
            &self.token_endpoint,
            &self.issuer_keys,
            &self.encryption,
            self.issuer_pool.get()?,
        )?;
        let result = work(&auth);
        if reusable(&result) {
            if let Ok(client) = auth.into_client() {
                self.issuer_pool.put(client);
            }
        }
        result
    }

    /// Run resource-side checks on a pooled resource connection.
    fn with_resource<T>(
        &self,
        work: impl FnOnce(&PostgresSecurityState) -> Result<T>,
    ) -> Result<T> {
        let state = PostgresSecurityState::new(self.resource_pool.get()?);
        let result = work(&state);
        if reusable(&result) {
            if let Ok(client) = state.into_client() {
                self.resource_pool.put(client);
            }
        }
        result
    }
}

fn response(status: StatusCode, value: Value) -> Response {
    let mut r = (status, Json(value)).into_response();
    r.headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    r.headers_mut()
        .insert("pragma", HeaderValue::from_static("no-cache"));
    r.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    r.headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    r.headers_mut()
        .insert("x-frame-options", HeaderValue::from_static("DENY"));
    r.headers_mut().insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    );
    r
}

fn error(e: QAuthError) -> Response {
    match e {
        QAuthError::RevocationError(_) => response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"temporarily_unavailable"}),
        ),
        QAuthError::PolicyError(_) => {
            response(StatusCode::FORBIDDEN, json!({"error":"access_denied"}))
        },
        _ => response(StatusCode::UNAUTHORIZED, json!({"error":"invalid_request"})),
    }
}

async fn blocking<F>(state: Arc<Service>, work: F) -> Response
where
    F: FnOnce(&Service) -> Result<Value> + Send + 'static,
{
    if !state.limiter.try_acquire() {
        let mut r = response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error":"temporarily_unavailable"}),
        );
        r.headers_mut()
            .insert("retry-after", HeaderValue::from_static("1"));
        return r;
    }
    run_blocking(state, work).await
}

/// Bounded worker slot + deadline. The permit moves into the worker, so a
/// job that outlives the deadline still counts against concurrency until it
/// ends (its database statements are bounded by statement_timeout).
async fn run_blocking<F>(state: Arc<Service>, work: F) -> Response
where
    F: FnOnce(&Service) -> Result<Value> + Send + 'static,
{
    let permit = match state.slots.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return response(StatusCode::SERVICE_UNAVAILABLE, json!({"error":"busy"})),
    };
    let deadline = state.deadline;
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work(&state)
    });
    match tokio::time::timeout(deadline, job).await {
        Ok(Ok(Ok(v))) => response(StatusCode::OK, v),
        Ok(Ok(Err(e))) => error(e),
        Ok(Err(_)) | Err(_) => response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"temporarily_unavailable"}),
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssertionRequest {
    assertion: String,
}

async fn code(
    State(state): State<Arc<Service>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !json_endpoint(&uri, &headers, "/v3/authorization-code") {
        return response(StatusCode::BAD_REQUEST, json!({"error":"invalid_request"}));
    }
    blocking(state, move |s| {
        let request: AssertionRequest = serde_json::from_slice(&body).map_err(|_| invalid())?;
        let code = s.with_issuer(|auth| {
            auth.issue_code_from_assertion(&request.assertion, &s.adapter, &s.adapter_keys)
        })?;
        Ok(json!({"code":code.as_str(),"expires_in":60}))
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "grant_type", deny_unknown_fields)]
enum TokenRequest {
    #[serde(rename = "authorization_code")]
    Code {
        code: String,
        verifier: String,
        application_id: String,
        redirect_uri: String,
        client: PublicKeys,
        proof: String,
    },
    #[serde(rename = "refresh_token")]
    Refresh {
        refresh_token: String,
        application_id: String,
        client: PublicKeys,
        proof: String,
    },
    #[serde(rename = "logout")]
    Logout {
        refresh_token: String,
        application_id: String,
        client: PublicKeys,
        proof: String,
    },
}

fn issued_json(v: IssuedAccessToken) -> Value {
    json!({"access_token":v.access_token.as_str(),"refresh_token":v.refresh_token.as_str(),
        "token_type":"QAuth","expires_in":v.expires_in})
}
async fn token(
    State(state): State<Arc<Service>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !json_endpoint(&uri, &headers, "/v3/token") {
        return response(StatusCode::BAD_REQUEST, json!({"error":"invalid_request"}));
    }
    blocking(state, move |s| {
        let input: TokenRequest = serde_json::from_slice(&body).map_err(|_| invalid())?;
        s.with_issuer(|auth| match input {
            TokenRequest::Code {
                code,
                verifier,
                application_id,
                redirect_uri,
                client,
                proof,
            } => {
                let request = CodeExchange {
                    code: &code,
                    verifier: &verifier,
                    application_id: &application_id,
                    redirect_uri: &redirect_uri,
                };
                Ok(issued_json(auth.exchange(
                    &request,
                    &public_keys(&client)?,
                    &proof,
                )?))
            },
            TokenRequest::Refresh {
                refresh_token,
                application_id,
                client,
                proof,
            } => {
                let request = SessionRequest {
                    refresh_token: &refresh_token,
                    application_id: &application_id,
                };
                Ok(issued_json(auth.refresh(
                    &request,
                    &public_keys(&client)?,
                    &proof,
                )?))
            },
            TokenRequest::Logout {
                refresh_token,
                application_id,
                client,
                proof,
            } => {
                let request = SessionRequest {
                    refresh_token: &refresh_token,
                    application_id: &application_id,
                };
                auth.logout(&request, &public_keys(&client)?, &proof)?;
                Ok(json!({"revoked":true}))
            },
        })
    })
    .await
}
fn json_endpoint(uri: &Uri, headers: &HeaderMap, path: &str) -> bool {
    uri.path_and_query().map(|v| v.as_str()) == Some(path)
        && header(headers, "content-type", 128)
            .map(|v| v.eq_ignore_ascii_case("application/json"))
            .unwrap_or(false)
}
fn header<'a>(headers: &'a HeaderMap, name: &str, max: usize) -> Result<&'a str> {
    let mut values = headers.get_all(name).iter();
    let v = values
        .next()
        .ok_or_else(invalid)?
        .to_str()
        .map_err(|_| invalid())?;
    if values.next().is_some() || v.len() > max || v.is_empty() {
        return Err(invalid());
    }
    Ok(v)
}

async fn resource(
    State(state): State<Arc<Service>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if method != Method::GET
        || uri.path_and_query().map(|v| v.as_str()) != Some("/v3/resource")
        || !body.is_empty()
    {
        return response(StatusCode::BAD_REQUEST, json!({"error":"invalid_request"}));
    }
    blocking(state, move |s| {
        let token = header(&headers, "authorization", 96_000)?
            .strip_prefix("QAuth ")
            .ok_or_else(invalid)?;
        let proof = header(&headers, "x-qauth-proof", 8192)?;
        let client = public_keys(&PublicKeys {
            ed25519: header(&headers, "x-qauth-ed25519", 43)?.to_owned(),
            mldsa65: header(&headers, "x-qauth-mldsa65", 4096)?.to_owned(),
        })?;
        let issuer = IssuerVerifyingKeys::from_bytes(
            &s.issuer_keys.ed25519.public_key_bytes(),
            &s.issuer_keys.mldsa.public_key_bytes(),
        )?;
        let validator = QTokenValidator::new(
            issuer,
            EncryptionKey::from_bytes(s.encryption.to_bytes()),
            s.issuer.clone(),
            s.audience.clone(),
        );
        s.with_resource(|state| {
            let gate = RequestValidator::new(&validator, &s.policy, state, &s.tenant)?;
            // Fixed server-owned route/action. Never accept a caller-selected policy context.
            let mut context = EvaluationContext::default();
            context.resource.path = "demo/resource".into();
            context.request.action = "read".into();
            let request = RequestInput {
                method: "GET",
                target: &s.resource_endpoint,
                body: None,
            };
            gate.authorize(
                token,
                proof,
                &client,
                &request,
                TrustedBindings::default(),
                context,
            )
            .map(|_| ())
        })?;
        Ok(json!({"authorized":true}))
    })
    .await
}

async fn metadata(State(s): State<Arc<Service>>) -> Response {
    response(
        StatusCode::OK,
        json!({"profile":"qauth-v3-experimental","issuer":s.issuer,
        "token_endpoint":s.token_endpoint,"resource_endpoint":s.resource_endpoint,
        "key_id":hex::encode(s.issuer_keys.key_id()),
        "ed25519":URL_SAFE_NO_PAD.encode(s.issuer_keys.ed25519.public_key_bytes()),
        "mldsa65":URL_SAFE_NO_PAD.encode(s.issuer_keys.mldsa.public_key_bytes())}),
    )
}
async fn health() -> Response {
    response(StatusCode::OK, json!({"status":"live"}))
}

/// Readiness: both runtime roles can reach the authoritative writer and the
/// schema includes every migration this build relies on (0001-0007).
/// Not rate limited, but uses a bounded worker slot.
async fn ready(State(state): State<Arc<Service>>) -> Response {
    const SCHEMA: &str = "SELECT to_regclass('qauth_security.audit_events') IS NOT NULL
        AND to_regclass('qauth_security.retention_state') IS NOT NULL
        AND to_regclass('qauth_security.identity_assertion_replays') IS NOT NULL
        AND to_regclass('qauth_security.refresh_secrets') IS NOT NULL";
    let unavailable = || QAuthError::RevocationError("not ready".into());
    run_blocking(state, move |s| {
        let check = |client: &mut postgres::Client| -> Result<()> {
            let ok: bool = client
                .query_one(SCHEMA, &[])
                .and_then(|row| row.try_get(0))
                .map_err(|_| unavailable())?;
            if ok {
                Ok(())
            } else {
                Err(unavailable())
            }
        };
        for pool in [&s.issuer_pool, &s.resource_pool] {
            let mut client = pool.get()?;
            check(&mut client)?;
            pool.put(client);
        }
        Ok(json!({"status":"ready"}))
    })
    .await
}

async fn not_found() -> Response {
    response(StatusCode::NOT_FOUND, json!({"error":"not_found"}))
}

async fn method_not_allowed() -> Response {
    response(
        StatusCode::METHOD_NOT_ALLOWED,
        json!({"error":"method_not_allowed"}),
    )
}

async fn shutdown_signal() {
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

#[tokio::main]
async fn main() {
    let state = match Service::load() {
        Ok(s) => Arc::new(s),
        Err(_) => {
            eprintln!("QAuth configuration invalid; refusing to start");
            std::process::exit(1)
        },
    };
    let addr: SocketAddr = env::var("QAUTH_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8765".into())
        .parse()
        .unwrap_or_else(|_| {
            eprintln!("Invalid bind address");
            std::process::exit(1)
        });
    if !addr.ip().is_loopback() {
        eprintln!("QAuth HTTP must bind loopback behind TLS");
        std::process::exit(1);
    }
    // Keep one handle so the final drop (pooled synchronous clients) happens
    // on a blocking thread after shutdown, not inside the async runtime.
    let owned = state.clone();
    let app = Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route("/.well-known/qauth-configuration", get(metadata))
        .route("/v3/authorization-code", post(code))
        .route("/v3/token", post(token))
        .route("/v3/resource", get(resource))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(65_536))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|_| {
            eprintln!("QAuth listener unavailable");
            std::process::exit(1)
        });
    // Stop accepting on SIGTERM/Ctrl-C and let in-flight requests finish.
    if axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .is_err()
    {
        eprintln!("QAuth service terminated");
        std::process::exit(1);
    }
    let _ = tokio::task::spawn_blocking(move || drop(owned)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn only_database_failures_discard_connections() {
        assert!(reusable::<()>(&Ok(())));
        assert!(reusable::<()>(&Err(QAuthError::InvalidProof)));
        assert!(reusable::<()>(&Err(QAuthError::PolicyError("deny".into()))));
        assert!(!reusable::<()>(&Err(QAuthError::RevocationError(
            "db".into()
        ))));
    }
}
