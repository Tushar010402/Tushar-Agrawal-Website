//! Disposable PostgreSQL integration tests. Explicit opt-in only:
//! QAUTH_TEST_DATABASE_URL=... cargo test --features postgres-state --test postgres_state -- --ignored

#![cfg(feature = "postgres-state")]

use postgres::{Client, NoTls};
use qauth::postgres_state::{PostgresSecurityState, SCHEMA_V1};
use qauth::request::{RequestSecurityState, SecurityCheck};
use std::sync::{Arc, Barrier};

const ISSUER: &str = "https://issuer.example.test";
const GRANT: &str = "0123456789abcdef0123456789abcdef";
const RESOURCE_ROLE: &str = "qauth_test_resource";

#[derive(Clone)]
struct Fixture {
    tenant: String,
    subject: Vec<u8>,
    client: [u8; 32],
    rid: [u8; 16],
    issued: i64,
    expires: i64,
}

fn connect(url: &str) -> Client {
    // NoTls is deliberately test-only; production must use authenticated TLS.
    Client::connect(url, NoTls).expect("disposable PostgreSQL connection")
}

fn clock_ms(db: &mut Client) -> u64 {
    let value: i64 = db
        .query_one(
            "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint",
            &[],
        )
        .unwrap()
        .get(0);
    u64::try_from(value).unwrap()
}

fn seed(db: &mut Client, tenant: &str, expired: bool) -> Fixture {
    let now = (clock_ms(db) / 1000) as i64;
    let fixture = Fixture {
        tenant: tenant.to_owned(),
        subject: b"test-subject".to_vec(),
        client: rand::random(),
        rid: rand::random(),
        issued: now - 120,
        expires: if expired { now - 1 } else { now + 3600 },
    };
    let f = &fixture;
    db.execute(
        "INSERT INTO qauth_security.scopes(tenant,issuer) VALUES($1,$2)",
        &[&f.tenant, &ISSUER],
    )
    .unwrap();
    db.execute(
        "INSERT INTO qauth_security.subjects(tenant,issuer,subject) VALUES($1,$2,$3)",
        &[&f.tenant, &ISSUER, &f.subject],
    )
    .unwrap();
    db.execute(
        "INSERT INTO qauth_security.clients(tenant,issuer,client_id) VALUES($1,$2,$3)",
        &[&f.tenant, &ISSUER, &&f.client[..]],
    )
    .unwrap();
    db.execute(
        "INSERT INTO qauth_security.grants
         (tenant,issuer,grant_id,subject,client_id,created_at,expires_at)
         VALUES($1,$2,$3,$4,$5,$6,$7)",
        &[
            &f.tenant,
            &ISSUER,
            &GRANT,
            &f.subject,
            &&f.client[..],
            &(now - 3600),
            &(now + 7200),
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO qauth_security.issued_tokens
         (tenant,issuer,revocation_id,grant_id,issued_at,not_before,expires_at)
         VALUES($1,$2,$3,$4,$5,$5,$6)",
        &[
            &f.tenant,
            &ISSUER,
            &&f.rid[..],
            &GRANT,
            &f.issued,
            &f.expires,
        ],
    )
    .unwrap();
    fixture
}

fn check<'a>(f: &'a Fixture, timestamp: u64, nonce: [u8; 16]) -> SecurityCheck<'a> {
    SecurityCheck {
        tenant: &f.tenant,
        issuer: ISSUER,
        subject: &f.subject,
        grant_id: GRANT,
        revocation_id: &f.rid,
        issued_at: f.issued,
        not_before: f.issued,
        token_expires_at: f.expires,
        client_id: f.client,
        nonce,
        proof_timestamp_ms: timestamp,
        proof_expires_at_ms: timestamp + 60_000,
    }
}

fn resource_connection(url: &str) -> Client {
    let mut client = connect(url);
    client
        .batch_execute("SET ROLE qauth_test_resource")
        .unwrap();
    client
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn durable_security_state_integration() {
    let url = std::env::var("QAUTH_TEST_DATABASE_URL")
        .expect("QAUTH_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut admin = connect(&url);
    let db_name: String = admin
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        db_name, "qauth_test",
        "refusing to run outside the dedicated test database"
    );
    let exists: bool = admin
        .query_one("SELECT to_regnamespace('qauth_security') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    assert!(
        !exists,
        "use a fresh disposable database; existing schemas are not modified"
    );

    // The test runner uses the disposable database owner for fixtures only.
    // Resource connections are downgraded to a restricted NOLOGIN role.
    admin.batch_execute(SCHEMA_V1).unwrap();
    admin
        .batch_execute(
            "CREATE ROLE qauth_test_resource NOLOGIN;
         GRANT USAGE ON SCHEMA qauth_security TO qauth_test_resource;
         GRANT EXECUTE ON FUNCTION qauth_security.authorize_request(
             text,text,bytea,text,bytea,bigint,bigint,bigint,bytea,bytea,bigint,bigint
         ) TO qauth_test_resource;",
        )
        .unwrap();
    let privileges: bool = admin
        .query_one(
            "SELECT has_table_privilege($1,'qauth_security.proof_nonces','INSERT')
         OR has_table_privilege($1,'qauth_security.issued_tokens','UPDATE')
         OR has_table_privilege($1,'qauth_security.grants','INSERT')",
            &[&RESOURCE_ROLE],
        )
        .unwrap()
        .get(0);
    assert!(!privileges);

    let f = seed(&mut admin, "tenant-concurrency", false);
    let timestamp = clock_ms(&mut admin);
    let nonce = rand::random::<[u8; 16]>();
    let barrier = Arc::new(Barrier::new(2));
    let first = PostgresSecurityState::new(resource_connection(&url));
    let second = PostgresSecurityState::new(resource_connection(&url));
    let (a, b) = std::thread::scope(|scope| {
        let ba = Arc::clone(&barrier);
        let bb = Arc::clone(&barrier);
        let f1 = &f;
        let f2 = &f;
        let ta = scope.spawn(move || {
            ba.wait();
            first
                .check_and_consume(&check(f1, timestamp, nonce))
                .unwrap()
        });
        let tb = scope.spawn(move || {
            bb.wait();
            second
                .check_and_consume(&check(f2, timestamp, nonce))
                .unwrap()
        });
        (ta.join().unwrap(), tb.join().unwrap())
    });
    assert_ne!(a, b, "exactly one worker may consume a proof");

    // A newly connected worker must not lose nonce history.
    let state = PostgresSecurityState::new(resource_connection(&url));
    assert!(!state
        .check_and_consume(&check(&f, timestamp, nonce))
        .unwrap());
    let ts = clock_ms(&mut admin);
    let mut bad = check(&f, ts, rand::random());
    bad.tenant = "another-tenant";
    assert!(!state.check_and_consume(&bad).unwrap());
    let mut bad = check(&f, ts, rand::random());
    bad.grant_id = "ffffffffffffffffffffffffffffffff";
    assert!(!state.check_and_consume(&bad).unwrap());
    let unknown: [u8; 16] = rand::random();
    let mut bad = check(&f, ts, rand::random());
    bad.revocation_id = &unknown;
    assert!(!state.check_and_consume(&bad).unwrap());
    let mut bad = check(&f, ts, rand::random());
    bad.token_expires_at += 1;
    assert!(!state.check_and_consume(&bad).unwrap());
    assert!(!state
        .check_and_consume(&check(&f, ts - 120_000, rand::random()))
        .unwrap());
    assert!(!state
        .check_and_consume(&check(&f, ts + 120_000, rand::random()))
        .unwrap());
    let expired = seed(&mut admin, "tenant-expired", true);
    assert!(!state
        .check_and_consume(&check(&expired, clock_ms(&mut admin), rand::random()))
        .unwrap());

    // Every revocation level must prevent new requests, even with fresh nonces.
    // Isolated fixtures avoid ever re-enabling a revoked record.
    for table in ["issued_tokens", "grants", "clients", "subjects", "scopes"] {
        let revoked = seed(&mut admin, &format!("tenant-revoke-{table}"), false);
        let ts = clock_ms(&mut admin);
        assert!(state
            .check_and_consume(&check(&revoked, ts, rand::random()))
            .unwrap());
        // table names come from the fixed list above, never request input.
        let rows = admin
            .execute(
                &format!(
                    "UPDATE qauth_security.{table} SET active=false WHERE tenant=$1 AND issuer=$2"
                ),
                &[&revoked.tenant, &ISSUER],
            )
            .unwrap();
        assert_eq!(rows, 1);
        assert!(!state
            .check_and_consume(&check(&revoked, clock_ms(&mut admin), rand::random()))
            .unwrap());
    }

    authorization_service_integration(&url, &mut admin);

    // Terminate a disposable resource connection. No fail-open fallback.
    let mut lost = resource_connection(&url);
    let pid: i32 = lost
        .query_one("SELECT pg_backend_pid()", &[])
        .unwrap()
        .get(0);
    let lost_state = PostgresSecurityState::new(lost);
    let terminated: bool = admin
        .query_one("SELECT pg_terminate_backend($1)", &[&pid])
        .unwrap()
        .get(0);
    assert!(terminated);
    assert!(lost_state
        .check_and_consume(&check(&f, clock_ms(&mut admin), rand::random()))
        .is_err());
}

fn authorization_service_integration(url: &str, admin: &mut Client) {
    use qauth::authorization::{
        create_code_exchange_proof, create_session_proof, generate_pkce_verifier, pkce_s256,
        AuthorizationService, CodeExchange, SessionOperation, SessionRequest,
        VerifiedAuthorization, AUTHORIZATION_SCHEMA_V2, SESSION_SCHEMA_V3,
    };
    use qauth::crypto::{EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys};
    use qauth::policy::{EvaluationContext, PolicyEngine};
    use qauth::request::{HybridRequestProof, RequestInput, RequestValidator, TrustedBindings};
    use qauth::token::{QToken, QTokenValidator};

    const TENANT: &str = "tenant-code-flow";
    const AUTH_ISSUER: &str = "https://issuer.example.test/";
    const ENDPOINT: &str = "https://issuer.example.test/token";
    const AUDIENCE: &str = "https://resource.example.test";
    const POLICY: &str = "urn:qauth:policy:integration";
    const APP: &str = "test-app";
    const REDIRECT: &str = "https://client.example.test/callback";
    let subject = b"verified-test-subject";
    let issuer = IssuerSigningKeys::generate();
    let encryption = EncryptionKey::generate();
    let client = IssuerSigningKeys::generate();
    let client_public = IssuerVerifyingKeys::from_bytes(
        &client.ed25519.public_key_bytes(),
        &client.mldsa.public_key_bytes(),
    )
    .unwrap();
    let client_id = client_public.key_id();
    admin.batch_execute(AUTHORIZATION_SCHEMA_V2).unwrap();
    admin.batch_execute(SESSION_SCHEMA_V3).unwrap();
    admin
        .execute(
            "INSERT INTO qauth_security.scopes(tenant,issuer) VALUES($1,$2)",
            &[&TENANT, &AUTH_ISSUER],
        )
        .unwrap();
    admin
        .execute(
            "INSERT INTO qauth_security.subjects(tenant,issuer,subject) VALUES($1,$2,$3)",
            &[&TENANT, &AUTH_ISSUER, &&subject[..]],
        )
        .unwrap();
    admin
        .execute(
            "INSERT INTO qauth_security.clients(tenant,issuer,client_id) VALUES($1,$2,$3)",
            &[&TENANT, &AUTH_ISSUER, &&client_id[..]],
        )
        .unwrap();
    admin.execute(
        "INSERT INTO qauth_security.applications(tenant,issuer,application_id) VALUES($1,$2,$3)",
        &[&TENANT,&AUTH_ISSUER,&APP]).unwrap();
    admin
        .execute(
            "INSERT INTO qauth_security.application_redirects
        (tenant,issuer,application_id,redirect_uri,audience,policy_ref) VALUES($1,$2,$3,$4,$5,$6)",
            &[&TENANT, &AUTH_ISSUER, &APP, &REDIRECT, &AUDIENCE, &POLICY],
        )
        .unwrap();
    admin
        .execute(
            "INSERT INTO qauth_security.enrolled_application_keys
        (tenant,issuer,client_id,application_id) VALUES($1,$2,$3,$4)",
            &[&TENANT, &AUTH_ISSUER, &&client_id[..], &APP],
        )
        .unwrap();

    // The test explicitly supplies a previously verified synthetic identity;
    // this does not represent a real login or production identity provider.
    let service = AuthorizationService::new(
        TENANT,
        AUTH_ISSUER,
        ENDPOINT,
        &issuer,
        &encryption,
        connect(url),
    )
    .unwrap();
    let verifier = generate_pkce_verifier().unwrap();
    let challenge = pkce_s256(&verifier).unwrap();
    let mut verified = VerifiedAuthorization {
        subject,
        application_id: APP,
        redirect_uri: REDIRECT,
        audience: AUDIENCE,
        policy_ref: POLICY,
        client_id,
        code_challenge: &challenge,
    };
    verified.redirect_uri = "https://client.example.test/unregistered";
    assert!(service.issue_code(&verified).is_err());
    verified.redirect_uri = REDIRECT;
    let code = service.issue_code(&verified).unwrap();
    let mut exchange = CodeExchange {
        code: &code,
        verifier: &verifier,
        application_id: APP,
        redirect_uri: REDIRECT,
    };
    // A legitimate client signing an incorrect verifier still cannot exchange.
    let wrong_verifier = generate_pkce_verifier().unwrap();
    exchange.verifier = &wrong_verifier;
    let wrong =
        create_code_exchange_proof(&client, TENANT, AUTH_ISSUER, ENDPOINT, &exchange).unwrap();
    assert!(service.exchange(&exchange, &client_public, &wrong).is_err());
    exchange.verifier = &verifier;
    let proof =
        create_code_exchange_proof(&client, TENANT, AUTH_ISSUER, ENDPOINT, &exchange).unwrap();
    let wrong_key = IssuerSigningKeys::generate();
    let wrong_public = IssuerVerifyingKeys::from_bytes(
        &wrong_key.ed25519.public_key_bytes(),
        &wrong_key.mldsa.public_key_bytes(),
    )
    .unwrap();
    let wrong =
        create_code_exchange_proof(&wrong_key, TENANT, AUTH_ISSUER, ENDPOINT, &exchange).unwrap();
    assert!(service.exchange(&exchange, &wrong_public, &wrong).is_err());
    exchange.redirect_uri = "https://client.example.test/other";
    let wrong =
        create_code_exchange_proof(&client, TENANT, AUTH_ISSUER, ENDPOINT, &exchange).unwrap();
    assert!(service.exchange(&exchange, &client_public, &wrong).is_err());
    exchange.redirect_uri = REDIRECT;

    // Independent issuer workers contend for the same valid code.
    let other_service = AuthorizationService::new(
        TENANT,
        AUTH_ISSUER,
        ENDPOINT,
        &issuer,
        &encryption,
        connect(url),
    )
    .unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let (one, two) = std::thread::scope(|scope| {
        let a = Arc::clone(&barrier);
        let b = Arc::clone(&barrier);
        let service_ref = &service;
        let other_ref = &other_service;
        let exchange_ref = &exchange;
        let key_ref = &client_public;
        let proof_ref = &proof;
        let first = scope.spawn(move || {
            a.wait();
            service_ref.exchange(exchange_ref, key_ref, proof_ref)
        });
        let second = scope.spawn(move || {
            b.wait();
            other_ref.exchange(exchange_ref, key_ref, proof_ref)
        });
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_ne!(
        one.is_ok(),
        two.is_ok(),
        "one code may create exactly one grant"
    );
    let issued = one.or(two).unwrap();
    assert_eq!(issued.expires_in, 600);
    assert!(service.exchange(&exchange, &client_public, &proof).is_err());

    // The token returned by issuance must already be durably registered and
    // accepted by the resource gate, not merely syntactically valid.
    let token = QToken::decode(&issued.access_token).unwrap();
    let claims = token.decrypt_payload(&encryption).unwrap();
    assert_eq!(claims.sub.as_slice(), &subject[..]);
    assert_eq!(claims.cst["grant"].as_str(), Some(issued.grant_id.as_str()));
    let registered: bool = admin
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM qauth_security.issued_tokens
           WHERE tenant=$1 AND issuer=$2 AND revocation_id=$3 AND grant_id=$4)",
            &[&TENANT, &AUTH_ISSUER, &&claims.rid[..], &issued.grant_id],
        )
        .unwrap()
        .get(0);
    assert!(registered);

    let issuer_public = IssuerVerifyingKeys::from_bytes(
        &issuer.ed25519.public_key_bytes(),
        &issuer.mldsa.public_key_bytes(),
    )
    .unwrap();
    let token_validator = QTokenValidator::new(
        issuer_public,
        EncryptionKey::from_bytes(encryption.to_bytes()),
        AUTH_ISSUER.into(),
        AUDIENCE.into(),
    );
    let mut policies = PolicyEngine::new();
    policies
        .load_policy_json(
            r#"{
        "id":"urn:qauth:policy:integration","version":"2026-12-13",
        "issuer":"https://issuer.example.test/",
        "rules":[{"effect":"allow","resources":["projects/*"],"actions":["read"]}]
    }"#,
        )
        .unwrap();
    let state = PostgresSecurityState::new(resource_connection(url));
    let gate = RequestValidator::new(&token_validator, &policies, &state, TENANT).unwrap();
    let input = RequestInput {
        method: "GET",
        target: "https://resource.example.test/projects/1",
        body: None,
    };
    let mut context = EvaluationContext::default();
    context.resource.path = "projects/1".into();
    context.request.action = "read".into();
    let proof = HybridRequestProof::create(&client, &issued.access_token, &input)
        .unwrap()
        .encode();
    assert!(gate
        .authorize(
            &issued.access_token,
            &proof,
            &client_public,
            &input,
            TrustedBindings::default(),
            context.clone()
        )
        .is_ok());
    // Rotate, reject a literal proof replay without destroying the grant,
    // then detect a newly signed reuse of the consumed secret.
    let refresh = SessionRequest {
        refresh_token: &issued.refresh_token,
        application_id: APP,
    };
    let refresh_proof = create_session_proof(
        &client,
        TENANT,
        AUTH_ISSUER,
        ENDPOINT,
        &refresh,
        SessionOperation::Refresh,
    )
    .unwrap();
    let rotated = service
        .refresh(&refresh, &client_public, &refresh_proof)
        .unwrap();
    assert_ne!(
        issued.refresh_token.as_str(),
        rotated.refresh_token.as_str()
    );
    assert_eq!(issued.grant_id, rotated.grant_id);
    assert!(service
        .refresh(&refresh, &client_public, &refresh_proof)
        .is_err());
    let fresh_proof = HybridRequestProof::create(&client, &rotated.access_token, &input)
        .unwrap()
        .encode();
    assert!(gate
        .authorize(
            &rotated.access_token,
            &fresh_proof,
            &client_public,
            &input,
            TrustedBindings::default(),
            context.clone()
        )
        .is_ok());
    let reuse = create_session_proof(
        &client,
        TENANT,
        AUTH_ISSUER,
        ENDPOINT,
        &refresh,
        SessionOperation::Refresh,
    )
    .unwrap();
    assert!(service.refresh(&refresh, &client_public, &reuse).is_err());
    let fresh_proof = HybridRequestProof::create(&client, &rotated.access_token, &input)
        .unwrap()
        .encode();
    assert!(gate
        .authorize(
            &rotated.access_token,
            &fresh_proof,
            &client_public,
            &input,
            TrustedBindings::default(),
            context.clone()
        )
        .is_err());
    let fresh = HybridRequestProof::create(&client, &issued.access_token, &input)
        .unwrap()
        .encode();
    assert!(gate
        .authorize(
            &issued.access_token,
            &fresh,
            &client_public,
            &input,
            TrustedBindings::default(),
            context
        )
        .is_err());

    // Expired code must not create another grant.
    let expired = service.issue_code(&verified).unwrap();
    admin
        .execute(
            "UPDATE qauth_security.authorization_codes SET
           created_at=created_at-120,expires_at=expires_at-120
         WHERE tenant=$1 AND issuer=$2 AND consumed_at IS NULL",
            &[&TENANT, &AUTH_ISSUER],
        )
        .unwrap();
    exchange.code = &expired;
    let proof =
        create_code_exchange_proof(&client, TENANT, AUTH_ISSUER, ENDPOINT, &exchange).unwrap();
    assert!(service.exchange(&exchange, &client_public, &proof).is_err());
    let grants: i64 = admin
        .query_one(
            "SELECT count(*) FROM qauth_security.grants WHERE tenant=$1 AND issuer=$2",
            &[&TENANT, &AUTH_ISSUER],
        )
        .unwrap()
        .get(0);
    assert_eq!(grants, 1);
}
