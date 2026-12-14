//! Disposable PostgreSQL concurrency test: racing duplicate code exchanges,
//! identity-assertion replays and refreshes from independent connections.
//! Explicit opt-in only, against a fresh database named qauth_race_test:
//! QAUTH_RACE_TEST_DATABASE_URL=... cargo test --features postgres-state \
//!   --test postgres_concurrency -- --ignored

#![cfg(feature = "postgres-state")]

use std::sync::{Arc, Barrier};

use postgres::{Client, NoTls};
use qauth::admin::AdminService;
use qauth::authorization::{
    create_code_exchange_proof, create_enrollment_proof, create_session_proof,
    generate_pkce_verifier, pkce_s256, sign_identity_assertion, AuthorizationService, CodeExchange,
    IdentityAssertion, SessionOperation, SessionRequest, VerifiedAuthorization,
};
use qauth::crypto::{EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys};
use qauth::postgres_state::MIGRATIONS;

const TENANT: &str = "tenant-race";
const ISSUER: &str = "https://issuer.example.test/";
const ENDPOINT: &str = "https://issuer.example.test/v3/token";
const APP: &str = "race-app";
const REDIRECT: &str = "https://client.example.test/cb";
const AUDIENCE: &str = "https://resource.example.test";
const POLICY: &str = "urn:qauth:race:read";
const SUBJECT: &[u8] = b"race-subject";
const RACERS: usize = 8;

fn connect(url: &str) -> Client {
    // NoTls is deliberately test-only; production must use authenticated TLS.
    Client::connect(url, NoTls).expect("disposable PostgreSQL connection")
}

fn public(keys: &IssuerSigningKeys) -> IssuerVerifyingKeys {
    IssuerVerifyingKeys::from_bytes(
        &keys.ed25519.public_key_bytes(),
        &keys.mldsa.public_key_bytes(),
    )
    .unwrap()
}

/// Run `work` on RACERS threads released together; count successes.
fn race<F>(url: &str, work: F) -> usize
where
    F: Fn(Client) -> bool + Sync,
{
    let barrier = Arc::new(Barrier::new(RACERS));
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..RACERS)
            .map(|_| {
                let barrier = barrier.clone();
                let client = connect(url);
                let work = &work;
                scope.spawn(move || {
                    barrier.wait();
                    work(client)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count()
    })
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn concurrent_duplicates_have_exactly_one_winner() {
    let url = std::env::var("QAUTH_RACE_TEST_DATABASE_URL")
        .expect("QAUTH_RACE_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut owner = connect(&url);
    let name: String = owner
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        name, "qauth_race_test",
        "refusing to run outside the dedicated database"
    );
    let exists: bool = owner
        .query_one("SELECT to_regnamespace('qauth_security') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    assert!(!exists, "use a fresh disposable database");
    for (_, sql) in MIGRATIONS {
        owner.batch_execute(sql).unwrap();
    }
    let client_keys = IssuerSigningKeys::generate();
    {
        let mut admin = AdminService::new(&mut owner, TENANT, ISSUER);
        admin.create_scope().unwrap();
        admin.create_subject(SUBJECT).unwrap();
        admin.create_application(APP).unwrap();
        admin.add_redirect(APP, REDIRECT, AUDIENCE, POLICY).unwrap();
        let proof = create_enrollment_proof(&client_keys, TENANT, ISSUER, APP).unwrap();
        admin
            .enroll_client_key(APP, &public(&client_keys), &proof)
            .unwrap();
    }
    let signing = IssuerSigningKeys::generate();
    let encryption = EncryptionKey::generate();
    let enc = encryption.to_bytes();
    let service = |c: Client| {
        AuthorizationService::new(TENANT, ISSUER, ENDPOINT, &signing, &encryption, c).unwrap()
    };

    // 1. One authorization code, eight simultaneous exchanges.
    let verifier = generate_pkce_verifier().unwrap();
    let challenge = pkce_s256(&verifier).unwrap();
    let code = service(connect(&url))
        .issue_code(&VerifiedAuthorization {
            subject: SUBJECT,
            application_id: APP,
            redirect_uri: REDIRECT,
            audience: AUDIENCE,
            policy_ref: POLICY,
            client_id: client_keys.key_id(),
            code_challenge: &challenge,
        })
        .unwrap();
    let exchange = CodeExchange {
        code: &code,
        verifier: &verifier,
        application_id: APP,
        redirect_uri: REDIRECT,
    };
    let refresh_secret = std::sync::Mutex::new(None);
    let winners = race(&url, |c| {
        let local = EncryptionKey::from_bytes(enc);
        let auth =
            AuthorizationService::new(TENANT, ISSUER, ENDPOINT, &signing, &local, c).unwrap();
        let proof =
            create_code_exchange_proof(&client_keys, TENANT, ISSUER, ENDPOINT, &exchange).unwrap();
        match auth.exchange(&exchange, &public(&client_keys), &proof) {
            Ok(issued) => {
                *refresh_secret.lock().unwrap() = Some(issued.refresh_token.to_string());
                true
            },
            Err(_) => false,
        }
    });
    assert_eq!(winners, 1, "a code must be exchanged exactly once");
    let refresh = refresh_secret.into_inner().unwrap().unwrap();

    // 2. One identity assertion, eight simultaneous submissions.
    let adapter = IssuerSigningKeys::generate();
    let now = chrono::Utc::now().timestamp();
    let claims = IdentityAssertion {
        adapter: "race-adapter".into(),
        issuer: ISSUER.into(),
        tenant: TENANT.into(),
        subject: String::from_utf8(SUBJECT.to_vec()).unwrap(),
        application_id: APP.into(),
        redirect_uri: REDIRECT.into(),
        audience: AUDIENCE.into(),
        policy_ref: POLICY.into(),
        client_id: hex::encode(client_keys.key_id()),
        code_challenge: challenge.clone(),
        assertion_id: hex::encode(rand::random::<[u8; 16]>()),
        issued_at: now - 1,
        expires_at: now + 60,
    };
    let assertion = sign_identity_assertion(&adapter, &claims).unwrap();
    let adapter_public = public(&adapter);
    let winners = race(&url, |c| {
        let local = EncryptionKey::from_bytes(enc);
        let auth =
            AuthorizationService::new(TENANT, ISSUER, ENDPOINT, &signing, &local, c).unwrap();
        auth.issue_code_from_assertion(&assertion, "race-adapter", &adapter_public)
            .is_ok()
    });
    assert_eq!(
        winners, 1,
        "an identity assertion must be consumed exactly once"
    );

    // 3. One refresh secret, eight simultaneous refreshes (each with its own
    //    fresh proof). Exactly one rotates; the others present a consumed
    //    secret, which is reuse: the whole grant must end up revoked.
    let request = SessionRequest {
        refresh_token: &refresh,
        application_id: APP,
    };
    let rotated = std::sync::Mutex::new(None);
    let winners = race(&url, |c| {
        let local = EncryptionKey::from_bytes(enc);
        let auth =
            AuthorizationService::new(TENANT, ISSUER, ENDPOINT, &signing, &local, c).unwrap();
        let proof = create_session_proof(
            &client_keys,
            TENANT,
            ISSUER,
            ENDPOINT,
            &request,
            SessionOperation::Refresh,
        )
        .unwrap();
        match auth.refresh(&request, &public(&client_keys), &proof) {
            Ok(issued) => {
                *rotated.lock().unwrap() = Some(issued.refresh_token.to_string());
                true
            },
            Err(_) => false,
        }
    });
    assert_eq!(winners, 1, "a refresh secret must rotate exactly once");
    let grants: Vec<bool> = owner
        .query(
            "SELECT active FROM qauth_security.grants WHERE tenant=$1",
            &[&TENANT],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(grants, vec![false], "concurrent reuse revokes the grant");
    // The winner's new secret is useless on a revoked grant.
    let next = rotated.into_inner().unwrap().unwrap();
    let next_request = SessionRequest {
        refresh_token: &next,
        application_id: APP,
    };
    let proof = create_session_proof(
        &client_keys,
        TENANT,
        ISSUER,
        ENDPOINT,
        &next_request,
        SessionOperation::Refresh,
    )
    .unwrap();
    assert!(service(connect(&url))
        .refresh(&next_request, &public(&client_keys), &proof)
        .is_err());
}
