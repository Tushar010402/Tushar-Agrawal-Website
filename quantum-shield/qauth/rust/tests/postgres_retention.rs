//! Disposable PostgreSQL test for bounded retention (migration 0006).
//! Explicit opt-in only, against a fresh database named qauth_retention_test:
//! QAUTH_RETENTION_TEST_DATABASE_URL=... cargo test --features postgres-state \
//!   --test postgres_retention -- --ignored

#![cfg(feature = "postgres-state")]

use postgres::{Client, NoTls};
use qauth::postgres_state::{
    purge_expired_state, PostgresSecurityState, MIGRATIONS, MIN_RETENTION_MARGIN_SECONDS,
};
use qauth::request::{RequestSecurityState, SecurityCheck};

const TENANT: &str = "tenant-retention";
const ISSUER: &str = "https://issuer.example.test";
const APP: &str = "retention-app";
const REDIRECT: &str = "https://client.example.test/cb";
const AUDIENCE: &str = "https://resource.example.test";
const POLICY: &str = "urn:qauth:test:retention";
const SUBJECT: &[u8] = b"retention-subject";
const RETENTION_ROLE: &str = "qauth_test_retention";
const RESOURCE_ROLE: &str = "qauth_test_retention_resource";
const HOUR: i64 = 3600;

fn connect(url: &str) -> Client {
    // NoTls is deliberately test-only; production must use authenticated TLS.
    Client::connect(url, NoTls).expect("disposable PostgreSQL connection")
}

fn now_ms(db: &mut Client) -> i64 {
    db.query_one(
        "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint",
        &[],
    )
    .unwrap()
    .get(0)
}

fn count(db: &mut Client, table: &str) -> i64 {
    db.query_one(&format!("SELECT count(*) FROM qauth_security.{table}"), &[])
        .unwrap()
        .get(0)
}

fn insert_nonce(db: &mut Client, client: &[u8; 32], expires_at_ms: i64) -> u64 {
    let nonce: [u8; 16] = rand::random();
    db.execute(
        "INSERT INTO qauth_security.proof_nonces(tenant,issuer,client_id,nonce,expires_at_ms)
         VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
        &[&TENANT, &ISSUER, &&client[..], &&nonce[..], &expires_at_ms],
    )
    .unwrap()
}

fn insert_assertion(db: &mut Client, expires_at: i64) -> u64 {
    let adapter: [u8; 32] = rand::random();
    let id: [u8; 16] = rand::random();
    db.execute(
        "INSERT INTO qauth_security.identity_assertion_replays
         (tenant,issuer,adapter_id,assertion_id,expires_at) VALUES($1,$2,$3,$4,$5)
         ON CONFLICT DO NOTHING",
        &[&TENANT, &ISSUER, &&adapter[..], &&id[..], &expires_at],
    )
    .unwrap()
}

fn insert_code(db: &mut Client, client: &[u8; 32], created_at: i64) {
    let digest: [u8; 32] = rand::random();
    let challenge: [u8; 32] = rand::random();
    db.execute(
        "INSERT INTO qauth_security.authorization_codes
         (tenant,issuer,code_digest,application_id,redirect_uri,audience,policy_ref,
          subject,client_id,challenge,created_at,expires_at)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
        &[
            &TENANT,
            &ISSUER,
            &&digest[..],
            &APP,
            &REDIRECT,
            &AUDIENCE,
            &POLICY,
            &SUBJECT,
            &&client[..],
            &&challenge[..],
            &created_at,
            &(created_at + 60),
        ],
    )
    .unwrap();
}

/// A grant with one session, one consumed and one current refresh secret and
/// one access token. Returns the token's revocation ID.
fn insert_grant(
    db: &mut Client,
    client: &[u8; 32],
    grant: &str,
    created: i64,
    expires: i64,
    token_iat: i64,
    token_exp: i64,
) -> [u8; 16] {
    db.execute(
        "INSERT INTO qauth_security.grants
         (tenant,issuer,grant_id,subject,client_id,created_at,expires_at)
         VALUES($1,$2,$3,$4,$5,$6,$7)",
        &[
            &TENANT,
            &ISSUER,
            &grant,
            &SUBJECT,
            &&client[..],
            &created,
            &expires,
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO qauth_security.grant_sessions
         (tenant,issuer,grant_id,application_id,redirect_uri,audience,policy_ref,idle_expires_at)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
        &[
            &TENANT, &ISSUER, &grant, &APP, &REDIRECT, &AUDIENCE, &POLICY, &expires,
        ],
    )
    .unwrap();
    for consumed in [Some(created + 1), None] {
        let digest: [u8; 32] = rand::random();
        db.execute(
            "INSERT INTO qauth_security.refresh_secrets
             (tenant,issuer,secret_digest,grant_id,issued_at,expires_at,consumed_at)
             VALUES($1,$2,$3,$4,$5,$6,$7)",
            &[
                &TENANT,
                &ISSUER,
                &&digest[..],
                &grant,
                &created,
                &expires,
                &consumed,
            ],
        )
        .unwrap();
    }
    let rid: [u8; 16] = rand::random();
    db.execute(
        "INSERT INTO qauth_security.issued_tokens
         (tenant,issuer,revocation_id,grant_id,issued_at,not_before,expires_at)
         VALUES($1,$2,$3,$4,$5,$5,$6)",
        &[&TENANT, &ISSUER, &&rid[..], &grant, &token_iat, &token_exp],
    )
    .unwrap();
    rid
}

fn role_connection(url: &str, role: &str) -> Client {
    let mut client = connect(url);
    client.batch_execute(&format!("SET ROLE {role}")).unwrap();
    client
}

fn live_check(rid: &[u8; 16], client: [u8; 32], now_s: i64, ts: u64) -> SecurityCheck<'_> {
    SecurityCheck {
        tenant: TENANT,
        issuer: ISSUER,
        subject: SUBJECT,
        grant_id: "cccccccccccccccccccccccccccccccc",
        revocation_id: rid,
        issued_at: now_s - 60,
        not_before: now_s - 60,
        token_expires_at: now_s + 540,
        client_id: client,
        nonce: rand::random(),
        proof_timestamp_ms: ts,
        proof_expires_at_ms: ts + 60_000,
        issuer_key_id: [0x5a; 32],
    }
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn bounded_retention_integration() {
    let url = std::env::var("QAUTH_RETENTION_TEST_DATABASE_URL")
        .expect("QAUTH_RETENTION_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut admin = connect(&url);
    let db_name: String = admin
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        db_name, "qauth_retention_test",
        "refusing to run outside the dedicated retention test database"
    );
    let exists: bool = admin
        .query_one("SELECT to_regnamespace('qauth_security') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    assert!(!exists, "use a fresh disposable database");
    for (_, sql) in MIGRATIONS {
        admin.batch_execute(sql).unwrap();
    }
    admin
        .batch_execute(&format!(
            "CREATE ROLE {RETENTION_ROLE} NOLOGIN;
             GRANT USAGE ON SCHEMA qauth_security TO {RETENTION_ROLE};
             GRANT EXECUTE ON FUNCTION qauth_security.purge_expired_state(integer,integer),
                 qauth_security.purge_expired_adapter_state(integer,integer)
                 TO {RETENTION_ROLE};
             CREATE ROLE {RESOURCE_ROLE} NOLOGIN;
             GRANT USAGE ON SCHEMA qauth_security TO {RESOURCE_ROLE};
             GRANT EXECUTE ON FUNCTION qauth_security.authorize_request_keyed(
                 text,text,bytea,text,bytea,bigint,bigint,bigint,bytea,bytea,bigint,bigint,text
             ) TO {RESOURCE_ROLE};"
        ))
        .unwrap();

    // Registration fixture.
    let client: [u8; 32] = rand::random();
    admin
        .batch_execute(&format!(
            "INSERT INTO qauth_security.scopes(tenant,issuer) VALUES('{TENANT}','{ISSUER}');
             INSERT INTO qauth_security.subjects(tenant,issuer,subject)
                 VALUES('{TENANT}','{ISSUER}',convert_to('retention-subject','UTF8'));
             INSERT INTO qauth_security.applications(tenant,issuer,application_id)
                 VALUES('{TENANT}','{ISSUER}','{APP}');
             INSERT INTO qauth_security.application_redirects
                 (tenant,issuer,application_id,redirect_uri,audience,policy_ref)
                 VALUES('{TENANT}','{ISSUER}','{APP}','{REDIRECT}','{AUDIENCE}','{POLICY}');"
        ))
        .unwrap();
    admin
        .execute(
            "INSERT INTO qauth_security.clients(tenant,issuer,client_id) VALUES($1,$2,$3)",
            &[&TENANT, &ISSUER, &&client[..]],
        )
        .unwrap();
    admin
        .execute(
            "INSERT INTO qauth_security.enrolled_application_keys
             (tenant,issuer,client_id,application_id) VALUES($1,$2,$3,$4)",
            &[&TENANT, &ISSUER, &&client[..], &APP],
        )
        .unwrap();

    let now = now_ms(&mut admin);
    let now_s = now / 1000;
    let margin = MIN_RETENTION_MARGIN_SECONDS;

    // Old (past cutoff) and recent (inside the margin) replay state.
    assert_eq!(insert_nonce(&mut admin, &client, now - 3 * HOUR * 1000), 1);
    assert_eq!(insert_nonce(&mut admin, &client, now - 10 * 60 * 1000), 1);
    assert_eq!(insert_nonce(&mut admin, &client, now + 60_000), 1);
    assert_eq!(insert_assertion(&mut admin, now_s - 3 * HOUR), 1);
    assert_eq!(insert_assertion(&mut admin, now_s - 600), 1);
    insert_code(&mut admin, &client, now_s - 3 * HOUR);
    insert_code(&mut admin, &client, now_s - 600);

    // Grant A: absolute expiry long past -> removed with all dependents.
    insert_grant(
        &mut admin,
        &client,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        now_s - 40 * 24 * HOUR,
        now_s - 10 * 24 * HOUR,
        now_s - 11 * 24 * HOUR,
        now_s - 11 * 24 * HOUR + 600,
    );
    // Grant B: live grant with an old expired token -> grant, session and
    // refresh secrets (reuse detection) stay; only the expired token goes.
    insert_grant(
        &mut admin,
        &client,
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        now_s - 5 * HOUR,
        now_s + 20 * 24 * HOUR,
        now_s - 5 * HOUR,
        now_s - 5 * HOUR + 600,
    );
    // Grant C: live grant with a live token -> untouched and still usable.
    let live_rid = insert_grant(
        &mut admin,
        &client,
        "cccccccccccccccccccccccccccccccc",
        now_s - 60,
        now_s + 20 * 24 * HOUR,
        now_s - 60,
        now_s + 540,
    );

    // The margin floor is enforced by the database itself.
    let mut retention = role_connection(&url, RETENTION_ROLE);
    assert!(retention
        .query(
            "SELECT * FROM qauth_security.purge_expired_state($1,$2)",
            &[&60i32, &100i32]
        )
        .is_err());
    assert!(purge_expired_state(&mut retention, 60, 100, 4).is_err());

    // The retention role can purge but cannot read or change state directly.
    let mut retention = role_connection(&url, RETENTION_ROLE);
    assert!(retention
        .query("SELECT count(*) FROM qauth_security.proof_nonces", &[])
        .is_err());
    let mut retention = role_connection(&url, RETENTION_ROLE);
    assert!(retention
        .execute("DELETE FROM qauth_security.grants", &[])
        .is_err());
    let mut retention = role_connection(&url, RETENTION_ROLE);
    assert!(retention
        .execute(
            "UPDATE qauth_security.retention_state SET purged_before_ms = 0",
            &[]
        )
        .is_err());

    // Small batches: several passes, then a pass that deletes nothing.
    let mut retention = role_connection(&url, RETENTION_ROLE);
    let report = purge_expired_state(&mut retention, margin, 1, 50).unwrap();
    assert!(report.passes >= 2, "batch limit must bound each pass");
    assert_eq!(report.proof_nonces, 1);
    assert_eq!(report.identity_assertion_replays, 1);
    assert_eq!(report.authorization_codes, 1);
    assert_eq!(report.grants, 1);
    assert_eq!(report.grant_sessions, 1);
    assert_eq!(report.refresh_secrets, 2);
    // Grant A's token is removed with the grant or on its own; grant B's
    // expired token is removed on its own. Grant C's token stays.
    assert_eq!(report.issued_tokens, 2);

    assert_eq!(count(&mut admin, "proof_nonces"), 2);
    assert_eq!(count(&mut admin, "identity_assertion_replays"), 1);
    assert_eq!(count(&mut admin, "authorization_codes"), 1);
    assert_eq!(count(&mut admin, "grants"), 2);
    assert_eq!(count(&mut admin, "grant_sessions"), 2);
    assert_eq!(count(&mut admin, "refresh_secrets"), 4);
    assert_eq!(count(&mut admin, "issued_tokens"), 1);

    let watermark: i64 = admin
        .query_one(
            "SELECT purged_before_ms FROM qauth_security.retention_state",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(watermark >= now - i64::from(margin) * 1000);

    // Replay records older than the watermark are discarded on insert, so
    // callers see 0 rows and deny. Newer records are still accepted.
    assert_eq!(insert_nonce(&mut admin, &client, watermark - 1), 0);
    assert_eq!(insert_nonce(&mut admin, &client, watermark + 60_000), 1);
    assert_eq!(insert_assertion(&mut admin, watermark / 1000 - 1), 0);
    assert_eq!(insert_assertion(&mut admin, watermark / 1000 + HOUR), 1);

    // The live token still authorizes with a fresh proof.
    let resource = PostgresSecurityState::new(role_connection(&url, RESOURCE_ROLE));
    let ts = u64::try_from(now_ms(&mut admin)).unwrap();
    assert!(resource
        .check_and_consume(&live_check(&live_rid, client, now_s, ts))
        .unwrap());

    // Simulate a database clock stepped back after a purge: raise the
    // watermark past the proof's expiry. A proof the clock still considers
    // fresh must be denied, because its replay record could have been purged.
    let raised_watermark = now_ms(&mut admin) + 10 * 60 * 1000;
    admin
        .execute(
            "UPDATE qauth_security.retention_state SET purged_before_ms = $1",
            &[&(raised_watermark)],
        )
        .unwrap();
    let ts = u64::try_from(now_ms(&mut admin)).unwrap();
    assert!(!resource
        .check_and_consume(&live_check(&live_rid, client, now_s, ts))
        .unwrap());

    // A purge refuses to run when the clock is behind an earlier purge.
    let future_clock = now_ms(&mut admin) + 24 * HOUR * 1000;
    admin
        .execute(
            "UPDATE qauth_security.retention_state SET clock_high_water_ms = $1",
            &[&future_clock],
        )
        .unwrap();
    let mut retention = role_connection(&url, RETENTION_ROLE);
    assert!(purge_expired_state(&mut retention, margin, 100, 4).is_err());
    assert_eq!(count(&mut admin, "grants"), 2);
}
