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
    let value: i64 = db.query_one(
        "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint",
        &[],
    ).unwrap().get(0);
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
    db.execute("INSERT INTO qauth_security.scopes(tenant,issuer) VALUES($1,$2)",
        &[&f.tenant, &ISSUER]).unwrap();
    db.execute("INSERT INTO qauth_security.subjects(tenant,issuer,subject) VALUES($1,$2,$3)",
        &[&f.tenant, &ISSUER, &f.subject]).unwrap();
    db.execute("INSERT INTO qauth_security.clients(tenant,issuer,client_id) VALUES($1,$2,$3)",
        &[&f.tenant, &ISSUER, &&f.client[..]]).unwrap();
    db.execute(
        "INSERT INTO qauth_security.grants
         (tenant,issuer,grant_id,subject,client_id,created_at,expires_at)
         VALUES($1,$2,$3,$4,$5,$6,$7)",
        &[&f.tenant,&ISSUER,&GRANT,&f.subject,&&f.client[..],&(now-3600),&(now+7200)],
    ).unwrap();
    db.execute(
        "INSERT INTO qauth_security.issued_tokens
         (tenant,issuer,revocation_id,grant_id,issued_at,not_before,expires_at)
         VALUES($1,$2,$3,$4,$5,$5,$6)",
        &[&f.tenant,&ISSUER,&&f.rid[..],&GRANT,&f.issued,&f.expires],
    ).unwrap();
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
    client.batch_execute("SET ROLE qauth_test_resource").unwrap();
    client
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn durable_security_state_integration() {
    let url = std::env::var("QAUTH_TEST_DATABASE_URL")
        .expect("QAUTH_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut admin = connect(&url);
    let db_name: String = admin.query_one("SELECT current_database()", &[]).unwrap().get(0);
    assert_eq!(db_name, "qauth_test", "refusing to run outside the dedicated test database");
    let exists: bool = admin.query_one(
        "SELECT to_regnamespace('qauth_security') IS NOT NULL", &[],
    ).unwrap().get(0);
    assert!(!exists, "use a fresh disposable database; existing schemas are not modified");

    // The test runner uses the disposable database owner for fixtures only.
    // Resource connections are downgraded to a restricted NOLOGIN role.
    admin.batch_execute(SCHEMA_V1).unwrap();
    admin.batch_execute(
        "CREATE ROLE qauth_test_resource NOLOGIN;
         GRANT USAGE ON SCHEMA qauth_security TO qauth_test_resource;
         GRANT EXECUTE ON FUNCTION qauth_security.authorize_request(
             text,text,bytea,text,bytea,bigint,bigint,bigint,bytea,bytea,bigint,bigint
         ) TO qauth_test_resource;",
    ).unwrap();
    let privileges: bool = admin.query_one(
        "SELECT has_table_privilege($1,'qauth_security.proof_nonces','INSERT')
         OR has_table_privilege($1,'qauth_security.issued_tokens','UPDATE')
         OR has_table_privilege($1,'qauth_security.grants','INSERT')",
        &[&RESOURCE_ROLE],
    ).unwrap().get(0);
    assert!(!privileges);

    let f = seed(&mut admin, "tenant-concurrency", false);
    let timestamp = clock_ms(&mut admin);
    let nonce = rand::random::<[u8; 16]>();
    let barrier = Arc::new(Barrier::new(2));
    let first = PostgresSecurityState::new(resource_connection(&url));
    let second = PostgresSecurityState::new(resource_connection(&url));
    let (a,b) = std::thread::scope(|scope| {
        let ba = Arc::clone(&barrier);
        let bb = Arc::clone(&barrier);
        let f1 = &f;
        let f2 = &f;
        let ta = scope.spawn(move || {
            ba.wait();
            first.check_and_consume(&check(f1,timestamp,nonce)).unwrap()
        });
        let tb = scope.spawn(move || {
            bb.wait();
            second.check_and_consume(&check(f2,timestamp,nonce)).unwrap()
        });
        (ta.join().unwrap(),tb.join().unwrap())
    });
    assert_ne!(a,b,"exactly one worker may consume a proof");

    // A newly connected worker must not lose nonce history.
    let state = PostgresSecurityState::new(resource_connection(&url));
    assert!(!state.check_and_consume(&check(&f,timestamp,nonce)).unwrap());
    let ts = clock_ms(&mut admin);
    let mut bad = check(&f,ts,rand::random());
    bad.tenant = "another-tenant";
    assert!(!state.check_and_consume(&bad).unwrap());
    let mut bad = check(&f,ts,rand::random());
    bad.grant_id = "ffffffffffffffffffffffffffffffff";
    assert!(!state.check_and_consume(&bad).unwrap());
    let unknown: [u8;16] = rand::random();
    let mut bad = check(&f,ts,rand::random());
    bad.revocation_id = &unknown;
    assert!(!state.check_and_consume(&bad).unwrap());
    let mut bad = check(&f,ts,rand::random());
    bad.token_expires_at += 1;
    assert!(!state.check_and_consume(&bad).unwrap());
    assert!(!state.check_and_consume(&check(&f,ts-120_000,rand::random())).unwrap());
    assert!(!state.check_and_consume(&check(&f,ts+120_000,rand::random())).unwrap());
    let expired = seed(&mut admin,"tenant-expired",true);
    assert!(!state.check_and_consume(&check(&expired,clock_ms(&mut admin),rand::random())).unwrap());

    // Every revocation level must prevent new requests, even with fresh nonces.
    // Isolated fixtures avoid ever re-enabling a revoked record.
    for table in ["issued_tokens","grants","clients","subjects","scopes"] {
        let revoked = seed(&mut admin,&format!("tenant-revoke-{table}"),false);
        let ts = clock_ms(&mut admin);
        assert!(state.check_and_consume(&check(&revoked,ts,rand::random())).unwrap());
        // table names come from the fixed list above, never request input.
        let rows = admin.execute(
            &format!("UPDATE qauth_security.{table} SET active=false WHERE tenant=$1 AND issuer=$2"),
            &[&revoked.tenant,&ISSUER],
        ).unwrap();
        assert_eq!(rows,1);
        assert!(!state.check_and_consume(&check(&revoked,clock_ms(&mut admin),rand::random())).unwrap());
    }

    // Terminate a disposable resource connection. No fail-open fallback.
    let mut lost = resource_connection(&url);
    let pid: i32 = lost.query_one("SELECT pg_backend_pid()",&[]).unwrap().get(0);
    let lost_state = PostgresSecurityState::new(lost);
    let terminated: bool = admin.query_one("SELECT pg_terminate_backend($1)",&[&pid]).unwrap().get(0);
    assert!(terminated);
    assert!(lost_state.check_and_consume(&check(&f,clock_ms(&mut admin),rand::random())).is_err());
}
