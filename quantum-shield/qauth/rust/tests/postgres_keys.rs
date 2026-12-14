//! Disposable PostgreSQL test for the issuer key registry (migration 0010).
//! Explicit opt-in only, against a fresh database named qauth_keys_test:
//! QAUTH_KEYS_TEST_DATABASE_URL=... cargo test --features postgres-state \
//!   --test postgres_keys -- --ignored

#![cfg(feature = "postgres-state")]

use postgres::{Client, NoTls};
use qauth::admin::AdminService;
use qauth::postgres_state::MIGRATIONS;

const TENANT: &str = "tenant-keys";
const ISSUER: &str = "https://issuer.example.test/";
const ADMIN: &str = "qauth_test_keys_admin";

fn connect(url: &str) -> Client {
    // NoTls is deliberately test-only; production must use authenticated TLS.
    Client::connect(url, NoTls).expect("disposable PostgreSQL connection")
}

fn admin(url: &str) -> Client {
    let mut c = connect(url);
    c.batch_execute(&format!("SET ROLE {ADMIN}")).unwrap();
    c
}

#[allow(clippy::too_many_arguments)]
fn record(
    db: &mut Client,
    key_id: &str,
    ed: &str,
    not_before: i64,
    sign_until: i64,
    verify_until: i64,
    compromised: bool,
) -> Result<u64, postgres::Error> {
    db.execute(
        "SELECT qauth_security.admin_record_issuer_key($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        &[
            &TENANT,
            &ISSUER,
            &key_id,
            &ed,
            &"mldsa-public",
            &100_i64,
            &not_before,
            &sign_until,
            &verify_until,
            &compromised,
        ],
    )
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn issuer_key_registry_integration() {
    let url = std::env::var("QAUTH_KEYS_TEST_DATABASE_URL")
        .expect("QAUTH_KEYS_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut owner = connect(&url);
    let name: String = owner
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        name, "qauth_keys_test",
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
    owner
        .batch_execute(&format!(
            "CREATE ROLE {ADMIN} NOLOGIN;
             GRANT USAGE ON SCHEMA qauth_security TO {ADMIN};
             GRANT EXECUTE ON FUNCTION qauth_security.admin_create_scope(text,text),
                 qauth_security.admin_record_issuer_key(text,text,text,text,text,bigint,bigint,bigint,bigint,boolean),
                 qauth_security.admin_list_issuer_keys(text,text)
             TO {ADMIN};"
        ))
        .unwrap();
    let mut db = admin(&url);
    AdminService::new(&mut db, TENANT, ISSUER)
        .create_scope()
        .unwrap();
    let k1 = "a".repeat(64);

    record(&mut db, &k1, "ed-1", 1_000, 10_000, 10_900, false).unwrap();
    // Re-recording the same windows is a no-op retirement; shrinking is allowed.
    record(&mut db, &k1, "ed-1", 1_000, 5_000, 5_900, false).unwrap();
    // Windows can never grow back, and public keys never change.
    assert!(record(&mut db, &k1, "ed-1", 1_000, 6_000, 6_900, false).is_err());
    let mut db = admin(&url);
    assert!(record(&mut db, &k1, "ed-OTHER", 1_000, 5_000, 5_900, false).is_err());
    let mut db = admin(&url);
    assert!(record(&mut db, &k1, "ed-1", 999, 5_000, 5_900, false).is_err());
    let mut db = admin(&url);
    // Compromise is sticky.
    record(&mut db, &k1, "ed-1", 1_000, 2_000, 2_000, true).unwrap();
    assert!(record(&mut db, &k1, "ed-1", 1_000, 2_000, 2_000, false).is_err());
    let mut db = admin(&url);
    // Unknown keys cannot be "retired" into existence.
    assert!(record(&mut db, &"b".repeat(64), "ed-2", 1_000, 2_000, 2_000, true).is_err());
    let mut db = admin(&url);
    // Malformed key IDs are refused by the table.
    assert!(record(&mut db, "not-hex", "ed-3", 1_000, 2_000, 2_900, false).is_err());
    let mut db = admin(&url);

    let row = db
        .query_one(
            "SELECT sign_until, verify_until, compromised FROM qauth_security.admin_list_issuer_keys($1,$2)",
            &[&TENANT, &ISSUER],
        )
        .unwrap();
    assert_eq!(
        (
            row.get::<_, i64>(0),
            row.get::<_, i64>(1),
            row.get::<_, bool>(2)
        ),
        (2_000, 2_000, true)
    );
    // No direct table access for the admin role.
    assert!(db
        .execute(
            "UPDATE qauth_security.issuer_keys SET verify_until = 99999",
            &[]
        )
        .is_err());

    let actions: Vec<String> = owner
        .query(
            "SELECT action FROM qauth_security.audit_events WHERE tenant=$1 ORDER BY event_id",
            &[&TENANT],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(
        actions,
        [
            "create_scope",
            "key_generate",
            "key_retire",
            "key_compromise"
        ]
    );
}
