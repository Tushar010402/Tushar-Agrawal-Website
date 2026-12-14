-- Tamper-evident audit chain, auditor access and restore fencing. Apply after 0010.
--
-- Every audit event carries prev_sha256 and row_sha256 =
--   SHA-256("QAuth/audit-chain/v1\0" || prev_sha256 || canonical event bytes),
-- computed in a BEFORE INSERT trigger while holding the single chain-head
-- row, so the chain is gapless and ordered by event_id. Editing or deleting
-- any event (possible only for someone who can drop the append-only
-- triggers) breaks verification from that event on; shipping the head hash
-- off-host (audit export) also makes truncation of the tail detectable.
BEGIN;

ALTER TABLE qauth_security.audit_events
    ADD COLUMN prev_sha256 bytea,
    ADD COLUMN row_sha256 bytea;

CREATE TABLE qauth_security.audit_chain_head (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    last_event_id bigint NOT NULL DEFAULT 0,
    last_sha256 bytea NOT NULL DEFAULT '\x0000000000000000000000000000000000000000000000000000000000000000'
);
INSERT INTO qauth_security.audit_chain_head DEFAULT VALUES;
REVOKE ALL ON qauth_security.audit_chain_head FROM PUBLIC;

CREATE FUNCTION qauth_security.audit_event_bytes(
    p_event_id bigint, p_recorded_at_ms bigint, p_actor text, p_action text,
    p_tenant text, p_issuer text, p_target jsonb
) RETURNS bytea LANGUAGE sql IMMUTABLE
SET search_path = pg_catalog AS $$
    -- Length-prefixed fields; jsonb text form is canonical for equal values.
    SELECT int8send(p_event_id) || int8send(p_recorded_at_ms)
        || int4send(octet_length(convert_to(p_actor, 'UTF8'))) || convert_to(p_actor, 'UTF8')
        || int4send(octet_length(convert_to(p_action, 'UTF8'))) || convert_to(p_action, 'UTF8')
        || int4send(octet_length(convert_to(p_tenant, 'UTF8'))) || convert_to(p_tenant, 'UTF8')
        || int4send(octet_length(convert_to(p_issuer, 'UTF8'))) || convert_to(p_issuer, 'UTF8')
        || int4send(octet_length(convert_to(p_target::text, 'UTF8'))) || convert_to(p_target::text, 'UTF8');
$$;

CREATE FUNCTION qauth_security.audit_chain_link()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    h qauth_security.audit_chain_head%ROWTYPE;
BEGIN
    SELECT * INTO STRICT h FROM qauth_security.audit_chain_head FOR UPDATE;
    IF NEW.event_id <= h.last_event_id THEN
        RAISE EXCEPTION 'audit chain out of order';
    END IF;
    NEW.prev_sha256 := h.last_sha256;
    NEW.row_sha256 := sha256('QAuth/audit-chain/v1'::bytea || '\x00'::bytea || h.last_sha256
        || qauth_security.audit_event_bytes(NEW.event_id, NEW.recorded_at_ms, NEW.actor,
                                            NEW.action, NEW.tenant, NEW.issuer, NEW.target));
    UPDATE qauth_security.audit_chain_head
    SET last_event_id = NEW.event_id, last_sha256 = NEW.row_sha256;
    RETURN NEW;
END;
$$;

-- Chain the events recorded before this migration, in order. The append-only
-- trigger is suspended only inside this migration transaction.
ALTER TABLE qauth_security.audit_events DISABLE TRIGGER audit_append_only_row;
DO $$
DECLARE
    r record;
    v_prev bytea := '\x0000000000000000000000000000000000000000000000000000000000000000';
    v_row bytea;
    v_last bigint := 0;
BEGIN
    FOR r IN SELECT * FROM qauth_security.audit_events ORDER BY event_id LOOP
        v_row := sha256('QAuth/audit-chain/v1'::bytea || '\x00'::bytea || v_prev
            || qauth_security.audit_event_bytes(r.event_id, r.recorded_at_ms, r.actor, r.action,
                                                r.tenant, r.issuer, r.target));
        UPDATE qauth_security.audit_events
        SET prev_sha256 = v_prev, row_sha256 = v_row WHERE event_id = r.event_id;
        v_prev := v_row;
        v_last := r.event_id;
    END LOOP;
    UPDATE qauth_security.audit_chain_head SET last_event_id = v_last, last_sha256 = v_prev;
END;
$$;
ALTER TABLE qauth_security.audit_events ENABLE TRIGGER audit_append_only_row;
ALTER TABLE qauth_security.audit_events
    ALTER COLUMN prev_sha256 SET NOT NULL,
    ALTER COLUMN row_sha256 SET NOT NULL;
CREATE TRIGGER audit_chain_link
BEFORE INSERT ON qauth_security.audit_events
FOR EACH ROW EXECUTE FUNCTION qauth_security.audit_chain_link();

-- Auditor: verify the whole chain. Returns the first event that does not
-- verify (NULL when intact) and the current head.
CREATE FUNCTION qauth_security.audit_verify_chain()
RETURNS TABLE (first_bad_event_id bigint, events bigint, head_event_id bigint, head_sha256 text)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    r record;
    v_prev bytea := '\x0000000000000000000000000000000000000000000000000000000000000000';
    v_expected bytea;
    v_bad bigint;
    v_count bigint := 0;
    v_last bigint := 0;
    h qauth_security.audit_chain_head%ROWTYPE;
BEGIN
    FOR r IN SELECT * FROM qauth_security.audit_events ORDER BY event_id LOOP
        v_count := v_count + 1;
        v_expected := sha256('QAuth/audit-chain/v1'::bytea || '\x00'::bytea || v_prev
            || qauth_security.audit_event_bytes(r.event_id, r.recorded_at_ms, r.actor, r.action,
                                                r.tenant, r.issuer, r.target));
        IF v_bad IS NULL AND (r.prev_sha256 <> v_prev OR r.row_sha256 <> v_expected) THEN
            v_bad := r.event_id;
        END IF;
        v_prev := r.row_sha256;
        v_last := r.event_id;
    END LOOP;
    SELECT * INTO STRICT h FROM qauth_security.audit_chain_head;
    IF v_bad IS NULL AND (h.last_event_id <> v_last OR h.last_sha256 <> v_prev) THEN
        v_bad := v_last + 1;  -- tail removed or head tampered
    END IF;
    RETURN QUERY SELECT v_bad, v_count, h.last_event_id, encode(h.last_sha256, 'hex');
END;
$$;

-- Auditor: export events after a given ID (for off-host shipping), with hashes.
CREATE FUNCTION qauth_security.audit_export(p_after bigint, p_limit integer)
RETURNS TABLE (event_id bigint, recorded_at_ms bigint, actor text, action text,
               tenant text, issuer text, target jsonb, prev_sha256 text, row_sha256 text)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
    SELECT e.event_id, e.recorded_at_ms, e.actor, e.action, e.tenant, e.issuer, e.target,
           encode(e.prev_sha256, 'hex'), encode(e.row_sha256, 'hex')
    FROM qauth_security.audit_events e
    WHERE e.event_id > p_after
    ORDER BY e.event_id
    LIMIT greatest(1, least(p_limit, 10000));
$$;

-- Restore fencing (disaster recovery). After restoring a backup taken at
-- p_restore_point (Unix seconds): raise the replay watermark past every proof
-- and assertion that could have been accepted before the restore, and
-- optionally revoke every grant (forces re-authentication; recommended,
-- because refresh rotations after the backup were lost and an older,
-- previously stolen refresh secret could otherwise be valid again).
CREATE FUNCTION qauth_security.admin_restore_fence(
    p_restore_point bigint, p_revoke_all_grants boolean
) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_now bigint := qauth_security.now_s();
    v_revoked bigint := 0;
BEGIN
    IF p_restore_point IS NULL OR p_restore_point <= 0 OR p_restore_point > v_now THEN
        RAISE EXCEPTION 'restore point must be in the past';
    END IF;
    UPDATE qauth_security.retention_state
    SET purged_before_ms = greatest(purged_before_ms, v_now * 1000 + 120000);
    IF coalesce(p_revoke_all_grants, false) THEN
        UPDATE qauth_security.grants SET active = false WHERE active;
        GET DIAGNOSTICS v_revoked = ROW_COUNT;
    END IF;
    PERFORM qauth_security.audit('restore_fence', '*', '*',
        jsonb_build_object('restore_point', p_restore_point,
                           'revoked_grants', v_revoked,
                           'watermark_ms', v_now * 1000 + 120000));
    RETURN v_revoked;
END;
$$;

REVOKE ALL ON FUNCTION qauth_security.audit_event_bytes(bigint,bigint,text,text,text,text,jsonb) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.audit_chain_link() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.audit_verify_chain() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.audit_export(bigint,integer) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_restore_fence(bigint,boolean) FROM PUBLIC;
COMMIT;
