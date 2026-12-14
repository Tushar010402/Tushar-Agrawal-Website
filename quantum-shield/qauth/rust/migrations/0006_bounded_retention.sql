-- Bounded retention for replay and reuse state. Apply after 0005.
--
-- Safety model (see spec/POSTGRES-SECURITY-STATE.md, "Bounded retention"):
-- * A purge only deletes rows whose own expiry is older than a cutoff of
--   (database clock - margin), margin >= 1 hour.
-- * Every purge first raises a monotonic watermark `purged_before_ms` to that
--   cutoff. A BEFORE INSERT trigger discards replay records (proof nonces,
--   identity assertions) that expire before the watermark, so the insert
--   affects 0 rows and every existing caller denies. A proof or assertion
--   whose replay record might have been purged is therefore never accepted
--   again, whatever the database clock later says.
-- * A purge refuses to run if the database clock is behind the highest clock
--   value any earlier purge observed.
-- * Authorization codes and access-token records are deleted only after
--   expiry; a missing row already fails closed. Refresh secrets (needed for
--   reuse detection) are deleted only together with their grant, after the
--   grant's absolute expiry, when no token of the grant can be valid.
BEGIN;

CREATE TABLE qauth_security.retention_state (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    purged_before_ms bigint NOT NULL DEFAULT 0 CHECK (purged_before_ms >= 0),
    clock_high_water_ms bigint NOT NULL DEFAULT 0 CHECK (clock_high_water_ms >= 0)
);
INSERT INTO qauth_security.retention_state DEFAULT VALUES;
REVOKE ALL ON qauth_security.retention_state FROM PUBLIC;

CREATE INDEX grants_expiry_idx ON qauth_security.grants (expires_at);
CREATE INDEX issued_tokens_expiry_idx ON qauth_security.issued_tokens (expires_at);

-- Discard (do not raise) so `INSERT ... ON CONFLICT DO NOTHING` callers see
-- ROW_COUNT 0 and take their existing deny path.
CREATE FUNCTION qauth_security.reject_purged_nonce()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    IF NEW.expires_at_ms < (SELECT purged_before_ms FROM qauth_security.retention_state) THEN
        RETURN NULL;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER reject_purged_nonce
BEFORE INSERT ON qauth_security.proof_nonces
FOR EACH ROW EXECUTE FUNCTION qauth_security.reject_purged_nonce();

CREATE FUNCTION qauth_security.reject_purged_assertion()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    -- Assertion expiry is in seconds; compare at millisecond precision.
    IF NEW.expires_at * 1000 < (SELECT purged_before_ms FROM qauth_security.retention_state) THEN
        RETURN NULL;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER reject_purged_assertion
BEFORE INSERT ON qauth_security.identity_assertion_replays
FOR EACH ROW EXECUTE FUNCTION qauth_security.reject_purged_assertion();

-- One bounded purge pass. Call repeatedly until every count is 0.
-- Rows locked by in-flight authorization are skipped, never waited on.
CREATE FUNCTION qauth_security.purge_expired_state(
    p_margin_seconds integer, p_batch_limit integer
) RETURNS TABLE (state text, deleted bigint)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_now_ms bigint;
    v_high_water bigint;
    v_cutoff_ms bigint;
    v_cutoff_s bigint;
    v_nonces bigint := 0;
    v_assertions bigint := 0;
    v_codes bigint := 0;
    v_tokens bigint := 0;
    v_refresh bigint := 0;
    v_sessions bigint := 0;
    v_grants bigint := 0;
    v_n bigint;
    g record;
BEGIN
    IF p_margin_seconds IS NULL OR p_margin_seconds < 3600 OR p_margin_seconds > 31536000 THEN
        RAISE EXCEPTION 'retention margin must be between 3600 and 31536000 seconds';
    END IF;
    IF p_batch_limit IS NULL OR p_batch_limit < 1 OR p_batch_limit > 100000 THEN
        RAISE EXCEPTION 'retention batch limit must be between 1 and 100000';
    END IF;

    -- Serializes purgers. The watermark is raised before anything is deleted.
    SELECT clock_high_water_ms INTO STRICT v_high_water
    FROM qauth_security.retention_state FOR UPDATE;
    v_now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint;
    IF v_now_ms < v_high_water THEN
        RAISE EXCEPTION 'database clock is behind an earlier purge; retention refused';
    END IF;
    v_cutoff_ms := v_now_ms - p_margin_seconds::bigint * 1000;
    v_cutoff_s := v_cutoff_ms / 1000;
    UPDATE qauth_security.retention_state
    SET clock_high_water_ms = v_now_ms,
        purged_before_ms = greatest(purged_before_ms, v_cutoff_ms);

    WITH doomed AS (
        SELECT ctid FROM qauth_security.proof_nonces
        WHERE expires_at_ms < v_cutoff_ms
        LIMIT p_batch_limit FOR UPDATE SKIP LOCKED
    )
    DELETE FROM qauth_security.proof_nonces n USING doomed d WHERE n.ctid = d.ctid;
    GET DIAGNOSTICS v_nonces = ROW_COUNT;

    WITH doomed AS (
        SELECT ctid FROM qauth_security.identity_assertion_replays
        WHERE expires_at < v_cutoff_s
        LIMIT p_batch_limit FOR UPDATE SKIP LOCKED
    )
    DELETE FROM qauth_security.identity_assertion_replays a USING doomed d WHERE a.ctid = d.ctid;
    GET DIAGNOSTICS v_assertions = ROW_COUNT;

    WITH doomed AS (
        SELECT ctid FROM qauth_security.authorization_codes
        WHERE expires_at < v_cutoff_s
        LIMIT p_batch_limit FOR UPDATE SKIP LOCKED
    )
    DELETE FROM qauth_security.authorization_codes c USING doomed d WHERE c.ctid = d.ctid;
    GET DIAGNOSTICS v_codes = ROW_COUNT;

    WITH doomed AS (
        SELECT ctid FROM qauth_security.issued_tokens
        WHERE expires_at < v_cutoff_s
        LIMIT p_batch_limit FOR UPDATE SKIP LOCKED
    )
    DELETE FROM qauth_security.issued_tokens t USING doomed d WHERE t.ctid = d.ctid;
    GET DIAGNOSTICS v_n = ROW_COUNT;
    v_tokens := v_n;

    -- A grant past absolute expiry has no valid token (token expiry <= grant
    -- expiry is enforced at authorization) and cannot be refreshed.
    FOR g IN
        SELECT tenant, issuer, grant_id FROM qauth_security.grants
        WHERE expires_at < v_cutoff_s
        ORDER BY expires_at
        LIMIT p_batch_limit FOR UPDATE SKIP LOCKED
    LOOP
        DELETE FROM qauth_security.refresh_secrets
        WHERE (tenant, issuer, grant_id) = (g.tenant, g.issuer, g.grant_id);
        GET DIAGNOSTICS v_n = ROW_COUNT;
        v_refresh := v_refresh + v_n;
        DELETE FROM qauth_security.grant_sessions
        WHERE (tenant, issuer, grant_id) = (g.tenant, g.issuer, g.grant_id);
        GET DIAGNOSTICS v_n = ROW_COUNT;
        v_sessions := v_sessions + v_n;
        DELETE FROM qauth_security.issued_tokens
        WHERE (tenant, issuer, grant_id) = (g.tenant, g.issuer, g.grant_id);
        GET DIAGNOSTICS v_n = ROW_COUNT;
        v_tokens := v_tokens + v_n;
        DELETE FROM qauth_security.grants
        WHERE (tenant, issuer, grant_id) = (g.tenant, g.issuer, g.grant_id);
        v_grants := v_grants + 1;
    END LOOP;

    RETURN QUERY VALUES
        ('proof_nonces', v_nonces),
        ('identity_assertion_replays', v_assertions),
        ('authorization_codes', v_codes),
        ('issued_tokens', v_tokens),
        ('refresh_secrets', v_refresh),
        ('grant_sessions', v_sessions),
        ('grants', v_grants);
END;
$$;

REVOKE ALL ON FUNCTION qauth_security.reject_purged_nonce() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.reject_purged_assertion() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.purge_expired_state(integer, integer) FROM PUBLIC;
COMMIT;
