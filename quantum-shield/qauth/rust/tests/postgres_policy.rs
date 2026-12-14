//! Disposable PostgreSQL test for versioned policies (migration 0009).
//! Explicit opt-in only, against a fresh database named qauth_policy_test:
//! QAUTH_POLICY_TEST_DATABASE_URL=... cargo test --features postgres-state \
//!   --test postgres_policy -- --ignored

#![cfg(feature = "postgres-state")]

use std::time::{Duration, Instant};

use postgres::{Client, NoTls};
use qauth::admin::{AdminService, Withdrawal};
use qauth::policy::{Effect, EvaluationContext};
use qauth::policy_store::{load_active_policies, PolicySnapshot, PolicyStore};
use qauth::postgres_state::MIGRATIONS;

const TENANT: &str = "tenant-policy";
const ISSUER: &str = "https://issuer.example.test/";
const REF: &str = "urn:qauth:policy:demo";
const ADMIN: &str = "qauth_test_policy_admin";
const RESOURCE: &str = "qauth_test_policy_resource";

fn connect(url: &str) -> Client {
    // NoTls is deliberately test-only; production must use authenticated TLS.
    Client::connect(url, NoTls).expect("disposable PostgreSQL connection")
}

fn as_role(url: &str, role: &str) -> Client {
    let mut c = connect(url);
    c.batch_execute(&format!("SET ROLE {role}")).unwrap();
    c
}

fn policy(version: &str, effect: &str) -> String {
    format!(
        r#"{{"id":"{REF}","version":"{version}","issuer":"{ISSUER}","rules":[{{"effect":"{effect}","resources":["demo/*"],"actions":["read"]}}]}}"#
    )
}

fn decision(snapshot: &PolicySnapshot) -> Option<Effect> {
    let mut ctx = EvaluationContext::default();
    ctx.resource.path = "demo/resource".into();
    ctx.request.action = "read".into();
    snapshot.engine.get_policy(REF)?;
    Some(snapshot.engine.evaluate(REF, &ctx).unwrap().effect)
}

fn reload(store: &PolicyStore, url: &str, at: Instant) -> std::sync::Arc<PolicySnapshot> {
    let mut resource = as_role(url, RESOURCE);
    store
        .snapshot_with(at, || load_active_policies(&mut resource, TENANT, ISSUER))
        .unwrap()
}

#[test]
#[ignore = "requires a fresh, disposable PostgreSQL database and explicit opt-in"]
fn versioned_policy_lifecycle_integration() {
    let url = std::env::var("QAUTH_POLICY_TEST_DATABASE_URL")
        .expect("QAUTH_POLICY_TEST_DATABASE_URL must identify a fresh disposable database");
    let mut owner = connect(&url);
    let name: String = owner
        .query_one("SELECT current_database()", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        name, "qauth_policy_test",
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
                 qauth_security.admin_withdraw(text,text,text,jsonb),
                 qauth_security.admin_publish_policy(text,text,text,text,text),
                 qauth_security.admin_activate_policy(text,text,text,integer,bytea),
                 qauth_security.admin_list_policies(text,text),
                 qauth_security.admin_get_policy(text,text,text,integer)
             TO {ADMIN};
             CREATE ROLE {RESOURCE} NOLOGIN;
             GRANT USAGE ON SCHEMA qauth_security TO {RESOURCE};
             GRANT EXECUTE ON FUNCTION qauth_security.active_policies(text,text) TO {RESOURCE};"
        ))
        .unwrap();

    let mut db = as_role(&url, ADMIN);
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    admin.create_scope().unwrap();

    // Semantically invalid documents never reach the database.
    for bad in [
        policy("v0", "allow").replace("\"rules\"", "\"extends\":\"urn:x\",\"rules\""),
        policy("v0", "allow").replace(ISSUER, "https://evil.example/"),
        policy("v0", "allow").replace(REF, "urn:qauth:policy:other"),
        "not json".to_string(),
    ] {
        assert!(admin.publish_policy(REF, &bad).is_err());
    }
    let (v1, sha1) = admin.publish_policy(REF, &policy("v1", "allow")).unwrap();
    let (v2, sha2) = admin.publish_policy(REF, &policy("v2", "deny")).unwrap();
    assert_eq!((v1, v2), (1, 2));
    let listed = admin.list_policies().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|p| p["active"] == false));
    assert_eq!(admin.get_policy(REF, 2).unwrap().1, sha2);

    // Nothing active yet: the policy is unknown to resource services.
    let store = PolicyStore::new(ISSUER, Duration::from_secs(5), Duration::from_secs(30)).unwrap();
    let t0 = Instant::now();
    assert_eq!(decision(&reload(&store, &url, t0)), None);

    // Activation names the reviewed digest; a mismatch is refused.
    assert!(admin.activate_policy(REF, 1, &sha2).is_err());
    assert!(admin.activate_policy(REF, 9, &sha1).is_err());
    admin.activate_policy(REF, 1, &sha1).unwrap();
    let t1 = t0 + Duration::from_secs(10);
    assert_eq!(decision(&reload(&store, &url, t1)), Some(Effect::Allow));

    // Activating v2 tightens access for every live grant at the next refresh.
    admin.activate_policy(REF, 2, &sha2).unwrap();
    let t2 = t1 + Duration::from_secs(10);
    assert_eq!(decision(&reload(&store, &url, t2)), Some(Effect::Deny));
    // Rollback is activation of an earlier version.
    admin.activate_policy(REF, 1, &sha1).unwrap();
    let t3 = t2 + Duration::from_secs(10);
    let snap = reload(&store, &url, t3);
    assert_eq!(decision(&snap), Some(Effect::Allow));
    assert_eq!(snap.loaded, vec![(REF.to_string(), 1)]);

    // A document published around the Rust validator (direct function call)
    // and activated is refused by the resource-side store: denied, not
    // evaluated with an ignored construct.
    let sneaky =
        policy("v3", "allow").replace("\"rules\"", "\"defaults\":{\"effect\":\"allow\"},\"rules\"");
    let v3: i32 = db
        .query_one(
            "SELECT qauth_security.admin_publish_policy($1,$2,$3,$4,$5)",
            &[&TENANT, &ISSUER, &REF, &"v3", &sneaky],
        )
        .unwrap()
        .get(0);
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    let sha3 = admin.get_policy(REF, v3).unwrap().1;
    admin.activate_policy(REF, v3, &sha3).unwrap();
    let t4 = t3 + Duration::from_secs(10);
    let snap = reload(&store, &url, t4);
    assert_eq!(decision(&snap), None);
    assert_eq!(snap.refused, vec![(REF.to_string(), 3)]);

    // Published versions are immutable, even for the owner.
    assert!(owner
        .execute(
            "UPDATE qauth_security.policy_versions SET document = '{}'",
            &[]
        )
        .is_err());
    assert!(owner
        .execute("DELETE FROM qauth_security.policy_versions", &[])
        .is_err());

    // Role boundaries.
    let mut resource = as_role(&url, RESOURCE);
    assert!(resource
        .query("SELECT * FROM qauth_security.policy_versions", &[])
        .is_err());
    let mut resource = as_role(&url, RESOURCE);
    assert!(resource
        .query(
            "SELECT qauth_security.admin_publish_policy($1,$2,$3,$4,$5)",
            &[&TENANT, &ISSUER, &REF, &"x", &policy("x", "allow")]
        )
        .is_err());
    let mut direct = as_role(&url, ADMIN);
    assert!(direct
        .execute(
            "UPDATE qauth_security.policy_activation SET active_version = 2",
            &[]
        )
        .is_err());

    // Audit: publications, activations and the rollback.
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
            "publish_policy",
            "publish_policy",
            "activate_policy",
            "activate_policy",
            "rollback_policy",
            "publish_policy",
            "activate_policy",
        ]
    );

    // A withdrawn scope has no active policies.
    let mut admin = AdminService::new(&mut db, TENANT, ISSUER);
    admin.activate_policy(REF, 1, &sha1).unwrap();
    admin.withdraw(&Withdrawal::Scope).unwrap();
    let t5 = t4 + Duration::from_secs(10);
    assert_eq!(decision(&reload(&store, &url, t5)), None);
}
