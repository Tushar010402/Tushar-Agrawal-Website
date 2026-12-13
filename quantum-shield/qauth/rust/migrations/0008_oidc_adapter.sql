-- OIDC identity adapter state: browser authorization transactions, remembered
-- consent and self-service client-key enrollment tickets. Apply after 0007.
--
-- The adapter (qauth-oidc-adapter) connects as a login role whose only
-- membership is qauth_adapter_runtime (EXECUTE on the adapter_* functions).
-- Raw browser handles, OIDC state/nonce/PKCE values and enrollment tickets
-- are never stored: the adapter derives them from a server secret and stores
-- only SHA-256 digests. Every transition happens under a row lock and moves a
-- transaction forward exactly once (login -> consent -> done | failed).
BEGIN;

CREATE TABLE qauth_security.browser_transactions (
    tenant text NOT NULL,
    issuer text NOT NULL,
    tx_digest bytea NOT NULL CHECK (octet_length(tx_digest) = 32),
    application_id text NOT NULL,
    redirect_uri text NOT NULL,
    audience text NOT NULL,
    policy_ref text NOT NULL,
    client_id bytea NOT NULL CHECK (octet_length(client_id) = 32),
    code_challenge text NOT NULL CHECK (code_challenge ~ '^[A-Za-z0-9_-]{43}$'),
    app_state text NOT NULL CHECK (length(app_state) BETWEEN 1 AND 512),
    ticket_digest bytea CHECK (ticket_digest IS NULL OR octet_length(ticket_digest) = 32),
    created_at bigint NOT NULL,
    expires_at bigint NOT NULL CHECK (expires_at > created_at AND expires_at - created_at <= 600),
    stage text NOT NULL CHECK (stage IN ('login', 'consent', 'done', 'failed')),
    subject bytea,
    auth_time bigint,
    PRIMARY KEY (tenant, issuer, tx_digest),
    FOREIGN KEY (tenant, issuer, application_id, redirect_uri, audience, policy_ref)
        REFERENCES qauth_security.application_redirects
);
CREATE INDEX browser_transactions_expiry_idx ON qauth_security.browser_transactions (expires_at);

CREATE TABLE qauth_security.consents (
    tenant text NOT NULL,
    issuer text NOT NULL,
    subject bytea NOT NULL,
    application_id text NOT NULL,
    audience text NOT NULL,
    policy_ref text NOT NULL,
    granted_at bigint NOT NULL,
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer, subject, application_id, audience, policy_ref),
    FOREIGN KEY (tenant, issuer, subject) REFERENCES qauth_security.subjects,
    FOREIGN KEY (tenant, issuer, application_id) REFERENCES qauth_security.applications
);

CREATE TABLE qauth_security.pending_enrollments (
    tenant text NOT NULL,
    issuer text NOT NULL,
    ticket_digest bytea NOT NULL CHECK (octet_length(ticket_digest) = 32),
    application_id text NOT NULL,
    client_id bytea NOT NULL CHECK (octet_length(client_id) = 32),
    proof_nonce bytea NOT NULL CHECK (octet_length(proof_nonce) = 16),
    proof_expires_ms bigint NOT NULL,
    created_at bigint NOT NULL,
    expires_at bigint NOT NULL CHECK (expires_at > created_at AND expires_at - created_at <= 600),
    consumed_at bigint,
    PRIMARY KEY (tenant, issuer, ticket_digest),
    -- One enrollment proof can open at most one ticket.
    UNIQUE (tenant, issuer, client_id, proof_nonce),
    FOREIGN KEY (tenant, issuer, application_id) REFERENCES qauth_security.applications
);
CREATE INDEX pending_enrollments_expiry_idx ON qauth_security.pending_enrollments (expires_at);
REVOKE ALL ON qauth_security.browser_transactions, qauth_security.consents,
    qauth_security.pending_enrollments FROM PUBLIC;

CREATE FUNCTION qauth_security.now_s() RETURNS bigint
LANGUAGE sql VOLATILE SET search_path = pg_catalog AS $$
    SELECT floor(extract(epoch FROM clock_timestamp()))::bigint;
$$;

-- Called only after the adapter verified the client's hybrid enrollment
-- proof (purpose QAuth/key-enrollment/v3). The proof nonce is recorded here
-- (unique per key), and proofs older than the retention watermark are refused.
CREATE FUNCTION qauth_security.adapter_create_enrollment_ticket(
    p_tenant text, p_issuer text, p_ticket bytea, p_application text,
    p_client bytea, p_nonce bytea, p_proof_expires_ms bigint
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_now_ms bigint := floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint;
BEGIN
    IF p_proof_expires_ms IS NULL OR v_now_ms > p_proof_expires_ms
        OR p_proof_expires_ms > v_now_ms + 120000
        OR p_proof_expires_ms < (SELECT purged_before_ms FROM qauth_security.retention_state) THEN
        RAISE EXCEPTION 'enrollment proof expired';
    END IF;
    PERFORM 1 FROM qauth_security.applications
    WHERE tenant = p_tenant AND issuer = p_issuer AND application_id = p_application AND active
    FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'application not registered or withdrawn';
    END IF;
    IF EXISTS (SELECT 1 FROM qauth_security.clients
               WHERE tenant = p_tenant AND issuer = p_issuer AND client_id = p_client) THEN
        RAISE EXCEPTION 'client key already registered';
    END IF;
    INSERT INTO qauth_security.pending_enrollments
        (tenant, issuer, ticket_digest, application_id, client_id, proof_nonce,
         proof_expires_ms, created_at, expires_at)
    VALUES (p_tenant, p_issuer, p_ticket, p_application, p_client, p_nonce,
            p_proof_expires_ms, v_now_ms / 1000, v_now_ms / 1000 + 600);
END;
$$;

-- Start a browser transaction. Refuses (raises) unless the exact redirect
-- registration and application are active and the client key is either an
-- active enrollment for the application or covered by a fresh, unconsumed
-- enrollment ticket for a not-yet-registered key. The adapter must not
-- redirect anywhere when this raises.
CREATE FUNCTION qauth_security.adapter_begin(
    p_tenant text, p_issuer text, p_tx bytea, p_application text, p_redirect text,
    p_audience text, p_policy text, p_client bytea, p_challenge text, p_app_state text,
    p_ticket bytea
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_now bigint := qauth_security.now_s();
BEGIN
    PERFORM 1
    FROM qauth_security.application_redirects r
    JOIN qauth_security.applications a USING (tenant, issuer, application_id)
    JOIN qauth_security.scopes s USING (tenant, issuer)
    WHERE r.tenant = p_tenant AND r.issuer = p_issuer AND r.application_id = p_application
      AND r.redirect_uri = p_redirect AND r.audience = p_audience AND r.policy_ref = p_policy
      AND r.active AND a.active AND s.active
    FOR SHARE OF r, a, s;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'unregistered application, redirect, audience or policy';
    END IF;
    IF p_app_state IS NULL OR p_app_state !~ '^[\x21-\x7e]+$' THEN
        RAISE EXCEPTION 'invalid state parameter';
    END IF;
    IF p_ticket IS NULL THEN
        PERFORM 1
        FROM qauth_security.enrolled_application_keys k
        JOIN qauth_security.clients c USING (tenant, issuer, client_id)
        WHERE k.tenant = p_tenant AND k.issuer = p_issuer AND k.client_id = p_client
          AND k.application_id = p_application AND k.active AND c.active;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'client key not enrolled for this application';
        END IF;
    ELSE
        PERFORM 1 FROM qauth_security.pending_enrollments
        WHERE tenant = p_tenant AND issuer = p_issuer AND ticket_digest = p_ticket
          AND application_id = p_application AND client_id = p_client
          AND consumed_at IS NULL AND expires_at > v_now;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'enrollment ticket invalid, used or expired';
        END IF;
    END IF;
    INSERT INTO qauth_security.browser_transactions
        (tenant, issuer, tx_digest, application_id, redirect_uri, audience, policy_ref,
         client_id, code_challenge, app_state, ticket_digest, created_at, expires_at, stage)
    VALUES (p_tenant, p_issuer, p_tx, p_application, p_redirect, p_audience, p_policy,
            p_client, p_challenge, p_app_state, p_ticket, v_now, v_now + 600, 'login');
END;
$$;

-- Record the verified OIDC subject. Returns true when an active consent for
-- this exact application/audience/policy already exists and no new key is
-- being enrolled (no prompt needed).
-- Unknown subjects are refused unless p_provision (adapter JIT setting) is
-- true, in which case the subject is created and audited.
CREATE FUNCTION qauth_security.adapter_login_complete(
    p_tenant text, p_issuer text, p_tx bytea, p_subject bytea, p_auth_time bigint,
    p_provision boolean
) RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    t qauth_security.browser_transactions%ROWTYPE;
    v_active boolean;
BEGIN
    SELECT * INTO t FROM qauth_security.browser_transactions
    WHERE tenant = p_tenant AND issuer = p_issuer AND tx_digest = p_tx
    FOR UPDATE;
    IF NOT FOUND OR t.stage <> 'login' OR t.expires_at <= qauth_security.now_s() THEN
        RAISE EXCEPTION 'authorization transaction invalid, used or expired';
    END IF;
    SELECT active INTO v_active FROM qauth_security.subjects
    WHERE tenant = p_tenant AND issuer = p_issuer AND subject = p_subject
    FOR SHARE;
    IF NOT FOUND THEN
        IF NOT coalesce(p_provision, false) THEN
            UPDATE qauth_security.browser_transactions SET stage = 'failed'
            WHERE tenant = p_tenant AND issuer = p_issuer AND tx_digest = p_tx;
            RETURN NULL;
        END IF;
        INSERT INTO qauth_security.subjects(tenant, issuer, subject)
        VALUES (p_tenant, p_issuer, p_subject);
        PERFORM qauth_security.audit('provision_subject', p_tenant, p_issuer,
            jsonb_build_object('subject_sha256', encode(sha256(p_subject), 'hex')));
    ELSIF NOT v_active THEN
        UPDATE qauth_security.browser_transactions SET stage = 'failed'
        WHERE tenant = p_tenant AND issuer = p_issuer AND tx_digest = p_tx;
        RETURN NULL;
    END IF;
    UPDATE qauth_security.browser_transactions
    SET stage = 'consent', subject = p_subject, auth_time = p_auth_time
    WHERE tenant = p_tenant AND issuer = p_issuer AND tx_digest = p_tx;
    -- Registering a new device key always needs an explicit approval, even
    -- when consent for the application is remembered.
    RETURN t.ticket_digest IS NULL AND EXISTS (
        SELECT 1 FROM qauth_security.consents
        WHERE tenant = p_tenant AND issuer = p_issuer AND subject = p_subject
          AND application_id = t.application_id AND audience = t.audience
          AND policy_ref = t.policy_ref AND active);
END;
$$;

-- Approve or deny. Approval records/renews consent (audited), enrolls a
-- ticketed key (audited) and returns the transaction for the assertion.
-- Denial marks the transaction failed (audited) and returns it so the
-- adapter can send error=access_denied to the registered redirect.
CREATE FUNCTION qauth_security.adapter_consent(
    p_tenant text, p_issuer text, p_tx bytea, p_approve boolean
) RETURNS TABLE (
    application_id text, redirect_uri text, audience text, policy_ref text,
    client_id bytea, code_challenge text, app_state text, subject bytea, approved boolean
) LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    t qauth_security.browser_transactions%ROWTYPE;
    v_now bigint := qauth_security.now_s();
    v_ticket qauth_security.pending_enrollments%ROWTYPE;
    v_digest text;
BEGIN
    SELECT * INTO t FROM qauth_security.browser_transactions b
    WHERE b.tenant = p_tenant AND b.issuer = p_issuer AND b.tx_digest = p_tx
    FOR UPDATE;
    IF NOT FOUND OR t.stage <> 'consent' OR t.expires_at <= v_now OR p_approve IS NULL THEN
        RAISE EXCEPTION 'authorization transaction invalid, used or expired';
    END IF;
    v_digest := encode(sha256(t.subject), 'hex');
    IF NOT p_approve THEN
        UPDATE qauth_security.browser_transactions b SET stage = 'failed'
        WHERE b.tenant = p_tenant AND b.issuer = p_issuer AND b.tx_digest = p_tx;
        PERFORM qauth_security.audit('deny_consent', p_tenant, p_issuer,
            jsonb_build_object('subject_sha256', v_digest, 'application_id', t.application_id));
        RETURN QUERY SELECT t.application_id, t.redirect_uri, t.audience, t.policy_ref,
            t.client_id, t.code_challenge, t.app_state, t.subject, false;
        RETURN;
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM qauth_security.consents c
        WHERE c.tenant = p_tenant AND c.issuer = p_issuer AND c.subject = t.subject
          AND c.application_id = t.application_id AND c.audience = t.audience
          AND c.policy_ref = t.policy_ref AND c.active) THEN
        INSERT INTO qauth_security.consents AS c
            (tenant, issuer, subject, application_id, audience, policy_ref, granted_at)
        VALUES (p_tenant, p_issuer, t.subject, t.application_id, t.audience, t.policy_ref, v_now)
        ON CONFLICT ON CONSTRAINT consents_pkey
        DO UPDATE SET active = true, granted_at = EXCLUDED.granted_at;
        PERFORM qauth_security.audit('grant_consent', p_tenant, p_issuer,
            jsonb_build_object('subject_sha256', v_digest, 'application_id', t.application_id,
                               'audience', t.audience, 'policy_ref', t.policy_ref));
    END IF;
    IF t.ticket_digest IS NOT NULL THEN
        SELECT * INTO v_ticket FROM qauth_security.pending_enrollments e
        WHERE e.tenant = p_tenant AND e.issuer = p_issuer AND e.ticket_digest = t.ticket_digest
        FOR UPDATE;
        IF NOT FOUND OR v_ticket.consumed_at IS NOT NULL OR v_ticket.expires_at <= v_now
            OR v_ticket.client_id <> t.client_id OR v_ticket.application_id <> t.application_id THEN
            RAISE EXCEPTION 'enrollment ticket invalid, used or expired';
        END IF;
        PERFORM 1 FROM qauth_security.applications a
        WHERE a.tenant = p_tenant AND a.issuer = p_issuer
          AND a.application_id = t.application_id AND a.active
        FOR SHARE;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'application not registered or withdrawn';
        END IF;
        UPDATE qauth_security.pending_enrollments e SET consumed_at = v_now
        WHERE e.tenant = p_tenant AND e.issuer = p_issuer AND e.ticket_digest = t.ticket_digest;
        INSERT INTO qauth_security.clients(tenant, issuer, client_id)
        VALUES (p_tenant, p_issuer, t.client_id);
        INSERT INTO qauth_security.enrolled_application_keys(tenant, issuer, client_id, application_id)
        VALUES (p_tenant, p_issuer, t.client_id, t.application_id);
        PERFORM qauth_security.audit('self_enroll_client_key', p_tenant, p_issuer,
            jsonb_build_object('subject_sha256', v_digest, 'application_id', t.application_id,
                               'key_id', encode(t.client_id, 'hex')));
    END IF;
    UPDATE qauth_security.browser_transactions b SET stage = 'done'
    WHERE b.tenant = p_tenant AND b.issuer = p_issuer AND b.tx_digest = p_tx;
    RETURN QUERY SELECT t.application_id, t.redirect_uri, t.audience, t.policy_ref,
        t.client_id, t.code_challenge, t.app_state, t.subject, true;
END;
$$;

-- Read the pending transaction for rendering the consent page (stage
-- 'consent' only). Returns no row when the transaction is not in that stage.
CREATE FUNCTION qauth_security.adapter_pending_consent(
    p_tenant text, p_issuer text, p_tx bytea
) RETURNS TABLE (application_id text, redirect_uri text, audience text, policy_ref text, enrolling boolean)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
    SELECT b.application_id, b.redirect_uri, b.audience, b.policy_ref, b.ticket_digest IS NOT NULL
    FROM qauth_security.browser_transactions b
    WHERE b.tenant = p_tenant AND b.issuer = p_issuer AND b.tx_digest = p_tx
      AND b.stage = 'consent' AND b.expires_at > qauth_security.now_s();
$$;

-- Fail a transaction (IdP error, verification failure). Idempotent.
CREATE FUNCTION qauth_security.adapter_fail(
    p_tenant text, p_issuer text, p_tx bytea
) RETURNS TABLE (redirect_uri text, app_state text)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    RETURN QUERY
    UPDATE qauth_security.browser_transactions b SET stage = 'failed'
    WHERE b.tenant = p_tenant AND b.issuer = p_issuer AND b.tx_digest = p_tx
      AND b.stage IN ('login', 'consent') AND b.expires_at > qauth_security.now_s()
    RETURNING b.redirect_uri, b.app_state;
END;
$$;

-- Operator: withdraw a remembered consent and revoke the subject's grants
-- issued through that application/audience/policy.
CREATE FUNCTION qauth_security.admin_withdraw_consent(
    p_tenant text, p_issuer text, p_subject bytea, p_application text,
    p_audience text, p_policy text
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_count bigint;
BEGIN
    UPDATE qauth_security.consents SET active = false
    WHERE tenant = p_tenant AND issuer = p_issuer AND subject = p_subject
      AND application_id = p_application AND audience = p_audience
      AND policy_ref = p_policy AND active;
    GET DIAGNOSTICS v_count = ROW_COUNT;
    IF v_count <> 1 THEN
        RAISE EXCEPTION 'no matching active record';
    END IF;
    UPDATE qauth_security.grants g SET active = false
    FROM qauth_security.grant_sessions s
    WHERE (g.tenant, g.issuer, g.grant_id) = (s.tenant, s.issuer, s.grant_id)
      AND g.tenant = p_tenant AND g.issuer = p_issuer AND g.subject = p_subject
      AND s.application_id = p_application AND s.audience = p_audience
      AND s.policy_ref = p_policy AND g.active;
    PERFORM qauth_security.audit('withdraw_consent', p_tenant, p_issuer,
        jsonb_build_object('subject_sha256', encode(sha256(p_subject), 'hex'),
                           'application_id', p_application, 'audience', p_audience,
                           'policy_ref', p_policy));
END;
$$;

-- Retention for adapter state, under the same rules as 0006 (margin floor,
-- clock high-water refusal, watermark raised first).
CREATE FUNCTION qauth_security.purge_expired_adapter_state(
    p_margin_seconds integer, p_batch_limit integer
) RETURNS TABLE (state text, deleted bigint)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_now_ms bigint;
    v_high_water bigint;
    v_cutoff_s bigint;
    v_tx bigint;
    v_tickets bigint;
BEGIN
    IF p_margin_seconds IS NULL OR p_margin_seconds < 3600 OR p_margin_seconds > 31536000 THEN
        RAISE EXCEPTION 'retention margin must be between 3600 and 31536000 seconds';
    END IF;
    IF p_batch_limit IS NULL OR p_batch_limit < 1 OR p_batch_limit > 100000 THEN
        RAISE EXCEPTION 'retention batch limit must be between 1 and 100000';
    END IF;
    SELECT clock_high_water_ms INTO STRICT v_high_water
    FROM qauth_security.retention_state FOR UPDATE;
    v_now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint;
    IF v_now_ms < v_high_water THEN
        RAISE EXCEPTION 'database clock is behind an earlier purge; retention refused';
    END IF;
    UPDATE qauth_security.retention_state
    SET clock_high_water_ms = v_now_ms,
        purged_before_ms = greatest(purged_before_ms, v_now_ms - p_margin_seconds::bigint * 1000);
    v_cutoff_s := (v_now_ms - p_margin_seconds::bigint * 1000) / 1000;
    WITH doomed AS (
        SELECT ctid FROM qauth_security.browser_transactions
        WHERE expires_at < v_cutoff_s LIMIT p_batch_limit FOR UPDATE SKIP LOCKED
    )
    DELETE FROM qauth_security.browser_transactions b USING doomed d WHERE b.ctid = d.ctid;
    GET DIAGNOSTICS v_tx = ROW_COUNT;
    -- A ticket's proof nonce must outlive the proof's acceptance window; the
    -- watermark check in adapter_create_enrollment_ticket covers clock steps.
    WITH doomed AS (
        SELECT ctid FROM qauth_security.pending_enrollments
        WHERE expires_at < v_cutoff_s AND proof_expires_ms < v_now_ms - p_margin_seconds::bigint * 1000
        LIMIT p_batch_limit FOR UPDATE SKIP LOCKED
    )
    DELETE FROM qauth_security.pending_enrollments e USING doomed d WHERE e.ctid = d.ctid;
    GET DIAGNOSTICS v_tickets = ROW_COUNT;
    RETURN QUERY VALUES ('browser_transactions', v_tx), ('pending_enrollments', v_tickets);
END;
$$;

REVOKE ALL ON FUNCTION qauth_security.now_s() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.adapter_create_enrollment_ticket(text,text,bytea,text,bytea,bytea,bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.adapter_begin(text,text,bytea,text,text,text,text,bytea,text,text,bytea) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.adapter_login_complete(text,text,bytea,bytea,bigint,boolean) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.adapter_consent(text,text,bytea,boolean) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.adapter_pending_consent(text,text,bytea) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.adapter_fail(text,text,bytea) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_withdraw_consent(text,text,bytea,text,text,text) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.purge_expired_adapter_state(integer,integer) FROM PUBLIC;
COMMIT;
