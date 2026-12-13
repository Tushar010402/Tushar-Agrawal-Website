-- Registration/enrollment control plane and append-only audit. Apply after 0006.
--
-- There is no HTTP administration surface. Operators call these functions
-- through qauth-admin as a login role whose only membership is
-- qauth_admin_runtime (EXECUTE only; see deploy/roles.sql). Database
-- authentication (verified TLS + credentials) is the operator authentication;
-- the audit actor is session_user, which SET ROLE cannot change.
-- Revocation is one-way (0005 forbids reactivation); withdrawal of an
-- application, redirect or key revokes its grants through the 0003 triggers.
BEGIN;

CREATE TABLE qauth_security.audit_events (
    event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    recorded_at_ms bigint NOT NULL CHECK (recorded_at_ms >= 0),
    actor text NOT NULL CHECK (length(actor) BETWEEN 1 AND 128),
    action text NOT NULL CHECK (action ~ '^[a-z_]{1,64}$'),
    tenant text NOT NULL,
    issuer text NOT NULL,
    target jsonb NOT NULL
);
CREATE INDEX audit_events_scope_idx ON qauth_security.audit_events (tenant, issuer, event_id);
REVOKE ALL ON qauth_security.audit_events FROM PUBLIC;

CREATE FUNCTION qauth_security.audit_append_only()
RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    RAISE EXCEPTION 'audit events are append-only';
END;
$$;
CREATE TRIGGER audit_append_only_row
BEFORE UPDATE OR DELETE ON qauth_security.audit_events
FOR EACH ROW EXECUTE FUNCTION qauth_security.audit_append_only();
CREATE TRIGGER audit_append_only_truncate
BEFORE TRUNCATE ON qauth_security.audit_events
FOR EACH STATEMENT EXECUTE FUNCTION qauth_security.audit_append_only();

-- Internal helper; not granted to any runtime role.
CREATE FUNCTION qauth_security.audit(
    p_action text, p_tenant text, p_issuer text, p_target jsonb
) RETURNS void
LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
    INSERT INTO qauth_security.audit_events(recorded_at_ms, actor, action, tenant, issuer, target)
    VALUES (floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint,
            session_user, p_action, p_tenant, p_issuer, p_target);
$$;

-- Shared validators. Exact-match registration values; no wildcards.
CREATE FUNCTION qauth_security.valid_https(p_value text, p_max integer)
RETURNS boolean LANGUAGE sql IMMUTABLE
SET search_path = pg_catalog AS $$
    SELECT p_value IS NOT NULL AND length(p_value) BETWEEN 9 AND p_max
       AND p_value ~ '^https://[A-Za-z0-9.-]+(:[0-9]{1,5})?(/[^\s#]*)?$'
       AND position('@' IN p_value) = 0;
$$;
CREATE FUNCTION qauth_security.valid_redirect(p_value text)
RETURNS boolean LANGUAGE sql IMMUTABLE
SET search_path = pg_catalog AS $$
    -- HTTPS, or RFC 8252 loopback IP redirects for native apps.
    SELECT qauth_security.valid_https(p_value, 2048)
        OR (p_value IS NOT NULL AND length(p_value) <= 2048
            AND p_value ~ '^http://(127\.0\.0\.1|\[::1\]):[0-9]{1,5}(/[^\s#@]*)?$');
$$;

CREATE FUNCTION qauth_security.admin_create_scope(p_tenant text, p_issuer text)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    IF p_tenant IS NULL OR p_tenant !~ '^[A-Za-z0-9._:-]{1,128}$'
        OR NOT qauth_security.valid_https(p_issuer, 512) THEN
        RAISE EXCEPTION 'invalid tenant or issuer';
    END IF;
    INSERT INTO qauth_security.scopes(tenant, issuer) VALUES (p_tenant, p_issuer);
    PERFORM qauth_security.audit('create_scope', p_tenant, p_issuer, '{}'::jsonb);
END;
$$;

CREATE FUNCTION qauth_security.admin_create_subject(
    p_tenant text, p_issuer text, p_subject bytea
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    INSERT INTO qauth_security.subjects(tenant, issuer, subject)
    VALUES (p_tenant, p_issuer, p_subject);
    -- Audit a digest, not the subject identifier itself.
    PERFORM qauth_security.audit('create_subject', p_tenant, p_issuer,
        jsonb_build_object('subject_sha256', encode(sha256(p_subject), 'hex')));
END;
$$;

CREATE FUNCTION qauth_security.admin_create_application(
    p_tenant text, p_issuer text, p_application text
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    IF p_application IS NULL OR p_application !~ '^[A-Za-z0-9._~-]{1,128}$' THEN
        RAISE EXCEPTION 'invalid application id';
    END IF;
    INSERT INTO qauth_security.applications(tenant, issuer, application_id)
    VALUES (p_tenant, p_issuer, p_application);
    PERFORM qauth_security.audit('create_application', p_tenant, p_issuer,
        jsonb_build_object('application_id', p_application));
END;
$$;

CREATE FUNCTION qauth_security.admin_add_redirect(
    p_tenant text, p_issuer text, p_application text,
    p_redirect text, p_audience text, p_policy text
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    IF NOT qauth_security.valid_redirect(p_redirect)
        OR NOT qauth_security.valid_https(p_audience, 512)
        OR p_policy IS NULL OR length(p_policy) > 512
        OR p_policy !~ '^[A-Za-z0-9._:/-]+$' THEN
        RAISE EXCEPTION 'invalid redirect, audience or policy reference';
    END IF;
    INSERT INTO qauth_security.application_redirects
        (tenant, issuer, application_id, redirect_uri, audience, policy_ref)
    VALUES (p_tenant, p_issuer, p_application, p_redirect, p_audience, p_policy);
    PERFORM qauth_security.audit('add_redirect', p_tenant, p_issuer,
        jsonb_build_object('application_id', p_application, 'redirect_uri', p_redirect,
                           'audience', p_audience, 'policy_ref', p_policy));
END;
$$;

-- Called by qauth-admin only AFTER it verified the client's hybrid
-- proof of possession (purpose QAuth/key-enrollment/v3). The proof nonce is
-- consumed here, in the enrollment transaction, so a proof cannot be reused.
-- A key ID that was ever enrolled (even if later withdrawn) cannot be enrolled
-- again: register a new key instead.
CREATE FUNCTION qauth_security.admin_enroll_client_key(
    p_tenant text, p_issuer text, p_application text,
    p_client bytea, p_nonce bytea, p_proof_expires_ms bigint
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_now_ms bigint;
    v_inserted bigint;
BEGIN
    IF octet_length(p_client) <> 32 OR octet_length(p_nonce) <> 16 OR p_proof_expires_ms IS NULL THEN
        RAISE EXCEPTION 'invalid enrollment request';
    END IF;
    v_now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint;
    IF v_now_ms > p_proof_expires_ms OR p_proof_expires_ms > v_now_ms + 120000 THEN
        RAISE EXCEPTION 'enrollment proof expired';
    END IF;
    PERFORM 1 FROM qauth_security.applications
    WHERE tenant = p_tenant AND issuer = p_issuer AND application_id = p_application AND active
    FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'application not registered or withdrawn';
    END IF;
    INSERT INTO qauth_security.clients(tenant, issuer, client_id)
    VALUES (p_tenant, p_issuer, p_client);
    INSERT INTO qauth_security.proof_nonces(tenant, issuer, client_id, nonce, expires_at_ms)
    VALUES (p_tenant, p_issuer, p_client, p_nonce, p_proof_expires_ms)
    ON CONFLICT DO NOTHING;
    GET DIAGNOSTICS v_inserted = ROW_COUNT;
    IF v_inserted <> 1 THEN
        RAISE EXCEPTION 'enrollment proof replayed or purged';
    END IF;
    INSERT INTO qauth_security.enrolled_application_keys(tenant, issuer, client_id, application_id)
    VALUES (p_tenant, p_issuer, p_client, p_application);
    PERFORM qauth_security.audit('enroll_client_key', p_tenant, p_issuer,
        jsonb_build_object('application_id', p_application, 'key_id', encode(p_client, 'hex')));
END;
$$;

-- One-way withdrawals. Each raises if nothing active matched, so an operator
-- typo is visible instead of silently auditing a no-op.
CREATE FUNCTION qauth_security.admin_withdraw(
    p_kind text, p_tenant text, p_issuer text, p_key jsonb
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_count bigint;
BEGIN
    CASE p_kind
    WHEN 'scope' THEN
        UPDATE qauth_security.scopes SET active = false
        WHERE tenant = p_tenant AND issuer = p_issuer AND active;
    WHEN 'subject' THEN
        UPDATE qauth_security.subjects SET active = false
        WHERE tenant = p_tenant AND issuer = p_issuer AND active
          AND subject = decode(p_key->>'subject_hex', 'hex');
    WHEN 'client' THEN
        UPDATE qauth_security.clients SET active = false
        WHERE tenant = p_tenant AND issuer = p_issuer AND active
          AND client_id = decode(p_key->>'key_id', 'hex');
    WHEN 'application' THEN
        UPDATE qauth_security.applications SET active = false
        WHERE tenant = p_tenant AND issuer = p_issuer AND active
          AND application_id = p_key->>'application_id';
    WHEN 'redirect' THEN
        UPDATE qauth_security.application_redirects SET active = false
        WHERE tenant = p_tenant AND issuer = p_issuer AND active
          AND application_id = p_key->>'application_id'
          AND redirect_uri = p_key->>'redirect_uri'
          AND audience = p_key->>'audience'
          AND policy_ref = p_key->>'policy_ref';
    WHEN 'client_key' THEN
        UPDATE qauth_security.enrolled_application_keys SET active = false
        WHERE tenant = p_tenant AND issuer = p_issuer AND active
          AND client_id = decode(p_key->>'key_id', 'hex');
    WHEN 'grant' THEN
        UPDATE qauth_security.grants SET active = false
        WHERE tenant = p_tenant AND issuer = p_issuer AND active
          AND grant_id = p_key->>'grant_id';
    ELSE
        RAISE EXCEPTION 'unknown withdrawal kind';
    END CASE;
    GET DIAGNOSTICS v_count = ROW_COUNT;
    IF v_count <> 1 THEN
        RAISE EXCEPTION 'no matching active record';
    END IF;
    PERFORM qauth_security.audit('withdraw_' || p_kind, p_tenant, p_issuer,
        CASE WHEN p_kind = 'subject'
             THEN jsonb_build_object('subject_sha256',
                    encode(sha256(decode(p_key->>'subject_hex', 'hex')), 'hex'))
             ELSE p_key END);
END;
$$;

REVOKE ALL ON FUNCTION qauth_security.audit_append_only() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.audit(text, text, text, jsonb) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.valid_https(text, integer) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.valid_redirect(text) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_create_scope(text, text) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_create_subject(text, text, bytea) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_create_application(text, text, text) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_add_redirect(text, text, text, text, text, text) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_enroll_client_key(text, text, text, bytea, bytea, bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_withdraw(text, text, text, jsonb) FROM PUBLIC;
COMMIT;
