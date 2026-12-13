//! Disposable PostgreSQL test for the audit hash chain and restore fencing
//! (migration 0011). Explicit opt-in only, against a fresh database named
//! qauth_audit_test:
//! QAUTH_AUDIT_TEST_DATABASE_URL=... cargo test --features postgres-state \
//!   --test postgres_audit -- --ignored

#![cfg(feature = "postgres-state")]

use postgres::{Client, NoTls};
use qauth::admin::{audit_export, audit_verify, AdminService, Withdrawal};
use qauth::postgres_state::MIGRATIONS;

const TENANT: &str = "tenant-audit";
const ISSUER: &str = "https://issuer.example.test/";
const ADMIN: &str = "qauth_test_audit_admin";
const AUDITOR: &str = "qauth_test_auditor";

fn connect(url: &str) -> Client {
    // NoTls is deliberately test-only; production must use authenticated TLS.
    Client::connect(url, NoTls).expect("disposable PostgreSQL connection")
}

fn as_role(url: &str, role: &str) -> Client {
    let mut c = connect(url);
    c.batch_execute(&format!("SET ROLE {role}")).unwrap();
    c
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn audit_chain_and_restore_fence_integration() {
    let url = std::env::var("QAUTH_AUDIT_TEST_DATABASE_URL")
        .expect("QAUTH_AUDIT_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut owner = connect(&url);
    let name: String = owner
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        name, "qauth_audit_test",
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
                 qauth_security.admin_create_application(text,text,text),
                 qauth_security.admin_withdraw(text,text,text,jsonb),
                 qauth_security.admin_restore_fence(bigint,boolean)
             TO {ADMIN};
             CREATE ROLE {AUDITOR} NOLOGIN;
             GRANT USAGE ON SCHEMA qauth_security TO {AUDITOR};
             GRANT EXECUTE ON FUNCTION qauth_security.audit_verify_chain(),
                 qauth_security.audit_export(bigint,integer) TO {AUDITOR};"
        ))
        .unwrap();

    // Many audited operations, then an intact chain.
    let mut db = as_role(&url, ADMIN);
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    admin.create_scope().unwrap();
    for i in 0..25 {
        admin.create_application(&format!("app-{i}")).unwrap();
    }
    admin.withdraw(&Withdrawal::Application("app-3")).unwrap();
    let mut auditor = as_role(&url, AUDITOR);
    let status = audit_verify(&mut auditor).unwrap();
    assert_eq!(status.first_bad_event_id, None);
    assert_eq!(status.events, 27);
    assert_eq!(status.head_sha256.len(), 64);

    // Export is chained: each event's prev hash is the previous row hash.
    let events = audit_export(&mut auditor, 0, 10_000).unwrap();
    assert_eq!(events.len(), 27);
    for pair in events.windows(2) {
        assert_eq!(pair[1]["prev_sha256"], pair[0]["row_sha256"]);
    }
    assert_eq!(
        events[26]["row_sha256"],
        serde_json::json!(status.head_sha256)
    );
    let page = audit_export(&mut auditor, 20, 3).unwrap();
    assert_eq!(page.len(), 3);
    assert_eq!(page[0]["event_id"], 21);

    // Role boundaries: auditors cannot read tables or administer; admins
    // cannot export or verify.
    let mut auditor = as_role(&url, AUDITOR);
    assert!(auditor
        .query("SELECT * FROM qauth_security.audit_events", &[])
        .is_err());
    let mut auditor = as_role(&url, AUDITOR);
    assert!(auditor
        .query(
            "SELECT qauth_security.admin_create_scope('x','https://x.example/')",
            &[]
        )
        .is_err());
    let mut db = as_role(&url, ADMIN);
    assert!(audit_export(&mut db, 0, 10).is_err());
    let mut db = as_role(&url, ADMIN);
    assert!(audit_verify(&mut db).is_err());

    // Tampering (requires dropping the append-only protection) is detected
    // at the exact event; restoring the value restores the chain.
    owner
        .batch_execute(
            "ALTER TABLE qauth_security.audit_events DISABLE TRIGGER audit_append_only_row;
             UPDATE qauth_security.audit_events SET target = '{\"application_id\":\"evil\"}'
               WHERE event_id = 10;",
        )
        .unwrap();
    let mut auditor = as_role(&url, AUDITOR);
    assert_eq!(
        audit_verify(&mut auditor).unwrap().first_bad_event_id,
        Some(10)
    );
    owner
        .batch_execute(
            "UPDATE qauth_security.audit_events SET target = '{\"application_id\":\"app-8\"}'
               WHERE event_id = 10;",
        )
        .unwrap();
    assert_eq!(audit_verify(&mut auditor).unwrap().first_bad_event_id, None);
    // Removing the newest event is detected through the chain head.
    owner
        .batch_execute(
            "DELETE FROM qauth_security.audit_events WHERE event_id = 27;
             ALTER TABLE qauth_security.audit_events ENABLE TRIGGER audit_append_only_row;",
        )
        .unwrap();
    assert_eq!(
        audit_verify(&mut auditor).unwrap().first_bad_event_id,
        Some(27)
    );
    // Deliberate repair for the rest of the test: re-point the head (owner only).
    owner
        .batch_execute(
            "UPDATE qauth_security.audit_chain_head
             SET last_event_id = 26,
                 last_sha256 = (SELECT row_sha256 FROM qauth_security.audit_events WHERE event_id = 26);",
        )
        .unwrap();
    assert_eq!(audit_verify(&mut auditor).unwrap().first_bad_event_id, None);

    // Restore fence: replay records from before the restore are refused,
    // every grant is revoked on request, and the fence is audited.
    let client: [u8; 32] = rand::random();
    owner
        .batch_execute(&format!(
            "INSERT INTO qauth_security.subjects(tenant,issuer,subject) VALUES('{TENANT}','{ISSUER}','\\x7375');
             INSERT INTO qauth_security.clients(tenant,issuer,client_id) VALUES('{TENANT}','{ISSUER}',decode('{}','hex'));
             INSERT INTO qauth_security.grants(tenant,issuer,grant_id,subject,client_id,created_at,expires_at)
               VALUES('{TENANT}','{ISSUER}','0123456789abcdef0123456789abcdef','\\x7375',decode('{}','hex'),1,9999999999);",
            hex::encode(client),
            hex::encode(client)
        ))
        .unwrap();
    let mut db = as_role(&url, ADMIN);
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    assert!(
        admin.restore_fence(4_000_000_000, true).is_err(),
        "future restore point"
    );
    let revoked = admin.restore_fence(1_000, true).unwrap();
    assert_eq!(revoked, 1);
    let grant_active: bool = owner
        .query_one("SELECT active FROM qauth_security.grants", &[])
        .unwrap()
        .get(0);
    assert!(!grant_active);
    let now_ms: i64 = owner
        .query_one(
            "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint",
            &[],
        )
        .unwrap()
        .get(0);
    // A proof that would still be fresh right now is refused (its replay
    // record may have been lost with the restore) ...
    let inserted = owner
        .execute(
            "INSERT INTO qauth_security.proof_nonces(tenant,issuer,client_id,nonce,expires_at_ms)
             VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
            &[
                &TENANT,
                &ISSUER,
                &&client[..],
                &&[1u8; 16][..],
                &(now_ms + 60_000),
            ],
        )
        .unwrap();
    assert_eq!(inserted, 0);
    // ... while proofs created after the fence window are accepted.
    let inserted = owner
        .execute(
            "INSERT INTO qauth_security.proof_nonces(tenant,issuer,client_id,nonce,expires_at_ms)
             VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
            &[
                &TENANT,
                &ISSUER,
                &&client[..],
                &&[2u8; 16][..],
                &(now_ms + 180_000),
            ],
        )
        .unwrap();
    assert_eq!(inserted, 1);
    let mut auditor = as_role(&url, AUDITOR);
    let tail = audit_export(&mut auditor, 26, 10).unwrap();
    assert_eq!(tail.last().unwrap()["action"], "restore_fence");
    assert_eq!(audit_verify(&mut auditor).unwrap().first_bad_event_id, None);
}
