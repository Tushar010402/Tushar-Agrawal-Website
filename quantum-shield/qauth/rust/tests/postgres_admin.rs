//! Disposable PostgreSQL test for the operator control plane (migration 0007).
//! Explicit opt-in only, against a fresh database named qauth_admin_test:
//! QAUTH_ADMIN_TEST_DATABASE_URL=... cargo test --features postgres-state \
//!   --test postgres_admin -- --ignored

#![cfg(feature = "postgres-state")]

use postgres::{Client, NoTls};
use qauth::admin::{AdminService, Withdrawal};
use qauth::authorization::create_enrollment_proof;
use qauth::crypto::{IssuerSigningKeys, IssuerVerifyingKeys};
use qauth::error::QAuthError;
use qauth::postgres_state::MIGRATIONS;

const TENANT: &str = "tenant-admin";
const ISSUER: &str = "https://issuer.example.test/";
const APP: &str = "admin-app";
const REDIRECT: &str = "https://client.example.test/callback";
const AUDIENCE: &str = "https://resource.example.test";
const POLICY: &str = "urn:qauth:admin:read";
const SUBJECT: &[u8] = b"admin-test-subject";
const ADMIN_ROLE: &str = "qauth_test_admin";

fn connect(url: &str) -> Client {
    // NoTls is deliberately test-only; production must use authenticated TLS.
    Client::connect(url, NoTls).expect("disposable PostgreSQL connection")
}

fn admin_connection(url: &str) -> Client {
    let mut c = connect(url);
    c.batch_execute(&format!("SET ROLE {ADMIN_ROLE}")).unwrap();
    c
}

fn public(keys: &IssuerSigningKeys) -> IssuerVerifyingKeys {
    IssuerVerifyingKeys::from_bytes(
        &keys.ed25519.public_key_bytes(),
        &keys.mldsa.public_key_bytes(),
    )
    .unwrap()
}

fn message(e: QAuthError) -> String {
    match e {
        QAuthError::InvalidInput(m) => m,
        other => format!("{other:?}"),
    }
}

fn grant_active(db: &mut Client, grant: &str) -> bool {
    db.query_one(
        "SELECT active FROM qauth_security.grants WHERE tenant=$1 AND issuer=$2 AND grant_id=$3",
        &[&TENANT, &ISSUER, &grant],
    )
    .unwrap()
    .get(0)
}

fn seed_grant(db: &mut Client, client: &[u8; 32], grant: &str) {
    let now: i64 = db
        .query_one(
            "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint",
            &[],
        )
        .unwrap()
        .get(0);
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
            &now,
            &(now + 3600),
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO qauth_security.grant_sessions
         (tenant,issuer,grant_id,application_id,redirect_uri,audience,policy_ref,idle_expires_at)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
        &[
            &TENANT,
            &ISSUER,
            &grant,
            &APP,
            &REDIRECT,
            &AUDIENCE,
            &POLICY,
            &(now + 3600),
        ],
    )
    .unwrap();
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn operator_control_plane_integration() {
    let url = std::env::var("QAUTH_ADMIN_TEST_DATABASE_URL")
        .expect("QAUTH_ADMIN_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut owner = connect(&url);
    let db_name: String = owner
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        db_name, "qauth_admin_test",
        "refusing to run outside the dedicated admin test database"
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
            "CREATE ROLE {ADMIN_ROLE} NOLOGIN;
             GRANT USAGE ON SCHEMA qauth_security TO {ADMIN_ROLE};
             GRANT EXECUTE ON FUNCTION
                 qauth_security.admin_create_scope(text,text),
                 qauth_security.admin_create_subject(text,text,bytea),
                 qauth_security.admin_create_application(text,text,text),
                 qauth_security.admin_add_redirect(text,text,text,text,text,text),
                 qauth_security.admin_enroll_client_key(text,text,text,bytea,bytea,bigint),
                 qauth_security.admin_withdraw(text,text,text,jsonb)
             TO {ADMIN_ROLE};"
        ))
        .unwrap();
    let login: String = owner.query_one("SELECT session_user", &[]).unwrap().get(0);

    let mut db = admin_connection(&url);
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    admin.create_scope().unwrap();
    admin.create_subject(SUBJECT).unwrap();
    admin.create_application(APP).unwrap();
    admin.create_application("second-app").unwrap();
    admin.add_redirect(APP, REDIRECT, AUDIENCE, POLICY).unwrap();

    // Input validation happens in the database, not only in this client.
    for (redirect, audience) in [
        ("https://client.example.test/cb#frag", AUDIENCE),
        ("https://user@client.example.test/cb", AUDIENCE),
        ("http://localhost:8080/cb", AUDIENCE),
        (REDIRECT, "http://resource.example.test"),
    ] {
        let err = admin
            .add_redirect(APP, redirect, audience, POLICY)
            .unwrap_err();
        assert!(message(err).contains("invalid redirect"));
    }
    assert!(admin.create_application("bad app").is_err());
    // Loopback native-app redirects (RFC 8252) are allowed.
    admin
        .add_redirect(APP, "http://127.0.0.1:53682/cb", AUDIENCE, POLICY)
        .unwrap();

    // Enrollment requires a proof of possession for this exact scope/app/key.
    let keys = IssuerSigningKeys::generate();
    let proof = create_enrollment_proof(&keys, TENANT, ISSUER, APP).unwrap();
    let wrong_app = create_enrollment_proof(&keys, TENANT, ISSUER, "second-app").unwrap();
    assert!(admin
        .enroll_client_key(APP, &public(&keys), &wrong_app)
        .is_err());
    let impostor = IssuerSigningKeys::generate();
    assert!(admin
        .enroll_client_key(APP, &public(&impostor), &proof)
        .is_err());
    let key_id = admin
        .enroll_client_key(APP, &public(&keys), &proof)
        .unwrap();
    assert_eq!(key_id, keys.key_id());
    // The same proof is single use.
    assert!(admin
        .enroll_client_key(APP, &public(&keys), &proof)
        .is_err());

    // Withdrawing the key's enrollment revokes its grants in the same
    // transaction, and the key can never be enrolled again.
    seed_grant(&mut owner, &key_id, "0123456789abcdef0123456789abcdef");
    seed_grant(&mut owner, &key_id, "fedcba9876543210fedcba9876543210");
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    admin
        .withdraw(&Withdrawal::Grant("fedcba9876543210fedcba9876543210"))
        .unwrap();
    assert!(!grant_active(
        &mut owner,
        "fedcba9876543210fedcba9876543210"
    ));
    assert!(grant_active(&mut owner, "0123456789abcdef0123456789abcdef"));
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    admin.withdraw(&Withdrawal::ClientKey(key_id)).unwrap();
    assert!(!grant_active(
        &mut owner,
        "0123456789abcdef0123456789abcdef"
    ));
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    let again = create_enrollment_proof(&keys, TENANT, ISSUER, APP).unwrap();
    assert!(admin
        .enroll_client_key(APP, &public(&keys), &again)
        .is_err());
    // A typo or a second withdrawal is an error, not a silent no-op.
    let err = admin.withdraw(&Withdrawal::ClientKey(key_id)).unwrap_err();
    assert!(message(err).contains("no matching active record"));
    assert!(admin
        .withdraw(&Withdrawal::Application("no-such-app"))
        .is_err());

    // Withdrawn applications cannot receive new keys.
    admin
        .withdraw(&Withdrawal::Application("second-app"))
        .unwrap();
    let late = IssuerSigningKeys::generate();
    let late_proof = create_enrollment_proof(&late, TENANT, ISSUER, "second-app").unwrap();
    let err = admin
        .enroll_client_key("second-app", &public(&late), &late_proof)
        .unwrap_err();
    assert!(message(err).contains("application not registered or withdrawn"));
    admin.withdraw(&Withdrawal::Subject(SUBJECT)).unwrap();

    // The admin role has no direct table access.
    let mut direct = admin_connection(&url);
    assert!(direct
        .execute(
            "INSERT INTO qauth_security.applications(tenant,issuer,application_id) VALUES($1,$2,'x')",
            &[&TENANT, &ISSUER]
        )
        .is_err());
    let mut direct = admin_connection(&url);
    assert!(direct
        .query("SELECT * FROM qauth_security.audit_events", &[])
        .is_err());
    let mut direct = admin_connection(&url);
    assert!(direct
        .query(
            "SELECT qauth_security.audit('create_scope',$1,$2,'{}'::jsonb)",
            &[&TENANT, &ISSUER]
        )
        .is_err());

    // Audit: one row per successful change, actor is the login identity
    // (unchanged by SET ROLE), subject identifiers only as digests.
    let rows = owner
        .query(
            "SELECT actor, action, target::text FROM qauth_security.audit_events
             WHERE tenant=$1 AND issuer=$2 ORDER BY event_id",
            &[&TENANT, &ISSUER],
        )
        .unwrap();
    let actions: Vec<String> = rows.iter().map(|r| r.get(1)).collect();
    assert_eq!(
        actions,
        [
            "create_scope",
            "create_subject",
            "create_application",
            "create_application",
            "add_redirect",
            "add_redirect",
            "enroll_client_key",
            "withdraw_grant",
            "withdraw_client_key",
            "withdraw_application",
            "withdraw_subject",
        ]
    );
    for row in &rows {
        assert_eq!(row.get::<_, String>(0), login);
        let target: String = row.get(2);
        assert!(!target.contains("admin-test-subject"));
        assert!(!target.contains(&hex::encode(SUBJECT)));
    }

    // Append-only, even for the schema owner.
    assert!(owner
        .execute("UPDATE qauth_security.audit_events SET actor='x'", &[])
        .is_err());
    assert!(owner
        .execute("DELETE FROM qauth_security.audit_events", &[])
        .is_err());
    assert!(owner
        .batch_execute("TRUNCATE qauth_security.audit_events")
        .is_err());
}
