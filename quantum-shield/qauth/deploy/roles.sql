-- Apply with schema owner AFTER migrations 0001-0012.
-- The database administrator must create qauth_issuer_runtime,
-- qauth_resource_runtime, qauth_retention_runtime, qauth_admin_runtime,
-- qauth_adapter_runtime and qauth_auditor_runtime as distinct NOLOGIN,
-- NOSUPERUSER group roles.
-- Use separate LOGIN roles with only the corresponding group membership.
-- Do not use the migration owner or a superuser for runtime connections.
BEGIN;
GRANT USAGE ON SCHEMA qauth_security TO qauth_issuer_runtime,qauth_resource_runtime;
-- Resource services call only the key-aware gate (0012); the inner
-- authorize_request() is reachable only through it.
GRANT EXECUTE ON FUNCTION qauth_security.authorize_request_keyed(
    text,text,bytea,text,bytea,bigint,bigint,bigint,bytea,bytea,bigint,bigint,text
) TO qauth_resource_runtime;

GRANT SELECT ON qauth_security.scopes,qauth_security.subjects,qauth_security.clients,
    qauth_security.applications,qauth_security.application_redirects,
    qauth_security.enrolled_application_keys TO qauth_issuer_runtime;
-- PostgreSQL row-locking SELECT requires UPDATE privilege on a column.
-- This column has no authorization semantics; registration flags and
-- key/identity/redirect fields remain non-writable by the issuance worker.
GRANT UPDATE(lock_marker) ON qauth_security.scopes,qauth_security.subjects,
    qauth_security.clients,qauth_security.applications,
    qauth_security.application_redirects,qauth_security.enrolled_application_keys
    TO qauth_issuer_runtime;
GRANT SELECT,INSERT ON qauth_security.authorization_codes,qauth_security.grants,
    qauth_security.issued_tokens,qauth_security.grant_sessions,
    qauth_security.refresh_secrets,qauth_security.proof_nonces,
    qauth_security.identity_assertion_replays TO qauth_issuer_runtime;
GRANT UPDATE(consumed_at) ON qauth_security.authorization_codes,
    qauth_security.refresh_secrets TO qauth_issuer_runtime;
GRANT UPDATE(active) ON qauth_security.grants TO qauth_issuer_runtime;
GRANT UPDATE(idle_expires_at) ON qauth_security.grant_sessions TO qauth_issuer_runtime;
-- Retention: EXECUTE only. No table privileges; the function enforces the
-- margin floor, clock check and deletion watermark (migration 0006).
GRANT USAGE ON SCHEMA qauth_security TO qauth_retention_runtime;
GRANT EXECUTE ON FUNCTION qauth_security.purge_expired_state(integer,integer)
    TO qauth_retention_runtime;
-- Operator control plane (migration 0007): audited functions only. No table
-- privileges; the audit table is append-only and not readable by this role.
GRANT USAGE ON SCHEMA qauth_security TO qauth_admin_runtime;
GRANT EXECUTE ON FUNCTION
    qauth_security.admin_create_scope(text,text),
    qauth_security.admin_create_subject(text,text,bytea),
    qauth_security.admin_create_application(text,text,text),
    qauth_security.admin_add_redirect(text,text,text,text,text,text),
    qauth_security.admin_enroll_client_key(text,text,text,bytea,bytea,bigint),
    qauth_security.admin_withdraw(text,text,text,jsonb),
    qauth_security.admin_withdraw_consent(text,text,bytea,text,text,text),
    qauth_security.admin_publish_policy(text,text,text,text,text),
    qauth_security.admin_activate_policy(text,text,text,integer,bytea),
    qauth_security.admin_list_policies(text,text),
    qauth_security.admin_get_policy(text,text,text,integer),
    qauth_security.admin_record_issuer_key(text,text,text,text,text,bigint,bigint,bigint,bigint,boolean),
    qauth_security.admin_list_issuer_keys(text,text),
    qauth_security.admin_restore_fence(bigint,boolean)
    TO qauth_admin_runtime;
-- Auditors: verify and export the hash-chained audit log; nothing else.
GRANT USAGE ON SCHEMA qauth_security TO qauth_auditor_runtime;
GRANT EXECUTE ON FUNCTION qauth_security.audit_verify_chain(),
    qauth_security.audit_export(bigint,integer)
    TO qauth_auditor_runtime;
-- Resource services read only the active policy versions (migration 0009).
GRANT EXECUTE ON FUNCTION qauth_security.active_policies(text,text) TO qauth_resource_runtime;
GRANT EXECUTE ON FUNCTION qauth_security.purge_expired_adapter_state(integer,integer)
    TO qauth_retention_runtime;
-- OIDC identity adapter (migration 0008): transaction, consent and
-- enrollment-ticket functions only. No table privileges.
GRANT USAGE ON SCHEMA qauth_security TO qauth_adapter_runtime;
GRANT EXECUTE ON FUNCTION
    qauth_security.adapter_create_enrollment_ticket(text,text,bytea,text,bytea,bytea,bigint),
    qauth_security.adapter_begin(text,text,bytea,text,text,text,text,bytea,text,text,bytea),
    qauth_security.adapter_login_complete(text,text,bytea,bytea,bigint,boolean),
    qauth_security.adapter_consent(text,text,bytea,boolean),
    qauth_security.adapter_pending_consent(text,text,bytea),
    qauth_security.adapter_fail(text,text,bytea)
    TO qauth_adapter_runtime;
COMMIT;
