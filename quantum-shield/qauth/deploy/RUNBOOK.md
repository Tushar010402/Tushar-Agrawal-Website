# QAuth operations and disaster-recovery runbook (experimental)

This runbook covers the reference deployment in `deploy/production/`. It is
written for qualification and pilots. None of its procedures has been
exercised against a production system, and the templates have not been
validated with `nginx -t`, `systemd-analyze` or `promtool`.

## 1. Topology

```
Internet -> TLS edge (nginx-qauth.conf) -> 127.0.0.1:8765 qauth-http   (issuer + resource)
                                        -> 127.0.0.1:8766 qauth-oidc-adapter -> external OIDC provider
qauth-http, adapter, qauth-retention, qauth-admin -> PostgreSQL writer (verified TLS, separate login per role)
Metrics: 127.0.0.1:9765 / 9766 (scraped locally, never routed by the edge)
```

| Database login | Group role | Used by |
|---|---|---|
| qauth_issuer | qauth_issuer_runtime | qauth-http issuance |
| qauth_resource | qauth_resource_runtime | qauth-http resource checks, active policies |
| qauth_adapter | qauth_adapter_runtime | qauth-oidc-adapter |
| qauth_retention | qauth_retention_runtime | qauth-retention timer |
| per operator | qauth_admin_runtime | qauth-admin, qauth-keys (registry) |
| per auditor | qauth_auditor_runtime | qauth-admin audit-verify / audit-export |

Never use the schema owner or a superuser at runtime. Apply migrations
0001–0011 as the owner, then `deploy/roles.sql`.

## 2. Bring-up checklist

1. **Database.** PostgreSQL 16 writer with TLS. Apply the migrations and `roles.sql`. Create one LOGIN role per row above.
2. **Scope and registrations.** Use `qauth-admin`:
   - `create-scope`, `create-application`, `add-redirect`;
   - `publish-policy` + `activate-policy`;
   - `create-oidc-subject` (or set the adapter to just-in-time provisioning).
3. **Keys.**
   - `qauth-keys init-kek` writes the KEK file. Put it in the credential store or HSM-backed escrow, never next to the keystore backups.
   - `qauth-keys generate`.
   - Generate an adapter key pair and give qauth-http the adapter's public key.
4. **Secrets.** Install the credentials under `/etc/qauth/credentials` (0600) and the env files (0600). Start the units, then enable `qauth-retention.timer` and `qauth-audit-verify.timer`.
5. **Verify.**
   - `/readyz` returns 200 on both services (loopback).
   - `/.well-known/qauth-configuration` lists the signing key.
   - Metrics are scraped.
   - `qauth-admin audit-verify` reports intact.

## 3. Monitoring

Load `production/qauth-alerts.yml`. Key signals:

| Signal | Meaning and action |
|---|---|
| `qauth_signing_key_seconds_remaining` < 14 d | Rotate: `qauth-keys generate --activate-in 86400`; the old key keeps verifying for 15 min after its signing window closes |
| `< 0` | No key can sign. Issuance fails closed. Generate a key now |
| `qauth_keystore_healthy == 0` | Reloads fail: a retirement may not be in effect, and `/readyz` is red. Check file permissions, the KEK, and whether a file was tampered with |
| Rate of 503s | Database, policy staleness (> `QAUTH_POLICY_MAX_STALE_SECONDS`), deadline or capacity. Check database health first |
| Rate of 429s | Global limiter shedding. Raise the limits only after checking edge per-IP limits and the database |
| `qauth-audit-verify` failure | Treat as a security incident (§6) |

Access logs are JSON on stderr (journald). They carry a request ID, route,
status and latency, never tokens, proofs or identifiers. Every response has
an `x-request-id` header for correlation.

## 4. Routine operations

- **Key rotation (planned).**
  1. Generate the next set ahead of time: `--activate-in` at least 1 h, then publish metadata so resource services refresh.
  2. After activation, retire the old set: `qauth-keys retire <id> --planned`.

  Tokens in flight stay valid for the 15-minute overlap.
- **Policy change.**
  1. `publish-policy`.
  2. `get-policy` to review the exact bytes and digest.
  3. `activate-policy` with that digest.

  Live grants follow within `QAUTH_POLICY_REFRESH_SECONDS`. Roll back by activating the previous version with its digest.
- **Offboarding.**
  - A user: `withdraw kind=subject`.
  - A device: `withdraw kind=client_key`.
  - An application: `withdraw kind=application`.
  - Consent: `withdraw-consent`.

  Every withdrawal revokes the related grants at once and is irreversible.
- **Retention.** `qauth-retention` runs every 10 minutes. Exit status 1 with "clock is behind" in the database log means the database clock stepped back: fix NTP. Do not edit `retention_state`.
- **Audit shipping.** Run `qauth-admin audit-export {after_event_id, limit}` (auditor login) on a schedule and store the lines plus the last `row_sha256` off-host. The off-host head makes truncation detectable.

## 5. Backup and restore

**Back up:**
- **PostgreSQL:** continuous WAL archiving plus base backups (point-in-time recovery), encrypted.
- **Keystore:** the directory (sealed files only). The KEK is escrowed separately (split knowledge).
- **Configuration:** the env files and credentials, in the secrets manager.
- **Audit:** the exports (off-host, append-only storage).

**Restore**, from a backup taken at time T:

1. Keep the edge closed: no traffic to either service.
2. Restore PostgreSQL to a new writer. Never promote a lagging replica as if it were current.
3. **Fence.** Run `qauth-admin restore-fence {"tenant":…,"issuer":…,"restore_point":T,"revoke_all_grants":true}`.
   - It raises the replay watermark, so any proof or assertion that might have been accepted before the restore (and whose replay record is lost) is refused.
   - It revokes every grant, which forces re-authentication. This is recommended because refresh rotations after T were lost, so an older, previously stolen refresh secret could otherwise become valid again. Use `revoke_all_grants:false` only with a documented risk acceptance.
   - It is audited as `restore_fence`.
4. Restore the keystore. If any key was compromised after T, re-apply its retirement (`qauth-keys retire --compromised`) before opening traffic.
5. Run `qauth-admin audit-verify` and compare the head with the off-host export. Events after T are expected to be missing; anything else is an incident.
6. Open the edge. New proofs are refused for up to about 2 minutes after the fence; clients retry.

Recovery drills have not been performed yet. Run one in staging and record
the timings before any production pilot.

## 6. Incidents

| Event | Immediate action |
|---|---|
| Issuer signing key exposed | `qauth-keys retire <id> --compromised`. Confirm `/readyz`, then metadata no longer lists the key. Generate a replacement if none is active. Consider revoking grants issued during the exposure window |
| Keystore KEK exposed | Generate new key sets under a new KEK. Retire every old set as compromised. Re-seal or destroy the old files. Rotate the escrow |
| Adapter key exposed | Generate a new adapter key pair, configure qauth-http with the new public key and restart. Assertions are single-use and live ≤ 120 s |
| OIDC provider compromise | Stop the adapter (no new logins). Withdraw subjects or consents as needed. Issued grants are unaffected until revoked |
| Database credential exposed | Rotate that login's password. Its role is EXECUTE-only, so the blast radius is that role's functions. Review the audit log |
| Audit chain broken | Preserve the database and off-host exports. `audit-export` around `first_bad_event_id`. Treat as compromise of a schema-owner-level account |

## 7. Not covered

- Multi-region or active-active deployment.
- HSM/KMS integration (pending a provider decision).
- Automated backups.
- Certificate automation.
- Load testing.
- Formal security review.
