-- Versioned tenant policy lifecycle. Apply after 0008.
--
-- A policy is identified by (tenant, issuer, policy_ref) — the `pol` claim in
-- tokens. Each publication creates an immutable, numbered version; exactly one
-- version is active at a time. Activation is a separate, audited step, and a
-- rollback is simply the activation of an earlier version. Resource services
-- evaluate the ACTIVE version at request time (refreshing within seconds), so
-- policy changes apply to all live grants without reissuing tokens.
--
-- Semantic validation happens in Rust before publication (qauth-admin, via
-- Policy::parse_validated) and again when a resource service loads a version;
-- a version that fails validation there is not loaded, so requests under it
-- are denied rather than evaluated with ignored conditions.
BEGIN;

CREATE TABLE qauth_security.policy_versions (
    tenant text NOT NULL,
    issuer text NOT NULL,
    policy_ref text NOT NULL CHECK (length(policy_ref) BETWEEN 1 AND 512),
    version integer NOT NULL CHECK (version >= 1),
    label text NOT NULL CHECK (length(label) BETWEEN 1 AND 64),
    document text NOT NULL CHECK (octet_length(document) BETWEEN 2 AND 262144),
    document_sha256 bytea NOT NULL CHECK (octet_length(document_sha256) = 32),
    published_at bigint NOT NULL,
    published_by text NOT NULL,
    PRIMARY KEY (tenant, issuer, policy_ref, version),
    FOREIGN KEY (tenant, issuer) REFERENCES qauth_security.scopes
);

CREATE TABLE qauth_security.policy_activation (
    tenant text NOT NULL,
    issuer text NOT NULL,
    policy_ref text NOT NULL,
    active_version integer NOT NULL,
    activated_at bigint NOT NULL,
    PRIMARY KEY (tenant, issuer, policy_ref),
    FOREIGN KEY (tenant, issuer, policy_ref, active_version)
        REFERENCES qauth_security.policy_versions
);
REVOKE ALL ON qauth_security.policy_versions, qauth_security.policy_activation FROM PUBLIC;

CREATE FUNCTION qauth_security.policy_versions_immutable()
RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    RAISE EXCEPTION 'published policy versions are immutable';
END;
$$;
CREATE TRIGGER policy_versions_immutable_row
BEFORE UPDATE OR DELETE ON qauth_security.policy_versions
FOR EACH ROW EXECUTE FUNCTION qauth_security.policy_versions_immutable();
CREATE TRIGGER policy_versions_immutable_truncate
BEFORE TRUNCATE ON qauth_security.policy_versions
FOR EACH STATEMENT EXECUTE FUNCTION qauth_security.policy_versions_immutable();

-- Publish a new version (not yet active). Returns the version number.
CREATE FUNCTION qauth_security.admin_publish_policy(
    p_tenant text, p_issuer text, p_policy text, p_label text, p_document text
) RETURNS integer LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_version integer;
    v_digest bytea;
BEGIN
    PERFORM 1 FROM qauth_security.scopes
    WHERE tenant = p_tenant AND issuer = p_issuer AND active FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'scope not registered or withdrawn';
    END IF;
    -- Serialize publishers of the same policy.
    PERFORM pg_advisory_xact_lock(hashtextextended(p_tenant || chr(31) || p_issuer || chr(31) || p_policy, 0));
    SELECT coalesce(max(version), 0) + 1 INTO v_version
    FROM qauth_security.policy_versions
    WHERE tenant = p_tenant AND issuer = p_issuer AND policy_ref = p_policy;
    v_digest := sha256(convert_to(p_document, 'UTF8'));
    INSERT INTO qauth_security.policy_versions
        (tenant, issuer, policy_ref, version, label, document, document_sha256,
         published_at, published_by)
    VALUES (p_tenant, p_issuer, p_policy, v_version, p_label, p_document, v_digest,
            qauth_security.now_s(), session_user);
    PERFORM qauth_security.audit('publish_policy', p_tenant, p_issuer,
        jsonb_build_object('policy_ref', p_policy, 'version', v_version, 'label', p_label,
                           'document_sha256', encode(v_digest, 'hex')));
    RETURN v_version;
END;
$$;

-- Make a published version the active one (also used for rollback). The
-- caller must name the expected document digest, so an operator activates
-- exactly the bytes they reviewed.
CREATE FUNCTION qauth_security.admin_activate_policy(
    p_tenant text, p_issuer text, p_policy text, p_version integer, p_expected_sha256 bytea
) RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
DECLARE
    v_digest bytea;
    v_previous integer;
BEGIN
    SELECT document_sha256 INTO v_digest FROM qauth_security.policy_versions
    WHERE tenant = p_tenant AND issuer = p_issuer AND policy_ref = p_policy
      AND version = p_version;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'no such policy version';
    END IF;
    IF p_expected_sha256 IS NULL OR v_digest <> p_expected_sha256 THEN
        RAISE EXCEPTION 'policy digest does not match the reviewed document';
    END IF;
    SELECT active_version INTO v_previous FROM qauth_security.policy_activation
    WHERE tenant = p_tenant AND issuer = p_issuer AND policy_ref = p_policy FOR UPDATE;
    INSERT INTO qauth_security.policy_activation AS a
        (tenant, issuer, policy_ref, active_version, activated_at)
    VALUES (p_tenant, p_issuer, p_policy, p_version, qauth_security.now_s())
    ON CONFLICT ON CONSTRAINT policy_activation_pkey
    DO UPDATE SET active_version = EXCLUDED.active_version, activated_at = EXCLUDED.activated_at;
    PERFORM qauth_security.audit(
        CASE WHEN v_previous IS NOT NULL AND p_version < v_previous
             THEN 'rollback_policy' ELSE 'activate_policy' END,
        p_tenant, p_issuer,
        jsonb_build_object('policy_ref', p_policy, 'version', p_version,
                           'previous_version', v_previous,
                           'document_sha256', encode(v_digest, 'hex')));
END;
$$;

-- Operator view of every version and which one is active.
CREATE FUNCTION qauth_security.admin_list_policies(p_tenant text, p_issuer text)
RETURNS TABLE (policy_ref text, version integer, label text, document_sha256 text,
               published_at bigint, published_by text, active boolean)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
    SELECT v.policy_ref, v.version, v.label, encode(v.document_sha256, 'hex'),
           v.published_at, v.published_by, a.active_version IS NOT DISTINCT FROM v.version
    FROM qauth_security.policy_versions v
    LEFT JOIN qauth_security.policy_activation a
      ON (a.tenant, a.issuer, a.policy_ref) = (v.tenant, v.issuer, v.policy_ref)
    WHERE v.tenant = p_tenant AND v.issuer = p_issuer
    ORDER BY v.policy_ref, v.version;
$$;

-- Operator: fetch one version's exact document (for review before activation).
CREATE FUNCTION qauth_security.admin_get_policy(
    p_tenant text, p_issuer text, p_policy text, p_version integer
) RETURNS TABLE (document text, document_sha256 text)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
    SELECT v.document, encode(v.document_sha256, 'hex')
    FROM qauth_security.policy_versions v
    WHERE v.tenant = p_tenant AND v.issuer = p_issuer AND v.policy_ref = p_policy
      AND v.version = p_version;
$$;

-- Resource services: only the active version of each policy in the scope.
CREATE FUNCTION qauth_security.active_policies(p_tenant text, p_issuer text)
RETURNS TABLE (policy_ref text, version integer, document text, document_sha256 bytea)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
    SELECT v.policy_ref, v.version, v.document, v.document_sha256
    FROM qauth_security.policy_activation a
    JOIN qauth_security.policy_versions v
      ON (v.tenant, v.issuer, v.policy_ref, v.version)
       = (a.tenant, a.issuer, a.policy_ref, a.active_version)
    JOIN qauth_security.scopes s ON (s.tenant, s.issuer) = (a.tenant, a.issuer)
    WHERE a.tenant = p_tenant AND a.issuer = p_issuer AND s.active;
$$;

REVOKE ALL ON FUNCTION qauth_security.policy_versions_immutable() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_publish_policy(text,text,text,text,text) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_activate_policy(text,text,text,integer,bytea) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_list_policies(text,text) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.admin_get_policy(text,text,text,integer) FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.active_policies(text,text) FROM PUBLIC;
COMMIT;
