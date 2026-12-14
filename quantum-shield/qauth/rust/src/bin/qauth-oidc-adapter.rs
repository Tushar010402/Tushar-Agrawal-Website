//! QAuth OIDC identity adapter: a browser-facing BFF that authenticates a
//! person at any standards-compliant OpenID Connect provider (Keycloak is the
//! reference development provider), records consent, optionally enrolls a new
//! client key, and hands the verified subject to the QAuth issuer through the
//! signed identity handoff. It never issues QAuth tokens itself and holds no
//! issuer key. Loopback only, behind a trusted TLS reverse proxy.
//!
//! Browser flow:
//! 1. `GET /v3/login?application_id&redirect_uri&audience&policy_ref&client_id
//!    &code_challenge&state[&code_challenge_method=S256][&enrollment_ticket]`
//!    validates the exact registration in the database BEFORE any redirect,
//!    opens a one-time browser transaction (cookie `__Host-qauth_tx`) and
//!    redirects to the provider with derived state, nonce and PKCE S256.
//! 2. `GET /v3/oidc/callback` checks the cookie-bound state, exchanges the
//!    code, verifies the ID token and maps the subject.
//! 3. `GET /v3/consent` / `POST /v3/consent` (CSRF token + origin check) unless
//!    consent is already remembered.
//! 4. The adapter signs the identity assertion, obtains a QAuth code from the
//!    issuer and redirects to the registered redirect URI with `code`, the
//!    application's `state` and `iss`.
//!
//! `POST /v3/enrollment-requests` turns a verified key-enrollment proof into
//! a single-use ticket; the key is enrolled only when the user approves.
use std::{env, net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    body::Bytes,
    extract::{
        rejection::{FormRejection, QueryRejection},
        DefaultBodyLimit, Query, State,
    },
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Form, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use openidconnect::reqwest;
use postgres::Client;
use qauth::authorization::{sign_identity_assertion, verify_enrollment_proof, IdentityAssertion};
use qauth::crypto::IssuerSigningKeys;
use qauth::error::{QAuthError, Result};
use qauth::http_support::{
    apply_security_headers, bounded, method_not_allowed, not_found, response, shutdown_signal,
    RateLimiter,
};
use qauth::keyfile::{load_signing_keys, parse_public_keys, read_secret32};
use qauth::oidc::{
    endpoint_allowed, handle_digest, html_escape, parse_algorithms, redirect_with, tokens_equal,
    AdapterSecret, OidcProvider, OidcSettings,
};
use qauth::postgres_state::ConnectionPool;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use url::Url;
use zeroize::Zeroizing;

const COOKIE: &str = "__Host-qauth_tx";

struct Adapter {
    tenant: String,
    issuer: String,
    adapter_name: String,
    public_origin: String,
    keys: IssuerSigningKeys,
    secret: AdapterSecret,
    provider: Arc<OidcProvider>,
    code_endpoint: Url,
    http: reqwest::Client,
    pool: ConnectionPool,
    provision: bool,
    slots: Arc<Semaphore>,
    limiter: RateLimiter,
}

fn invalid() -> QAuthError {
    QAuthError::InvalidProof
}

fn setting(name: &str) -> Result<String> {
    env::var(name).map_err(|_| QAuthError::InvalidInput(format!("{name} is required")))
}

fn optional(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Database work on a pooled adapter connection, off the async runtime.
/// Database-raised refusals become denials; anything else is unavailability.
async fn db<T, F>(state: &Arc<Adapter>, work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Client) -> std::result::Result<T, postgres::Error> + Send + 'static,
{
    let permit = state
        .slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| QAuthError::RevocationError("busy".into()))?;
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut client = state.pool.get()?;
        match work(&mut client) {
            Ok(v) => {
                state.pool.put(client);
                Ok(v)
            },
            Err(e) => match e.as_db_error() {
                Some(d) if d.code().code() == "P0001" || d.code().code() == "23505" => {
                    state.pool.put(client);
                    Err(QAuthError::InvalidInput("refused".into()))
                },
                _ => Err(QAuthError::RevocationError("Database unavailable".into())),
            },
        }
    })
    .await
    .map_err(|_| QAuthError::RevocationError("worker failed".into()))?
}

fn page(status: StatusCode, csp: &str, body: String) -> Response {
    let mut r = (
        status,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response();
    if let Ok(v) = HeaderValue::from_str(csp) {
        r.headers_mut().insert("content-security-policy", v);
    }
    apply_security_headers(&mut r);
    r
}

const PLAIN_CSP: &str =
    "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// Generic failure page. Never redirects: used when the request cannot be
/// tied to a registered redirect URI, and reveals no reason.
fn failure(e: QAuthError) -> Response {
    let (status, text) = match e {
        QAuthError::RevocationError(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Sign-in is temporarily unavailable. Please try again.",
        ),
        _ => (
            StatusCode::BAD_REQUEST,
            "This sign-in request could not be completed. Please start again from the application.",
        ),
    };
    page(
        status,
        PLAIN_CSP,
        format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Sign-in</title></head><body><p>{text}</p></body></html>"),
    )
}

fn see_other(location: &str, cookie: Option<String>) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(location) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    if let Some(c) = cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
        r.headers_mut().insert(header::SET_COOKIE, c);
    }
    apply_security_headers(&mut r);
    r
}

fn set_cookie(handle: &[u8; 32]) -> String {
    format!(
        "{COOKIE}={}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=600",
        URL_SAFE_NO_PAD.encode(handle)
    )
}

fn clear_cookie() -> String {
    format!("{COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0")
}

/// Exactly one well-formed transaction cookie, or nothing.
fn cookie_handle(headers: &HeaderMap) -> Result<[u8; 32]> {
    let mut found = None;
    for value in headers.get_all(header::COOKIE) {
        let value = value.to_str().map_err(|_| invalid())?;
        for part in value.split(';') {
            if let Some(v) = part.trim().strip_prefix(&format!("{COOKIE}=")) {
                if found.is_some() {
                    return Err(invalid());
                }
                let bytes = qauth::keyfile::decode_exact(v, 32)?;
                let mut out = [0u8; 32];
                out.copy_from_slice(&bytes);
                found = Some(out);
            }
        }
    }
    found.ok_or_else(invalid)
}

fn random32() -> Result<[u8; 32]> {
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::rngs::OsRng
        .try_fill_bytes(&mut b)
        .map_err(|_| QAuthError::CryptoError)?;
    Ok(b)
}

fn limited(state: &Adapter) -> Option<Response> {
    if state.limiter.try_acquire() {
        None
    } else {
        let mut r = response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error":"temporarily_unavailable"}),
        );
        r.headers_mut()
            .insert("retry-after", HeaderValue::from_static("1"));
        Some(r)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginQuery {
    application_id: String,
    redirect_uri: String,
    audience: String,
    policy_ref: String,
    client_id: String,
    code_challenge: String,
    code_challenge_method: Option<String>,
    state: String,
    enrollment_ticket: Option<String>,
}

fn fixed_hex32(s: &str) -> Result<[u8; 32]> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid());
    }
    hex::decode(s)
        .map_err(|_| invalid())?
        .try_into()
        .map_err(|_| invalid())
}

async fn login(
    State(state): State<Arc<Adapter>>,
    query: std::result::Result<Query<LoginQuery>, QueryRejection>,
) -> Response {
    if let Some(r) = limited(&state) {
        return r;
    }
    let Ok(Query(q)) = query else {
        return failure(invalid());
    };
    let result: Result<Response> = async {
        if q.code_challenge_method.as_deref().unwrap_or("S256") != "S256"
            || q.code_challenge.len() != 43
            || q.state.is_empty()
            || q.state.len() > 512
        {
            return Err(invalid());
        }
        let client = fixed_hex32(&q.client_id)?;
        let ticket = match &q.enrollment_ticket {
            None => None,
            Some(t) => {
                let raw = qauth::keyfile::decode_exact(t, 32)?;
                let mut b = [0u8; 32];
                b.copy_from_slice(&raw);
                Some(handle_digest(&b))
            },
        };
        let handle = random32()?;
        let tx = handle_digest(&handle);
        let (tenant, issuer) = (state.tenant.clone(), state.issuer.clone());
        db(&state, move |c| {
            c.execute(
                "SELECT qauth_security.adapter_begin($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
                &[
                    &tenant,
                    &issuer,
                    &&tx[..],
                    &q.application_id,
                    &q.redirect_uri,
                    &q.audience,
                    &q.policy_ref,
                    &&client[..],
                    &q.code_challenge,
                    &q.state,
                    &ticket.as_ref().map(|t| &t[..]),
                ],
            )
        })
        .await?;
        let url = state
            .provider
            .authorization_url(
                &state.secret.oidc_state(&handle),
                &state.secret.oidc_nonce(&handle),
                &state.secret.pkce_verifier(&handle),
            )
            .await?;
        Ok(see_other(url.as_str(), Some(set_cookie(&handle))))
    }
    .await;
    result.unwrap_or_else(failure)
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Redirect a known transaction to its registered redirect with
/// `error=access_denied` (no detail), clearing the cookie.
async fn deny_to_app(state: &Arc<Adapter>, tx: [u8; 32]) -> Response {
    let (tenant, issuer) = (state.tenant.clone(), state.issuer.clone());
    let row = db(state, move |c| {
        c.query_opt(
            "SELECT redirect_uri, app_state FROM qauth_security.adapter_fail($1,$2,$3)",
            &[&tenant, &issuer, &&tx[..]],
        )
    })
    .await;
    match row {
        Ok(Some(row)) => {
            let redirect: String = row.get(0);
            let app_state: String = row.get(1);
            match redirect_with(
                &redirect,
                &[
                    ("error", "access_denied"),
                    ("state", &app_state),
                    ("iss", &state.issuer),
                ],
            ) {
                Ok(u) => see_other(u.as_str(), Some(clear_cookie())),
                Err(e) => failure(e),
            }
        },
        Ok(None) => failure(invalid()),
        Err(e) => failure(e),
    }
}

async fn callback(
    State(state): State<Arc<Adapter>>,
    headers: HeaderMap,
    query: std::result::Result<Query<CallbackQuery>, QueryRejection>,
) -> Response {
    if let Some(r) = limited(&state) {
        return r;
    }
    let (Ok(handle), Ok(Query(q))) = (cookie_handle(&headers), query) else {
        return failure(invalid());
    };
    // The state must be the one derived for THIS browser's transaction;
    // otherwise the response is not ours (login CSRF) and nothing changes.
    let expected = state.secret.oidc_state(&handle);
    if !q
        .state
        .as_deref()
        .map(|s| tokens_equal(s, &expected))
        .unwrap_or(false)
    {
        return failure(invalid());
    }
    let tx = handle_digest(&handle);
    if q.error.is_some() {
        return deny_to_app(&state, tx).await;
    }
    let Some(code) = q.code.filter(|c| !c.is_empty() && c.len() <= 2048) else {
        return deny_to_app(&state, tx).await;
    };
    let login = match state
        .provider
        .complete(
            &code,
            &state.secret.oidc_nonce(&handle),
            &state.secret.pkce_verifier(&handle),
        )
        .await
    {
        Ok(l) => l,
        Err(QAuthError::RevocationError(_)) => {
            return failure(QAuthError::RevocationError("provider".into()))
        },
        Err(_) => return deny_to_app(&state, tx).await,
    };
    let (tenant, issuer, provision) = (state.tenant.clone(), state.issuer.clone(), state.provision);
    let subject = login.subject.clone().into_bytes();
    let remembered = db(&state, move |c| {
        c.query_one(
            "SELECT qauth_security.adapter_login_complete($1,$2,$3,$4,$5,$6)",
            &[
                &tenant,
                &issuer,
                &&tx[..],
                &subject,
                &login.auth_time,
                &provision,
            ],
        )
        .map(|row| row.get::<_, Option<bool>>(0))
    })
    .await;
    match remembered {
        Ok(Some(true)) => finish(&state, tx, true).await,
        Ok(Some(false)) => see_other("/v3/consent", None),
        // Unknown or withdrawn subject: the transaction is already failed.
        Ok(None) => deny_to_app(&state, tx).await,
        Err(e) => failure(e),
    }
}

/// Approve (or deny) in the database, then for approval sign the identity
/// assertion, obtain a QAuth code and redirect to the registered redirect.
async fn finish(state: &Arc<Adapter>, tx: [u8; 32], approve: bool) -> Response {
    let (tenant, issuer) = (state.tenant.clone(), state.issuer.clone());
    let row = db(state, move |c| {
        c.query_one(
            "SELECT application_id, redirect_uri, audience, policy_ref, client_id, code_challenge,
                    app_state, subject, approved
             FROM qauth_security.adapter_consent($1,$2,$3,$4)",
            &[&tenant, &issuer, &&tx[..], &approve],
        )
    })
    .await;
    let row = match row {
        Ok(r) => r,
        Err(e) => return failure(e),
    };
    let redirect: String = row.get(1);
    let app_state: String = row.get(6);
    let approved: bool = row.get(8);
    let deny = |redirect: &str| match redirect_with(
        redirect,
        &[
            ("error", "access_denied"),
            ("state", &app_state),
            ("iss", &state.issuer),
        ],
    ) {
        Ok(u) => see_other(u.as_str(), Some(clear_cookie())),
        Err(e) => failure(e),
    };
    if !approved {
        return deny(&redirect);
    }
    let client_id: Vec<u8> = row.get(4);
    let subject: Vec<u8> = row.get(7);
    let Ok(subject) = String::from_utf8(subject) else {
        return deny(&redirect);
    };
    let now = chrono::Utc::now().timestamp();
    let claims = IdentityAssertion {
        adapter: state.adapter_name.clone(),
        issuer: state.issuer.clone(),
        tenant: state.tenant.clone(),
        subject,
        application_id: row.get(0),
        redirect_uri: redirect.clone(),
        audience: row.get(2),
        policy_ref: row.get(3),
        client_id: hex::encode(client_id),
        code_challenge: row.get(5),
        assertion_id: hex::encode(&random32().unwrap_or([0; 32])[..16]),
        issued_at: now - 5,
        expires_at: now + 55,
    };
    let code = match request_code(state, &claims).await {
        Ok(c) => c,
        Err(QAuthError::RevocationError(_)) => {
            return failure(QAuthError::RevocationError("issuer".into()))
        },
        Err(_) => return deny(&redirect),
    };
    match redirect_with(
        &redirect,
        &[
            ("code", &code),
            ("state", &app_state),
            ("iss", &state.issuer),
        ],
    ) {
        Ok(u) => see_other(u.as_str(), Some(clear_cookie())),
        Err(e) => failure(e),
    }
}

async fn request_code(
    state: &Arc<Adapter>,
    claims: &IdentityAssertion,
) -> Result<Zeroizing<String>> {
    let assertion = Zeroizing::new(sign_identity_assertion(&state.keys, claims)?);
    let body =
        serde_json::to_vec(&json!({"assertion": assertion.as_str()})).map_err(|_| invalid())?;
    let reply = state
        .http
        .post(state.code_endpoint.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
        .map_err(|_| QAuthError::RevocationError("issuer".into()))?;
    if reply.status().is_server_error() {
        return Err(QAuthError::RevocationError("issuer".into()));
    }
    if !reply.status().is_success() {
        return Err(invalid());
    }
    let bytes = reply
        .bytes()
        .await
        .map_err(|_| QAuthError::RevocationError("issuer".into()))?;
    if bytes.len() > 4096 {
        return Err(invalid());
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let code = v.get("code").and_then(Value::as_str).ok_or_else(invalid)?;
    Ok(Zeroizing::new(code.to_owned()))
}

async fn consent_page(State(state): State<Arc<Adapter>>, headers: HeaderMap) -> Response {
    let Ok(handle) = cookie_handle(&headers) else {
        return failure(invalid());
    };
    let tx = handle_digest(&handle);
    let (tenant, issuer) = (state.tenant.clone(), state.issuer.clone());
    let row = db(&state, move |c| {
        c.query_opt(
            "SELECT application_id, redirect_uri, audience, policy_ref, enrolling
             FROM qauth_security.adapter_pending_consent($1,$2,$3)",
            &[&tenant, &issuer, &&tx[..]],
        )
    })
    .await;
    let row = match row {
        Ok(Some(r)) => r,
        Ok(None) => return failure(invalid()),
        Err(e) => return failure(e),
    };
    let app: String = row.get(0);
    let redirect: String = row.get(1);
    let audience: String = row.get(2);
    let policy: String = row.get(3);
    let enrolling: bool = row.get(4);
    let Ok(redirect_url) = Url::parse(&redirect) else {
        return failure(invalid());
    };
    // Browsers apply form-action to the redirect that follows the POST.
    let csp = format!(
        "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self' {}",
        redirect_url.origin().ascii_serialization()
    );
    let csrf = state.secret.csrf_token(&handle);
    let device = if enrolling {
        "<p>This will also register a new device key for this application.</p>"
    } else {
        ""
    };
    page(
        StatusCode::OK,
        &csp,
        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Allow access?</title></head><body>\
<h1>Allow access?</h1><p>Application <strong>{}</strong> requests access to <strong>{}</strong> under policy <strong>{}</strong>.</p>{device}\
<form method=\"post\" action=\"/v3/consent\"><input type=\"hidden\" name=\"csrf\" value=\"{}\">\
<button type=\"submit\" name=\"decision\" value=\"approve\">Allow</button> \
<button type=\"submit\" name=\"decision\" value=\"deny\">Deny</button></form></body></html>",
            html_escape(&app),
            html_escape(&audience),
            html_escape(&policy),
            html_escape(&csrf),
        ),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsentForm {
    csrf: String,
    decision: String,
}

async fn consent_submit(
    State(state): State<Arc<Adapter>>,
    headers: HeaderMap,
    form: std::result::Result<Form<ConsentForm>, FormRejection>,
) -> Response {
    if let Some(r) = limited(&state) {
        return r;
    }
    let (Ok(handle), Ok(Form(form))) = (cookie_handle(&headers), form) else {
        return failure(invalid());
    };
    // Same-origin requirement in addition to the CSRF token and SameSite.
    if let Some(origin) = headers.get(header::ORIGIN) {
        if origin.to_str().ok() != Some(state.public_origin.as_str()) {
            return failure(invalid());
        }
    }
    if headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == "cross-site")
        .unwrap_or(false)
    {
        return failure(invalid());
    }
    if !tokens_equal(&form.csrf, &state.secret.csrf_token(&handle)) {
        return failure(invalid());
    }
    let approve = match form.decision.as_str() {
        "approve" => true,
        "deny" => false,
        _ => return failure(invalid()),
    };
    finish(&state, handle_digest(&handle), approve).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientKeys {
    ed25519: String,
    mldsa65: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnrollmentRequest {
    application_id: String,
    client: ClientKeys,
    proof: String,
}

async fn enrollment_request(
    State(state): State<Arc<Adapter>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(r) = limited(&state) {
        return r;
    }
    let json_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("application/json"))
        .unwrap_or(false);
    let result: Result<Value> = async {
        if !json_type {
            return Err(invalid());
        }
        let req: EnrollmentRequest = serde_json::from_slice(&body).map_err(|_| invalid())?;
        let keys = parse_public_keys(&req.client.ed25519, &req.client.mldsa65)?;
        let verified = verify_enrollment_proof(
            &keys,
            &state.tenant,
            &state.issuer,
            &req.application_id,
            &req.proof,
        )?;
        let ticket = random32()?;
        let digest = handle_digest(&ticket);
        let (tenant, issuer) = (state.tenant.clone(), state.issuer.clone());
        let app = req.application_id.clone();
        db(&state, move |c| {
            c.execute(
                "SELECT qauth_security.adapter_create_enrollment_ticket($1,$2,$3,$4,$5,$6,$7)",
                &[
                    &tenant,
                    &issuer,
                    &&digest[..],
                    &app,
                    &&verified.key_id[..],
                    &&verified.nonce[..],
                    &verified.expires_at_ms,
                ],
            )
        })
        .await?;
        Ok(json!({
            "enrollment_ticket": URL_SAFE_NO_PAD.encode(ticket),
            "key_id": hex::encode(keys.key_id()),
            "expires_in": 600,
        }))
    }
    .await;
    match result {
        Ok(v) => response(StatusCode::OK, v),
        Err(QAuthError::RevocationError(_)) => response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"temporarily_unavailable"}),
        ),
        Err(_) => response(StatusCode::BAD_REQUEST, json!({"error":"invalid_request"})),
    }
}

async fn health() -> Response {
    response(StatusCode::OK, json!({"status":"live"}))
}

async fn ready(State(state): State<Arc<Adapter>>) -> Response {
    let ok = db(&state, |c| {
        c.query_one(
            "SELECT to_regclass('qauth_security.browser_transactions') IS NOT NULL
               AND to_regclass('qauth_security.consents') IS NOT NULL",
            &[],
        )
        .map(|r| r.get::<_, bool>(0))
    })
    .await;
    match ok {
        Ok(true) => response(StatusCode::OK, json!({"status":"ready"})),
        _ => response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"temporarily_unavailable"}),
        ),
    }
}

async fn load() -> Result<Adapter> {
    let tenant = setting("QAUTH_TENANT")?;
    let issuer = setting("QAUTH_ISSUER")?;
    let adapter_name = setting("QAUTH_IDENTITY_ADAPTER")?;
    if tenant.is_empty()
        || tenant.len() > 128
        || adapter_name.is_empty()
        || adapter_name.len() > 128
    {
        return Err(QAuthError::InvalidInput(
            "invalid tenant or adapter name".into(),
        ));
    }
    let issuer_url = Url::parse(&issuer).map_err(|_| invalid())?;
    if issuer_url.scheme() != "https" || issuer_url.as_str() != issuer {
        return Err(QAuthError::InvalidInput(
            "QAUTH_ISSUER must be a canonical https URI".into(),
        ));
    }
    let public = Url::parse(&setting("QAUTH_ADAPTER_PUBLIC_URL")?).map_err(|_| invalid())?;
    if public.scheme() != "https" || public.path() != "/" || public.query().is_some() {
        return Err(QAuthError::InvalidInput(
            "QAUTH_ADAPTER_PUBLIC_URL must be an https origin ending in /".into(),
        ));
    }
    let dev_http = env::var("QAUTH_DEV_ALLOW_LOOPBACK_HTTP").ok().as_deref() == Some("1");
    let code_endpoint = Url::parse(&setting("QAUTH_CODE_ENDPOINT")?).map_err(|_| invalid())?;
    if !endpoint_allowed(&code_endpoint, dev_http) {
        return Err(QAuthError::InvalidInput(
            "QAUTH_CODE_ENDPOINT not allowed".into(),
        ));
    }
    let keys = load_signing_keys(&setting("QAUTH_ADAPTER_SIGNING_KEY_FILE")?)?;
    let secret = AdapterSecret::from_bytes(*read_secret32(&setting("QAUTH_ADAPTER_SECRET_FILE")?)?);
    let client_secret = match optional("QAUTH_OIDC_CLIENT_SECRET_FILE") {
        Some(path) => {
            let raw = qauth::keyfile::read_private(&path, 4096)?;
            let text = std::str::from_utf8(&raw)
                .map_err(|_| invalid())?
                .trim()
                .to_owned();
            if text.is_empty() {
                return Err(invalid());
            }
            Some(Zeroizing::new(text))
        },
        None => None,
    };
    let provision = match optional("QAUTH_SUBJECT_PROVISIONING").as_deref() {
        None | Some("preregistered") => false,
        Some("jit") => true,
        _ => {
            return Err(QAuthError::InvalidInput(
                "QAUTH_SUBJECT_PROVISIONING".into(),
            ))
        },
    };
    let max_age = match optional("QAUTH_OIDC_MAX_AGE") {
        None => None,
        Some(v) => Some(Duration::from_secs(
            v.parse::<u64>()
                .ok()
                .filter(|s| (1..=86_400).contains(s))
                .ok_or_else(invalid)?,
        )),
    };
    let split = |name: &str| -> Vec<String> {
        optional(name)
            .map(|v| v.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default()
    };
    let settings = OidcSettings {
        issuer: setting("QAUTH_OIDC_ISSUER")?,
        client_id: setting("QAUTH_OIDC_CLIENT_ID")?,
        client_secret,
        redirect_uri: format!("{}v3/oidc/callback", public.as_str()),
        extra_scopes: split("QAUTH_OIDC_SCOPES"),
        max_age,
        acr_values: split("QAUTH_OIDC_ACR_VALUES"),
        algorithms: parse_algorithms(
            &optional("QAUTH_OIDC_ALGORITHMS").unwrap_or_else(|| "RS256,PS256,ES256,EdDSA".into()),
        )?,
        metadata_ttl: Duration::from_secs(bounded("QAUTH_OIDC_METADATA_TTL", 600, 60, 86_400)?),
        allow_loopback_http: dev_http,
    };
    let provider = OidcProvider::discover(settings).await?;
    let workers = bounded("QAUTH_MAX_BLOCKING", 16, 1, 256)? as usize;
    let dev_db = env::var("QAUTH_DEV_DB_NO_TLS").ok().as_deref() == Some("1");
    let http = reqwest::ClientBuilder::new()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| invalid())?;
    Ok(Adapter {
        tenant,
        issuer,
        adapter_name,
        public_origin: public.origin().ascii_serialization(),
        keys,
        secret,
        provider,
        code_endpoint,
        http,
        pool: ConnectionPool::new(
            Zeroizing::new(setting("QAUTH_ADAPTER_DATABASE_URL")?),
            dev_db,
            workers,
            Duration::from_secs(bounded("QAUTH_DB_IDLE_SECONDS", 60, 1, 3600)?),
        ),
        provision,
        slots: Arc::new(Semaphore::new(workers)),
        limiter: RateLimiter::new(
            bounded("QAUTH_RATE_LIMIT_RPS", 50, 1, 100_000)? as u32,
            bounded("QAUTH_RATE_LIMIT_BURST", 100, 1, 1_000_000)? as u32,
        ),
    })
}

#[tokio::main]
async fn main() {
    let state = match load().await {
        Ok(s) => Arc::new(s),
        Err(e) => {
            // Configuration messages name settings, never their values.
            match e {
                QAuthError::InvalidInput(m) => {
                    eprintln!("QAuth OIDC adapter refusing to start: {m}")
                },
                QAuthError::RevocationError(_) => {
                    eprintln!("QAuth OIDC adapter refusing to start: provider discovery failed")
                },
                _ => eprintln!("QAuth OIDC adapter refusing to start: invalid configuration"),
            }
            std::process::exit(1)
        },
    };
    let addr: SocketAddr = env::var("QAUTH_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8766".into())
        .parse()
        .unwrap_or_else(|_| {
            eprintln!("Invalid bind address");
            std::process::exit(1)
        });
    if !addr.ip().is_loopback() {
        eprintln!("QAuth OIDC adapter must bind loopback behind TLS");
        std::process::exit(1);
    }
    let owned = state.clone();
    let observer = qauth::http_support::Observer::new(
        "qauth-oidc-adapter",
        &[
            "/healthz",
            "/readyz",
            "/v3/login",
            "/v3/oidc/callback",
            "/v3/consent",
            "/v3/enrollment-requests",
        ],
    );
    // Weak, so `owned` stays the last strong reference and the final drop of
    // pooled synchronous clients runs on a blocking thread after shutdown.
    let gauge_weak = std::sync::Arc::downgrade(&state);
    if let Err(e) = qauth::http_support::serve_metrics(observer.clone(), move || {
        let idle = gauge_weak.upgrade().map_or(0, |s| s.pool.idle_len());
        vec![(
            "qauth_db_pool_idle_adapter",
            "Idle pooled adapter connections.",
            idle as f64,
        )]
    })
    .await
    {
        eprintln!("QAuth OIDC adapter metrics listener refused: {e}");
        std::process::exit(1);
    }
    let app = Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route("/v3/login", get(login))
        .route("/v3/oidc/callback", get(callback))
        .route("/v3/consent", get(consent_page).post(consent_submit))
        .route("/v3/enrollment-requests", post(enrollment_request))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(32_768))
        .layer(axum::middleware::from_fn_with_state(
            observer.clone(),
            qauth::http_support::observe,
        ))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|_| {
            eprintln!("QAuth OIDC adapter listener unavailable");
            std::process::exit(1)
        });
    if axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .is_err()
    {
        eprintln!("QAuth OIDC adapter terminated");
        std::process::exit(1);
    }
    let _ = tokio::task::spawn_blocking(move || drop(owned)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_parsing_requires_exactly_one_canonical_handle() {
        let h = [5u8; 32];
        let good = format!("other=1; {COOKIE}={}", URL_SAFE_NO_PAD.encode(h));
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(&good).unwrap());
        assert_eq!(cookie_handle(&headers).unwrap(), h);

        let mut dup = HeaderMap::new();
        dup.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!(
                "{good}; {COOKIE}={}",
                URL_SAFE_NO_PAD.encode([6u8; 32])
            ))
            .unwrap(),
        );
        assert!(cookie_handle(&dup).is_err());
        let mut short = HeaderMap::new();
        short.insert(
            header::COOKIE,
            HeaderValue::from_static("__Host-qauth_tx=abc"),
        );
        assert!(cookie_handle(&short).is_err());
        assert!(cookie_handle(&HeaderMap::new()).is_err());
    }

    #[test]
    fn cookie_attributes() {
        let c = set_cookie(&[1u8; 32]);
        for attr in [
            "Path=/",
            "Secure",
            "HttpOnly",
            "SameSite=Lax",
            "Max-Age=600",
        ] {
            assert!(c.contains(attr), "{attr}");
        }
        assert!(c.starts_with("__Host-qauth_tx=") && !c.contains("Domain"));
        assert!(clear_cookie().contains("Max-Age=0"));
    }

    #[test]
    fn hex_key_ids_are_strict() {
        assert!(fixed_hex32(&"ab".repeat(32)).is_ok());
        assert!(fixed_hex32(&"AB".repeat(32)).is_err());
        assert!(fixed_hex32(&"ab".repeat(31)).is_err());
    }
}
