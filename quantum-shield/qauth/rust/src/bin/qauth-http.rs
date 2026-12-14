//! Experimental loopback HTTP service, behind a trusted TLS reverse proxy.
//! No built-in login, no public registration, no demo identity bypass.
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::Response,
    routing::{get, post},
    Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use qauth::authorization::{AuthorizationService, CodeExchange, IssuedAccessToken, SessionRequest};
use qauth::crypto::{EncryptionKey, IssuerVerifyingKeys};
use qauth::error::{QAuthError, Result};
use qauth::http_support::{
    bounded, method_not_allowed, not_found, response, shutdown_signal, RateLimiter,
};
use qauth::keyfile::{
    decode_exact, load_public_keys, load_signing_keys, parse_public_keys, read_private,
};
use qauth::keystore::{KeySet, KeyWindow, Keyring, SoftwareKek};
use qauth::policy::{EvaluationContext, Policy, PolicyEngine};
use qauth::policy_store::{load_active_policies, PolicyStore};
use qauth::postgres_state::{ConnectionPool, PostgresSecurityState};
use qauth::request::{
    decode_reference, ClientKeyCache, RequestInput, RequestValidator, TokenPresentation,
    TokenVerificationCache, TrustedBindings,
};
use qauth::token::QToken;
use qauth::token::QTokenValidator;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    env, fs,
    net::SocketAddr,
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

fn public_keys(keys: &PublicKeys) -> Result<IssuerVerifyingKeys> {
    parse_public_keys(&keys.ed25519, &keys.mldsa65)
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

/// Where resource policies come from.
enum PolicySource {
    /// One validated policy file, fixed at startup.
    File(PolicyEngine),
    /// Active versions from the database (migration 0009), refreshed.
    Database(PolicyStore),
}

/// Issuer key material: one keyring for both configurations. Legacy single
/// key files form a one-set ring without expiry; a sealed keystore directory
/// is reloaded periodically so rotations and retirements take effect without
/// a restart.
struct Keys {
    ring: std::sync::RwLock<Arc<Keyring>>,
    store: Option<(String, SoftwareKek)>,
    reload: Duration,
    last_reload: std::sync::Mutex<Instant>,
}

impl Keys {
    fn ring(&self) -> Result<Arc<Keyring>> {
        self.ring
            .read()
            .map(|r| r.clone())
            .map_err(|_| QAuthError::RevocationError("keyring unavailable".into()))
    }

    /// Reload a keystore directory; keeps the current ring on failure.
    fn reload(&self) -> bool {
        let Some((dir, kek)) = &self.store else {
            return true;
        };
        match Keyring::load_dir(dir, kek) {
            Ok(ring) => {
                if let Ok(mut r) = self.ring.write() {
                    *r = Arc::new(ring);
                }
                if let Ok(mut t) = self.last_reload.lock() {
                    *t = Instant::now();
                }
                true
            },
            Err(_) => {
                eprintln!("QAuth keystore reload failed; keeping the previous keyring");
                false
            },
        }
    }

    /// Ready only while keystore reloads keep succeeding.
    fn healthy(&self) -> bool {
        self.store.is_none()
            || self
                .last_reload
                .lock()
                .map(|t| t.elapsed() <= self.reload * 3)
                .unwrap_or(false)
    }
}

struct Service {
    tenant: String,
    issuer: String,
    token_endpoint: String,
    resource_endpoint: String,
    audience: String,
    adapter: String,
    keys: Keys,
    adapter_keys: IssuerVerifyingKeys,
    issuer_pool: ConnectionPool,
    resource_pool: ConnectionPool,
    policy: PolicySource,
    slots: Arc<Semaphore>,
    limiter: RateLimiter,
    deadline: Duration,
    /// Experimental compact presentation (None: full presentation only).
    compact: Option<Compact>,
    /// Synthetic payments demonstration route (None: route disabled).
    payments_endpoint: Option<String>,
}

/// Verification caches behind the experimental compact presentation.
struct Compact {
    tokens: TokenVerificationCache,
    clients: ClientKeyCache,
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
        let keys = match (
            env::var("QAUTH_KEYSTORE_DIR").ok(),
            env::var("QAUTH_KEYSTORE_KEK_FILE").ok(),
        ) {
            (Some(dir), Some(kek)) => {
                let kek = SoftwareKek::from_file(&kek)?;
                let ring = Keyring::load_dir(&dir, &kek)?;
                Keys {
                    ring: std::sync::RwLock::new(Arc::new(ring)),
                    store: Some((dir, kek)),
                    reload: Duration::from_secs(bounded(
                        "QAUTH_KEYSTORE_RELOAD_SECONDS",
                        30,
                        1,
                        3600,
                    )?),
                    last_reload: std::sync::Mutex::new(Instant::now()),
                }
            },
            (None, None) => {
                let signing = load_signing_keys(&setting("QAUTH_SIGNING_KEY_FILE")?)?;
                let enc = read_private(&setting("QAUTH_ENCRYPTION_KEY_FILE")?, 128)?;
                let raw = std::str::from_utf8(&enc).map_err(|_| invalid())?.trim();
                let bytes = decode_exact(raw, 32)?;
                let encryption =
                    EncryptionKey::from_bytes(bytes.as_slice().try_into().map_err(|_| invalid())?);
                let window = KeyWindow {
                    key_id: hex::encode(signing.key_id()),
                    created_at: 0,
                    not_before: 0,
                    sign_until: i64::MAX / 2,
                    verify_until: i64::MAX / 2 + 3600,
                };
                Keys {
                    ring: std::sync::RwLock::new(Arc::new(Keyring::new(vec![KeySet {
                        window,
                        signing,
                        encryption,
                    }])?)),
                    store: None,
                    reload: Duration::from_secs(3600),
                    last_reload: std::sync::Mutex::new(Instant::now()),
                }
            },
            _ => return Err(invalid()),
        };
        let adapter_keys = load_public_keys(&setting("QAUTH_ADAPTER_PUBLIC_KEY_FILE")?)?;
        let now = chrono::Utc::now().timestamp();
        if keys
            .ring()?
            .published(now)
            .iter()
            .any(|k| k.signing.key_id() == adapter_keys.key_id())
        {
            return Err(invalid());
        }
        let policy = match env::var("QAUTH_POLICY_SOURCE").ok().as_deref() {
            None | Some("file") => {
                let text =
                    fs::read_to_string(setting("QAUTH_POLICY_FILE")?).map_err(|_| invalid())?;
                if text.len() > qauth::policy::MAX_POLICY_BYTES {
                    return Err(invalid());
                }
                let id: Policy = serde_json::from_str(&text).map_err(|_| invalid())?;
                // Same static validation as published versions.
                let validated = Policy::parse_validated(&text, &id.id, &issuer)?;
                let mut engine = PolicyEngine::new();
                engine.load_policy(validated);
                PolicySource::File(engine)
            },
            Some("database") => {
                let refresh = bounded("QAUTH_POLICY_REFRESH_SECONDS", 5, 1, 60)?;
                let stale = bounded("QAUTH_POLICY_MAX_STALE_SECONDS", 30, refresh, 600)?;
                PolicySource::Database(PolicyStore::new(
                    &issuer,
                    Duration::from_secs(refresh),
                    Duration::from_secs(stale),
                )?)
            },
            Some(_) => return Err(invalid()),
        };
        let issuance_db = Zeroizing::new(setting("QAUTH_ISSUANCE_DATABASE_URL")?);
        let resource_db = Zeroizing::new(setting("QAUTH_RESOURCE_DATABASE_URL")?);
        let dev_no_tls = env::var("QAUTH_DEV_DB_NO_TLS").ok().as_deref() == Some("1");
        let workers = bounded("QAUTH_MAX_BLOCKING", 16, 1, 256)? as usize;
        let rps = bounded("QAUTH_RATE_LIMIT_RPS", 200, 1, 100_000)? as u32;
        let burst = bounded("QAUTH_RATE_LIMIT_BURST", 400, 1, 1_000_000)? as u32;
        let deadline =
            Duration::from_millis(bounded("QAUTH_REQUEST_DEADLINE_MS", 15_000, 1_000, 60_000)?);
        let idle_age = Duration::from_secs(bounded("QAUTH_DB_IDLE_SECONDS", 60, 1, 3600)?);
        let compact = match env::var("QAUTH_EXPERIMENTAL_COMPACT").ok().as_deref() {
            None | Some("0") => None,
            Some("1") => {
                let capacity = bounded("QAUTH_COMPACT_CACHE_ENTRIES", 4096, 16, 1_000_000)?;
                Some(Compact {
                    tokens: TokenVerificationCache::new(capacity as usize),
                    clients: ClientKeyCache::new(capacity as usize),
                })
            },
            Some(_) => return Err(invalid()),
        };
        // Synthetic demonstration only: same origin as the resource endpoint.
        let payments_endpoint = match env::var("QAUTH_DEMO_PAYMENTS").ok().as_deref() {
            None | Some("0") => None,
            Some("1") => Some(format!(
                "{}/v3/demo/payments",
                resource_endpoint
                    .strip_suffix("/v3/resource")
                    .ok_or_else(invalid)?
            )),
            Some(_) => return Err(invalid()),
        };
        Ok(Self {
            tenant,
            issuer,
            token_endpoint,
            resource_endpoint,
            audience,
            adapter,
            keys,
            adapter_keys,
            issuer_pool: ConnectionPool::new(issuance_db, dev_no_tls, workers, idle_age),
            resource_pool: ConnectionPool::new(resource_db, dev_no_tls, workers, idle_age),
            policy,
            slots: Arc::new(Semaphore::new(workers)),
            limiter: RateLimiter::new(rps, burst),
            deadline,
            compact,
            payments_endpoint,
        })
    }

    /// Run issuer-side work on a pooled issuance connection.
    fn with_issuer<T>(
        &self,
        work: impl FnOnce(&AuthorizationService<'_>) -> Result<T>,
    ) -> Result<T> {
        // The newest key set inside its signing window; none => fail closed.
        let ring = self.keys.ring()?;
        let set = ring.signing(chrono::Utc::now().timestamp())?;
        let auth = AuthorizationService::new(
            &self.tenant,
            &self.issuer,
            &self.token_endpoint,
            &set.signing,
            &set.encryption,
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

fn error(e: QAuthError) -> Response {
    match e {
        QAuthError::RevocationError(_) => response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"temporarily_unavailable"}),
        ),
        QAuthError::PolicyError(_) => {
            response(StatusCode::FORBIDDEN, json!({"error":"access_denied"}))
        },
        // Compact presentation miss: resend the full value; nothing accepted.
        QAuthError::PresentationRequired("token") => {
            response(StatusCode::UNAUTHORIZED, json!({"error":"token_required"}))
        },
        QAuthError::PresentationRequired("client_key") => response(
            StatusCode::UNAUTHORIZED,
            json!({"error":"client_key_required"}),
        ),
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

enum Presented<'a> {
    Full(&'a str),
    Reference([u8; 32]),
}

/// The complete resource gate shared by every protected route: token (full
/// or by reference), client keys (headers or cached by key ID), issuer key
/// window, active policy, request proof over method/target/body, and the
/// atomic replay + revocation transaction. The route fixes target, resource
/// and action; nothing policy-relevant comes from the caller.
fn authorize_http(
    s: &Service,
    headers: &HeaderMap,
    request: &RequestInput<'_>,
    resource: &str,
    action: &str,
) -> Result<()> {
    let authorization = header(headers, "authorization", 96_000)?;
    let compact = s.compact.as_ref();
    let (presentation, named) = if let Some(token) = authorization.strip_prefix("QAuth ") {
        (Presented::Full(token), QToken::decode(token)?.header.key_id)
    } else if let Some(reference) = authorization.strip_prefix("QAuth-Ref ") {
        let compact = compact.ok_or_else(invalid)?;
        let reference = decode_reference(reference)?;
        let named = compact
            .tokens
            .issuer_key_id(&reference)
            .ok_or(QAuthError::PresentationRequired("token"))?;
        (Presented::Reference(reference), named)
    } else {
        return Err(invalid());
    };
    let client = if headers.contains_key("x-qauth-ed25519") {
        public_keys(&PublicKeys {
            ed25519: header(headers, "x-qauth-ed25519", 43)?.to_owned(),
            mldsa65: header(headers, "x-qauth-mldsa65", 4096)?.to_owned(),
        })?
    } else {
        let id = decode_reference(header(headers, "x-qauth-client-key-id", 43)?)?;
        compact
            .ok_or_else(invalid)?
            .clients
            .get(&id)
            .ok_or(QAuthError::PresentationRequired("client_key"))?
    };
    // The key set named by the token (or by the cached verification) must
    // still be inside its verification window: retirement and compromise
    // apply to cached verifications immediately.
    let ring = s.keys.ring()?;
    let set = ring
        .verifying(&named, chrono::Utc::now().timestamp())
        .ok_or_else(invalid)?;
    let validator = QTokenValidator::new(
        set.verifying()?,
        EncryptionKey::from_bytes(set.encryption.to_bytes()),
        s.issuer.clone(),
        s.audience.clone(),
    );
    // Active policy versions (database source) or the validated file.
    let snapshot;
    let engine: &PolicyEngine = match &s.policy {
        PolicySource::File(engine) => engine,
        PolicySource::Database(store) => {
            snapshot = store.snapshot_with(Instant::now(), || {
                let mut client = s.resource_pool.get()?;
                let rows = load_active_policies(&mut client, &s.tenant, &s.issuer);
                if rows.is_ok() {
                    s.resource_pool.put(client);
                }
                rows
            })?;
            &snapshot.engine
        },
    };
    let proof = header(headers, "x-qauth-proof", 8192)?;
    s.with_resource(|state| {
        let mut gate = RequestValidator::new(&validator, engine, state, &s.tenant)?;
        if let Some(compact) = compact {
            gate = gate.with_cache(&compact.tokens);
        }
        let mut context = EvaluationContext::default();
        context.resource.path = resource.into();
        context.request.action = action.into();
        let presentation = match &presentation {
            Presented::Full(token) => TokenPresentation::Full(token),
            Presented::Reference(reference) => TokenPresentation::Reference(reference),
        };
        gate.authorize_presented(
            presentation,
            proof,
            &client,
            request,
            TrustedBindings::default(),
            context,
        )
        .map(|_| ())
    })?;
    if let Some(compact) = compact {
        compact.clients.insert(&client);
    }
    Ok(())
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
        // Fixed server-owned route/action. Never accept a caller-selected policy context.
        let request = RequestInput {
            method: "GET",
            target: &s.resource_endpoint,
            body: None,
        };
        authorize_http(s, &headers, &request, "demo/resource", "read")?;
        Ok(json!({"authorized":true}))
    })
    .await
}

/// Synthetic payment instruction for the demonstration route.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Payment {
    amount_minor: u64,
    currency: String,
    recipient: String,
    reference: String,
}

fn valid_payment(p: &Payment) -> bool {
    (1..=1_000_000_000).contains(&p.amount_minor)
        && p.currency.len() == 3
        && p.currency.bytes().all(|b| b.is_ascii_uppercase())
        && (1..=64).contains(&p.recipient.len())
        && p.recipient
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && (1..=64).contains(&p.reference.len())
        && p.reference
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Synthetic payments demonstration (QAUTH_DEMO_PAYMENTS=1): the request
/// proof covers the exact body bytes, so any change to amount, currency,
/// recipient or reference invalidates it; the proof nonce is single-use
/// across every instance sharing the database. No funds move anywhere.
async fn demo_payment(
    State(state): State<Arc<Service>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if state.payments_endpoint.is_none()
        || uri.path_and_query().map(|v| v.as_str()) != Some("/v3/demo/payments")
    {
        return not_found().await;
    }
    blocking(state, move |s| {
        let target = s.payments_endpoint.as_deref().ok_or_else(invalid)?;
        let request = RequestInput {
            method: "POST",
            target,
            body: Some(&body),
        };
        authorize_http(s, &headers, &request, "demo/payments", "pay")?;
        // Authorized: only now interpret the (already integrity-bound) body.
        let payment: Payment = serde_json::from_slice(&body).map_err(|_| invalid())?;
        if !valid_payment(&payment) {
            return Err(invalid());
        }
        Ok(json!({"authorized":true,"synthetic":true,
            "payment":{"amount_minor":payment.amount_minor,"currency":payment.currency,
                "recipient":payment.recipient,"reference":payment.reference},
            "body_sha256": hex::encode(qauth::crypto::sha256(&body))}))
    })
    .await
}

async fn metadata(State(s): State<Arc<Service>>) -> Response {
    let now = chrono::Utc::now().timestamp();
    let Ok(ring) = s.keys.ring() else {
        return response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"temporarily_unavailable"}),
        );
    };
    // Public verification keys only, with lifecycle status and windows.
    let keys: Vec<Value> = ring
        .published(now)
        .iter()
        .map(|k| {
            json!({"key_id": k.window.key_id, "status": k.window.status(now),
                "not_before": k.window.not_before, "sign_until": k.window.sign_until,
                "verify_until": k.window.verify_until,
                "ed25519": URL_SAFE_NO_PAD.encode(k.signing.ed25519.public_key_bytes()),
                "mldsa65": URL_SAFE_NO_PAD.encode(k.signing.mldsa.public_key_bytes())})
        })
        .collect();
    let current = ring.signing(now).ok();
    response(
        StatusCode::OK,
        json!({"profile":"qauth-v3-experimental","issuer":s.issuer,
        "token_endpoint":s.token_endpoint,"resource_endpoint":s.resource_endpoint,
        "key_id": current.map(|k| k.window.key_id.clone()),
        "ed25519": current.map(|k| URL_SAFE_NO_PAD.encode(k.signing.ed25519.public_key_bytes())),
        "mldsa65": current.map(|k| URL_SAFE_NO_PAD.encode(k.signing.mldsa.public_key_bytes())),
        "keys": keys,
        "compact_presentation": s.compact.is_some(),
        "demo_payments_endpoint": s.payments_endpoint}),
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
        if !s.keys.healthy()
            || s.keys
                .ring()?
                .signing(chrono::Utc::now().timestamp())
                .is_err()
        {
            return Err(unavailable());
        }
        for pool in [&s.issuer_pool, &s.resource_pool] {
            let mut client = pool.get()?;
            check(&mut client)?;
            pool.put(client);
        }
        Ok(json!({"status":"ready"}))
    })
    .await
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
    let observer = qauth::http_support::Observer::new(
        "qauth-http",
        &[
            "/healthz",
            "/readyz",
            "/.well-known/qauth-configuration",
            "/v3/authorization-code",
            "/v3/token",
            "/v3/resource",
        ],
    );
    // Background tasks hold only weak references, so `owned` stays the last
    // strong reference and the final drop below runs on a blocking thread.
    let gauge_weak = Arc::downgrade(&state);
    if let Err(e) = qauth::http_support::serve_metrics(observer.clone(), move || {
        let Some(gauge_state) = gauge_weak.upgrade() else {
            return Vec::new();
        };
        let now = chrono::Utc::now().timestamp();
        let remaining = gauge_state
            .keys
            .ring()
            .ok()
            .and_then(|r| {
                r.signing(now)
                    .ok()
                    .map(|k| (k.window.sign_until - now) as f64)
            })
            .unwrap_or(-1.0);
        vec![
            (
                "qauth_db_pool_idle_issuer",
                "Idle pooled issuance connections.",
                gauge_state.issuer_pool.idle_len() as f64,
            ),
            (
                "qauth_db_pool_idle_resource",
                "Idle pooled resource connections.",
                gauge_state.resource_pool.idle_len() as f64,
            ),
            (
                "qauth_signing_key_seconds_remaining",
                "Seconds until the current signing key stops signing (-1: none).",
                remaining,
            ),
            (
                "qauth_keystore_healthy",
                "1 while keystore reloads succeed.",
                if gauge_state.keys.healthy() { 1.0 } else { 0.0 },
            ),
        ]
    })
    .await
    {
        eprintln!("QAuth metrics listener refused: {e}");
        std::process::exit(1);
    }
    if state.keys.store.is_some() {
        let keys_weak = Arc::downgrade(&state);
        let every = state.keys.reload;
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let Some(s) = keys_weak.upgrade() else {
                    return;
                };
                let _ = tokio::task::spawn_blocking(move || s.keys.reload()).await;
            }
        });
    }
    let app = Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route("/.well-known/qauth-configuration", get(metadata))
        .route("/v3/authorization-code", post(code))
        .route("/v3/token", post(token))
        .route("/v3/resource", get(resource))
        .route("/v3/demo/payments", post(demo_payment))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(65_536))
        .layer(axum::middleware::from_fn_with_state(
            observer.clone(),
            qauth::http_support::observe,
        ))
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
    fn only_database_failures_discard_connections() {
        assert!(reusable::<()>(&Ok(())));
        assert!(reusable::<()>(&Err(QAuthError::InvalidProof)));
        assert!(reusable::<()>(&Err(QAuthError::PolicyError("deny".into()))));
        assert!(!reusable::<()>(&Err(QAuthError::RevocationError(
            "db".into()
        ))));
    }
}
