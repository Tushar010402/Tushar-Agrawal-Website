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
use postgres::{
    config::{Host, SslMode, TargetSessionAttrs},
    Client, Config, NoTls,
};
use postgres_native_tls::MakeTlsConnector;
use qauth::authorization::{AuthorizationService, CodeExchange, IssuedAccessToken, SessionRequest};
use qauth::crypto::{EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys, MLDSA_PUBLIC_KEY_SIZE};
use qauth::error::{QAuthError, Result};
use qauth::policy::{EvaluationContext, PolicyEngine};
use qauth::postgres_state::PostgresSecurityState;
use qauth::request::{RequestInput, RequestValidator, TrustedBindings};
use qauth::token::QTokenValidator;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    env, fs,
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::Arc,
    time::Duration,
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
    issuance_db: Zeroizing<String>,
    resource_db: Zeroizing<String>,
    policy: PolicyEngine,
    dev_no_tls: bool,
    slots: Arc<Semaphore>,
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
            issuance_db,
            resource_db,
            policy,
            dev_no_tls,
            slots: Arc::new(Semaphore::new(16)),
        })
    }

    fn connect(&self, value: &str) -> Result<Client> {
        let db_error = || QAuthError::RevocationError("Database unavailable".into());
        let mut cfg: Config = value.parse().map_err(|_| db_error())?;
        cfg.connect_timeout(Duration::from_secs(5));
        cfg.target_session_attrs(TargetSessionAttrs::ReadWrite);
        cfg.options("-c statement_timeout=5000 -c lock_timeout=3000");
        if self.dev_no_tls {
            if cfg.get_hosts().is_empty()
                || !cfg.get_hosts().iter().all(|h| match h {
                    Host::Tcp(host) => host
                        .parse::<IpAddr>()
                        .map(|ip| ip.is_loopback())
                        .unwrap_or(false),
                    _ => false,
                })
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
            cfg.connect(MakeTlsConnector::new(tls))
                .map_err(|_| db_error())
        }
    }

    fn auth(&self) -> Result<AuthorizationService<'_>> {
        AuthorizationService::new(
            &self.tenant,
            &self.issuer,
            &self.token_endpoint,
            &self.issuer_keys,
            &self.encryption,
            self.connect(&self.issuance_db)?,
        )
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
    let permit = match state.slots.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return response(StatusCode::SERVICE_UNAVAILABLE, json!({"error":"busy"})),
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work(&state)
    })
    .await
    {
        Ok(Ok(v)) => response(StatusCode::OK, v),
        Ok(Err(e)) => error(e),
        Err(_) => response(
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
        let code =
            s.auth()?
                .issue_code_from_assertion(&request.assertion, &s.adapter, &s.adapter_keys)?;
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
        let auth = s.auth()?;
        match input {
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
        }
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
        let state = PostgresSecurityState::new(s.connect(&s.resource_db)?);
        let gate = RequestValidator::new(&validator, &s.policy, &state, &s.tenant)?;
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
        )?;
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
    let app = Router::new()
        .route("/healthz", get(health))
        .route("/.well-known/qauth-configuration", get(metadata))
        .route("/v3/authorization-code", post(code))
        .route("/v3/token", post(token))
        .route("/v3/resource", get(resource))
        .layer(DefaultBodyLimit::max(65_536))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|_| {
            eprintln!("QAuth listener unavailable");
            std::process::exit(1)
        });
    if axum::serve(listener, app).await.is_err() {
        eprintln!("QAuth service terminated");
        std::process::exit(1);
    }
}
