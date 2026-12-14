-- Issuer key lifecycle registry (public metadata only). Apply after 0009.
--
-- The sealed keystore (src/keystore.rs) is the authority for key material;
-- this table records every key set's public keys and validity windows so
-- generation, rotation, retirement and compromise are audited and visible to
-- operators. Windows can only shrink once registered; no secret is stored.
BEGIN;

CREATE TABLE qauth_security.issuer_keys (
    tenant text NOT NULL,
    issuer text NOT NULL,
    key_id text NOT NULL CHECK (key_id ~ '^[0-9a-f]{64}$'),
    ed25519 text NOT NULL,
    mldsa65 text NOT NULL,
    created_at bigint NOT NULL,
    not_before bigint NOT NULL,
    sign_until bigint NOT NULL CHECK (sign_until > not_before),
    verify_until bigint NOT NULL CHECK (verify_until >= sign_until),
    compromised boolean NOT NULL DEFAULT false,
    PRIMARY KEY (tenant, issuer, key_id),
    FOREIGN KEY (tenant, issuer) REFERENCES qauth_security.scopes
);
REVOKE ALL ON qauth_security.issuer_keys FROM PUBLIC;

-- Register a new key set, or record a retirement (windows may only shrink;
-- public keys never change). Audited as key_generate, key_retire or
-- key_compromise.
CREATE FUNCTION qauth_security.admin_record_issuer_key(
    p_tenant text, p_issuer text, p_key_id text, p_ed25519 text, p_mldsa65 text,
    p_created_at bigint, p_not_before bigint, p_sign_until bigint, p_verify_until bigint,
    p_compromised boolean
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    k qauth_security.issuer_keys%ROWTYPE;
    v_action text;
BEGIN
    SELECT * INTO k FROM qauth_security.issuer_keys
    WHERE tenant = p_tenant AND issuer = p_issuer AND key_id = p_key_id FOR UPDATE;
    IF NOT FOUND THEN
        IF coalesce(p_compromised, false) THEN
            RAISE EXCEPTION 'unknown key cannot be retired';
        END IF;
        INSERT INTO qauth_security.issuer_keys
            (tenant, issuer, key_id, ed25519, mldsa65, created_at, not_before, sign_until,
             verify_until)
        VALUES (p_tenant, p_issuer, p_key_id, p_ed25519, p_mldsa65, p_created_at, p_not_before,
                p_sign_until, p_verify_until);
        v_action := 'key_generate';
    ELSE
        IF k.ed25519 <> p_ed25519 OR k.mldsa65 <> p_mldsa65 OR k.created_at <> p_created_at
            OR k.not_before <> p_not_before
            OR p_sign_until > k.sign_until OR p_verify_until > k.verify_until
            OR (k.compromised AND NOT coalesce(p_compromised, false)) THEN
            RAISE EXCEPTION 'key windows may only shrink and keys never change';
        END IF;
        UPDATE qauth_security.issuer_keys
        SET sign_until = p_sign_until, verify_until = p_verify_until,
            compromised = k.compromised OR coalesce(p_compromised, false)
        WHERE tenant = p_tenant AND issuer = p_issuer AND key_id = p_key_id;
        v_action := CASE WHEN coalesce(p_compromised, false) THEN 'key_compromise'
                         ELSE 'key_retire' END;
    END IF;
    PERFORM qauth_security.audit(v_action, p_tenant, p_issuer,
        jsonb_build_object('key_id', p_key_id, 'not_before', p_not_before,
                           'sign_until', p_sign_until, 'verify_until', p_verify_until));
END;
$$;

CREATE FUNCTION qauth_security.admin_list_issuer_keys(p_tenant text, p_issuer text)
RETURNS TABLE (key_id text, created_at bigint, not_before bigint, sign_until bigint,
               verify_until bigint, compromised boolean)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
    SELECT k.key_id, k.created_at, k.not_before, k.sign_until, k.verify_until, k.compromised
    FROM qauth_security.issuer_keys k
    WHERE k.tenant = p_tenant AND k.issuer = p_issuer
    ORDER BY k.not_before;
$$;

REVOKE ALL ON FUNCTION qauth_security.admin_record_issuer_key(text,text,text,text,text,bigint,bigint,bigint,bigint,boolean) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_list_issuer_keys(text,text) FROM PUBLIC;
COMMIT;
