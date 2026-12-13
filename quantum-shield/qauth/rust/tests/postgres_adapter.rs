//! Disposable PostgreSQL test for OIDC adapter state (migration 0008).
//! Explicit opt-in only, against a fresh database named qauth_adapter_test:
//! QAUTH_ADAPTER_TEST_DATABASE_URL=... cargo test --features postgres-state \
//!   --test postgres_adapter -- --ignored

#![cfg(feature = "postgres-state")]

use postgres::{Client, NoTls};
use qauth::admin::{oidc_subject, AdminService};
use qauth::authorization::{create_enrollment_proof, verify_enrollment_proof};
use qauth::crypto::{IssuerSigningKeys, IssuerVerifyingKeys};
use qauth::postgres_state::{purge_expired_state, MIGRATIONS};

const TENANT: &str = "tenant-adapter";
const ISSUER: &str = "https://issuer.example.test/";
const APP: &str = "adapter-app";
const REDIRECT: &str = "https://client.example.test/callback";
const AUDIENCE: &str = "https://resource.example.test";
const POLICY: &str = "urn:qauth:adapter:read";
const IDP: &str = "https://idp.example.test/realms/qauth";
const ADAPTER_ROLE: &str = "qauth_test_adapter";
const RETENTION_ROLE: &str = "qauth_test_adapter_retention";

fn connect(url: &str) -> Client {
    // NoTls is deliberately test-only; production must use authenticated TLS.
    Client::connect(url, NoTls).expect("disposable PostgreSQL connection")
}

fn as_role(url: &str, role: &str) -> Client {
    let mut c = connect(url);
    c.batch_execute(&format!("SET ROLE {role}")).unwrap();
    c
}

fn public(keys: &IssuerSigningKeys) -> IssuerVerifyingKeys {
    IssuerVerifyingKeys::from_bytes(
        &keys.ed25519.public_key_bytes(),
        &keys.mldsa.public_key_bytes(),
    )
    .unwrap()
}

fn begin(
    db: &mut Client,
    tx: &[u8; 32],
    redirect: &str,
    client: &[u8; 32],
    state: &str,
    ticket: Option<&[u8; 32]>,
) -> Result<u64, postgres::Error> {
    db.execute(
        "SELECT qauth_security.adapter_begin($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
        &[
            &TENANT,
            &ISSUER,
            &&tx[..],
            &APP,
            &redirect,
            &AUDIENCE,
            &POLICY,
            &&client[..],
            &"A".repeat(43),
            &state,
            &ticket.map(|t| &t[..]),
        ],
    )
}

fn login(db: &mut Client, tx: &[u8; 32], subject: &str, provision: bool) -> Option<bool> {
    db.query_one(
        "SELECT qauth_security.adapter_login_complete($1,$2,$3,$4,$5,$6)",
        &[
            &TENANT,
            &ISSUER,
            &&tx[..],
            &subject.as_bytes(),
            &Some(1_000_i64),
            &provision,
        ],
    )
    .unwrap()
    .get(0)
}

fn consent(
    db: &mut Client,
    tx: &[u8; 32],
    approve: bool,
) -> Result<(bool, Vec<u8>), postgres::Error> {
    db.query_one(
        "SELECT approved, client_id FROM qauth_security.adapter_consent($1,$2,$3,$4)",
        &[&TENANT, &ISSUER, &&tx[..], &approve],
    )
    .map(|r| (r.get(0), r.get(1)))
}

fn ticket(
    db: &mut Client,
    keys: &IssuerSigningKeys,
    digest: &[u8; 32],
) -> Result<u64, postgres::Error> {
    let proof = create_enrollment_proof(keys, TENANT, ISSUER, APP).unwrap();
    let v = verify_enrollment_proof(&public(keys), TENANT, ISSUER, APP, &proof).unwrap();
    db.execute(
        "SELECT qauth_security.adapter_create_enrollment_ticket($1,$2,$3,$4,$5,$6,$7)",
        &[
            &TENANT,
            &ISSUER,
            &&digest[..],
            &APP,
            &&v.key_id[..],
            &&v.nonce[..],
            &v.expires_at_ms,
        ],
    )
}

fn stage(owner: &mut Client, tx: &[u8; 32]) -> String {
    owner
        .query_one(
            "SELECT stage FROM qauth_security.browser_transactions WHERE tx_digest=$1",
            &[&&tx[..]],
        )
        .unwrap()
        .get(0)
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn oidc_adapter_state_integration() {
    let url = std::env::var("QAUTH_ADAPTER_TEST_DATABASE_URL")
        .expect("QAUTH_ADAPTER_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut owner = connect(&url);
    let name: String = owner
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        name, "qauth_adapter_test",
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
            "CREATE ROLE {ADAPTER_ROLE} NOLOGIN;
             GRANT USAGE ON SCHEMA qauth_security TO {ADAPTER_ROLE};
             GRANT EXECUTE ON FUNCTION
                 qauth_security.adapter_create_enrollment_ticket(text,text,bytea,text,bytea,bytea,bigint),
                 qauth_security.adapter_begin(text,text,bytea,text,text,text,text,bytea,text,text,bytea),
                 qauth_security.adapter_login_complete(text,text,bytea,bytea,bigint,boolean),
                 qauth_security.adapter_consent(text,text,bytea,boolean),
                 qauth_security.adapter_pending_consent(text,text,bytea),
                 qauth_security.adapter_fail(text,text,bytea)
             TO {ADAPTER_ROLE};
             CREATE ROLE {RETENTION_ROLE} NOLOGIN;
             GRANT USAGE ON SCHEMA qauth_security TO {RETENTION_ROLE};
             GRANT EXECUTE ON FUNCTION qauth_security.purge_expired_state(integer,integer),
                 qauth_security.purge_expired_adapter_state(integer,integer)
             TO {RETENTION_ROLE};"
        ))
        .unwrap();

    // Registration through the audited control plane.
    let alice = oidc_subject(IDP, "alice");
    let enrolled = IssuerSigningKeys::generate();
    {
        let mut admin = AdminService::new(&mut owner, TENANT, ISSUER);
        admin.create_scope().unwrap();
        admin.create_subject(alice.as_bytes()).unwrap();
        admin.create_application(APP).unwrap();
        admin.add_redirect(APP, REDIRECT, AUDIENCE, POLICY).unwrap();
        let proof = create_enrollment_proof(&enrolled, TENANT, ISSUER, APP).unwrap();
        admin
            .enroll_client_key(APP, &public(&enrolled), &proof)
            .unwrap();
    }
    let key = enrolled.key_id();
    let mut db = as_role(&url, ADAPTER_ROLE);

    // The adapter role cannot touch tables directly.
    assert!(db
        .query("SELECT * FROM qauth_security.browser_transactions", &[])
        .is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);
    assert!(db
        .execute("UPDATE qauth_security.consents SET active=true", &[])
        .is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);

    // begin refuses anything not exactly registered; nothing is stored.
    let unregistered = rand::random::<[u8; 32]>();
    assert!(begin(
        &mut db,
        &[1; 32],
        "https://evil.example.test/cb",
        &key,
        "s",
        None
    )
    .is_err());
    assert!(begin(&mut db, &[1; 32], REDIRECT, &unregistered, "s", None).is_err());
    assert!(begin(&mut db, &[1; 32], REDIRECT, &key, "has space", None).is_err());
    assert!(begin(&mut db, &[1; 32], REDIRECT, &key, "", None).is_err());
    let count: i64 = owner
        .query_one(
            "SELECT count(*) FROM qauth_security.browser_transactions",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(count, 0);

    // First login: consent needed, then granted once.
    begin(&mut db, &[1; 32], REDIRECT, &key, "app-state-1", None).unwrap();
    assert!(
        begin(&mut db, &[1; 32], REDIRECT, &key, "dup", None).is_err(),
        "handle reuse"
    );
    assert_eq!(login(&mut db, &[1; 32], &alice, false), Some(false));
    let pending = db
        .query_one(
            "SELECT application_id, redirect_uri, enrolling FROM qauth_security.adapter_pending_consent($1,$2,$3)",
            &[&TENANT, &ISSUER, &&[1u8; 32][..]],
        )
        .unwrap();
    assert_eq!(pending.get::<_, String>(1), REDIRECT);
    assert!(!pending.get::<_, bool>(2));
    let (approved, client) = consent(&mut db, &[1; 32], true).unwrap();
    assert!(approved && client == key);
    assert_eq!(stage(&mut owner, &[1; 32]), "done");
    let mut db = as_role(&url, ADAPTER_ROLE);
    assert!(
        consent(&mut db, &[1; 32], true).is_err(),
        "consent is one-time"
    );
    let mut db = as_role(&url, ADAPTER_ROLE);
    assert!(db
        .query_one(
            "SELECT qauth_security.adapter_login_complete($1,$2,$3,$4,$5,$6)",
            &[
                &TENANT,
                &ISSUER,
                &&[1u8; 32][..],
                &alice.as_bytes(),
                &None::<i64>,
                &false
            ],
        )
        .is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);

    // Second login: consent remembered.
    begin(&mut db, &[2; 32], REDIRECT, &key, "app-state-2", None).unwrap();
    assert_eq!(login(&mut db, &[2; 32], &alice, false), Some(true));
    assert!(consent(&mut db, &[2; 32], true).unwrap().0);

    // Unknown subject without provisioning: refused and the transaction fails.
    let bob = oidc_subject(IDP, "bob");
    begin(&mut db, &[3; 32], REDIRECT, &key, "s3", None).unwrap();
    assert_eq!(login(&mut db, &[3; 32], &bob, false), None);
    assert_eq!(stage(&mut owner, &[3; 32]), "failed");
    assert!(consent(&mut db, &[3; 32], true).is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);
    // A failed transaction has nothing left to fail.
    let rows = db
        .query(
            "SELECT * FROM qauth_security.adapter_fail($1,$2,$3)",
            &[&TENANT, &ISSUER, &&[3u8; 32][..]],
        )
        .unwrap();
    assert!(rows.is_empty());

    // Just-in-time provisioning (adapter setting) creates and audits bob.
    begin(&mut db, &[4; 32], REDIRECT, &key, "s4", None).unwrap();
    assert_eq!(login(&mut db, &[4; 32], &bob, true), Some(false));
    // Denial: no consent recorded, transaction failed, error returned.
    let (approved, _) = consent(&mut db, &[4; 32], false).unwrap();
    assert!(!approved);
    assert_eq!(stage(&mut owner, &[4; 32]), "failed");
    let bob_consents: i64 = owner
        .query_one(
            "SELECT count(*) FROM qauth_security.consents WHERE subject=$1",
            &[&bob.as_bytes()],
        )
        .unwrap()
        .get(0);
    assert_eq!(bob_consents, 0);

    // Expired transactions are refused at every step.
    begin(&mut db, &[5; 32], REDIRECT, &key, "s5", None).unwrap();
    owner
        .execute(
            "UPDATE qauth_security.browser_transactions
             SET created_at = created_at - 1000, expires_at = expires_at - 1000 WHERE tx_digest=$1",
            &[&&[5u8; 32][..]],
        )
        .unwrap();
    assert!(db
        .query_one(
            "SELECT qauth_security.adapter_login_complete($1,$2,$3,$4,$5,$6)",
            &[
                &TENANT,
                &ISSUER,
                &&[5u8; 32][..],
                &alice.as_bytes(),
                &None::<i64>,
                &false
            ],
        )
        .is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);

    // Self-service enrollment ticket: proof verified, single use, new keys only.
    let device = IssuerSigningKeys::generate();
    let t1 = rand::random::<[u8; 32]>();
    ticket(&mut db, &device, &t1).unwrap();
    // Enrolled keys cannot open tickets.
    assert!(ticket(&mut db, &enrolled, &rand::random()).is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);
    // A ticket only covers its own key.
    assert!(begin(&mut db, &[6; 32], REDIRECT, &unregistered, "s6", Some(&t1)).is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);
    let device_id = device.key_id();
    begin(&mut db, &[6; 32], REDIRECT, &device_id, "s6", Some(&t1)).unwrap();
    // Without the ticket the unenrolled key is refused.
    assert!(begin(&mut db, &[7; 32], REDIRECT, &device_id, "s7", None).is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);
    // Consent is remembered, but enrolling a new device still prompts.
    assert_eq!(login(&mut db, &[6; 32], &alice, false), Some(false));
    let enrolling: bool = db
        .query_one(
            "SELECT enrolling FROM qauth_security.adapter_pending_consent($1,$2,$3)",
            &[&TENANT, &ISSUER, &&[6u8; 32][..]],
        )
        .unwrap()
        .get(0);
    assert!(enrolling);
    let (approved, client) = consent(&mut db, &[6; 32], true).unwrap();
    assert!(approved && client == device_id);
    let active: bool = owner
        .query_one(
            "SELECT active FROM qauth_security.enrolled_application_keys WHERE client_id=$1",
            &[&&device_id[..]],
        )
        .unwrap()
        .get(0);
    assert!(active);
    // The consumed ticket cannot start another transaction.
    assert!(begin(&mut db, &[8; 32], REDIRECT, &device_id, "s8", Some(&t1)).is_err());
    let mut db = as_role(&url, ADAPTER_ROLE);
    // The newly enrolled key now works without a ticket.
    begin(&mut db, &[8; 32], REDIRECT, &device_id, "s8", None).unwrap();

    // Withdrawing consent revokes alice's grants through that registration.
    owner
        .batch_execute(&format!(
            "INSERT INTO qauth_security.grants
               (tenant,issuer,grant_id,subject,client_id,created_at,expires_at)
             VALUES ('{TENANT}','{ISSUER}','0123456789abcdef0123456789abcdef',
                     convert_to('{alice}','UTF8'), decode('{}','hex'),
                     floor(extract(epoch FROM now()))::bigint,
                     floor(extract(epoch FROM now()))::bigint + 3600);
             INSERT INTO qauth_security.grant_sessions
               (tenant,issuer,grant_id,application_id,redirect_uri,audience,policy_ref,idle_expires_at)
             VALUES ('{TENANT}','{ISSUER}','0123456789abcdef0123456789abcdef','{APP}','{REDIRECT}',
                     '{AUDIENCE}','{POLICY}', floor(extract(epoch FROM now()))::bigint + 3600);",
            hex::encode(key)
        ))
        .unwrap();
    {
        let mut admin = AdminService::new(&mut owner, TENANT, ISSUER);
        admin
            .withdraw_consent(alice.as_bytes(), APP, AUDIENCE, POLICY)
            .unwrap();
        assert!(admin
            .withdraw_consent(alice.as_bytes(), APP, AUDIENCE, POLICY)
            .is_err());
    }
    let grant_active: bool = owner
        .query_one(
            "SELECT active FROM qauth_security.grants WHERE grant_id='0123456789abcdef0123456789abcdef'",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(!grant_active);
    // After withdrawal the next login asks again.
    begin(&mut db, &[9; 32], REDIRECT, &key, "s9", None).unwrap();
    assert_eq!(login(&mut db, &[9; 32], &alice, false), Some(false));

    // Audit trail, with subjects only as digests.
    let actions: Vec<String> = owner
        .query(
            "SELECT action FROM qauth_security.audit_events WHERE tenant=$1 ORDER BY event_id",
            &[&TENANT],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    for expected in [
        "grant_consent",
        "provision_subject",
        "deny_consent",
        "self_enroll_client_key",
        "withdraw_consent",
    ] {
        assert!(
            actions.iter().any(|a| a == expected),
            "{expected} not audited"
        );
    }
    let leaked: i64 = owner
        .query_one(
            "SELECT count(*) FROM qauth_security.audit_events WHERE target::text LIKE '%oidc:%'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(leaked, 0);

    // Retention removes expired transactions (with the shared watermark).
    owner
        .execute(
            "UPDATE qauth_security.browser_transactions
             SET created_at = created_at - 90000, expires_at = expires_at - 90000",
            &[],
        )
        .unwrap();
    let mut retention = as_role(&url, RETENTION_ROLE);
    let report = purge_expired_state(&mut retention, 3600, 1000, 5).unwrap();
    // Transactions 1-6, 8 and 9 (the begin for 7 was refused).
    assert_eq!(report.browser_transactions, 8, "{report:?}");
    let left: i64 = owner
        .query_one(
            "SELECT count(*) FROM qauth_security.browser_transactions",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(left, 0);
}
