# Experimental PostgreSQL security state

This increment implements the first durable RequestSecurityState adapter and schema. It is not a complete authentication server or an approved deployment. No database was provisioned in production.

## Trust boundaries

Use a dedicated database, verified TLS connections, bounded statement/lock/connection timeouts, and restricted database roles. Apply migrations with a dedicated non-login schema owner through an authorized migration role. The resource worker must receive only CONNECT, schema USAGE and EXECUTE on qauth_security.authorize_request_keyed (migration 0012, which wraps authorize_request after the issuer-key registry check); never table writes or ownership. PUBLIC access is revoked by the migration. The identity service requires separately reviewed, restricted issuance/revocation operations. Do not expose this database function directly to clients: the Rust gate first authenticates all request inputs. Do not use a superuser as the runtime role. Review role grants before staging.

## Issuance contract

Create active scope, enrolled subject and hybrid client records. Generate a cryptographically random 128-bit grant ID encoded as 32 lowercase hex characters. Persist a grant binding tenant, issuer, subject and client, with absolute expiry. The token issuer includes authenticated tenant and grant claims. Before returning an access token, transactionally register its decrypted revocation ID, grant, exact issued-at/not-before/expiration timestamps. Never store raw tokens. No missing row authorizes a request. Persist token rows and grants before delivery; failures deny issuance. Use database time or verify that issuance clocks agree.

## Revocation and replay

The database is the source of truth. Revoke a token, grant, client, subject or tenant/issuer scope by changing its active flag to false. Resource transactions take shared locks on all matching rows; revocation updates take conflicting row locks. A request already authorized before a revocation commits may finish; resource actions are not part of this transaction. Do not reactivate revoked IDs: issue new grant/key/subject lifecycle IDs through reviewed enrollment. Multi-row control-plane operations must use a consistent lock order, handle deadlocks and fail closed. Current schema has no administrative API; direct DML is restricted to a trusted owner and staging tests.

The nonce uniqueness constraint spans all grants and access tokens for the same tenant/issuer/client. It coordinates across workers and survives restarts. The database clock is checked after lock acquisition and after nonce insertion. Nonces are removed only by the bounded retention function described below; the request adapter itself never deletes state. Database loss/rollback, uncertain transaction outcomes, replica lag, or failover to stale state must deny access until reconciled. Connect only to the authoritative writer; asynchronous read replicas are not sufficient. Monitor clock offset, capacity, lock latency, DB availability and backup/recovery behavior.

## Build and testing

The native feature is postgres-state (pinned postgres 0.19.14, Rust 1.85 declared floor, not yet MSRV-tested). Supply an already connected postgres::Client to PostgresSecurityState::new. The implementation uses blocking calls and one mutex per connection; use bounded worker/pool infrastructure before async HTTP integration. This first adapter deliberately avoids Redis, so correctness can be established against one durable transactional source before optimizing. It is not benchmarked or horizontally available by default.

Apply rust/migrations/0001_security_state.sql once in a disposable database. Run the dedicated integration test against a disposable database only; never use a production connection. Tests cover concurrent duplicate proofs from independent connections, missing token records, cross-tenant/grant mismatches, revocation at each scope, persistence after a new connection, and expiration. Remaining gates include verified CI, actual test results, role-separation and migration rollback tests, revocation-vs-authorization races, failover/outage tests, independent security review, bounded retention, identity-service issuance and refresh rotation.

All changes remain experimental. Legacy proof/SDK interfaces do not enforce this adapter and must not be exposed as resource authorization alternatives.

## Dedicated verification workflow

The isolated state verification workflow is pull-request-only and read-only; it uses a disposable PostgreSQL 16 service and a test-only database password. It runs native core tests and explicitly opts in to the integration test, which refuses an existing security schema or a database other than qauth_test. Each test service must be fresh. It preserves diagnostics as an artifact without suppressing failed cargo commands. The existing CI matrix remains unchanged. The integration fixture verifies privilege separation, concurrent nonce consumption from independent connections, reconnect persistence, missing/mismatched records, proof and token expiry, all five revocation levels and fail-closed connection loss. Test code is not proof of a passing run.

## Bounded retention (migration 0006)

Replay and reuse state would otherwise grow without bound. Migration 0006 adds `qauth_security.purge_expired_state(margin_seconds, batch_limit)`, a `SECURITY DEFINER` function that deletes only rows that can no longer affect any decision.

| State | Deleted when | Why that is safe |
|---|---|---|
| `proof_nonces` | `expires_at_ms` < cutoff | A proof is accepted only while the clock is at or before its expiry |
| `identity_assertion_replays` | `expires_at` < cutoff | An assertion is accepted only before its expiry |
| `authorization_codes` | `expires_at` < cutoff | A missing code fails closed, as an expired one already did |
| `issued_tokens` | `expires_at` < cutoff | The allowlist row is missing, so the token is denied, as at expiry |
| `grants` with their `grant_sessions`, `refresh_secrets` and tokens | grant absolute `expires_at` < cutoff | No token of the grant can be valid and it cannot be refreshed. Consumed refresh digests are therefore kept for the grant's whole life, so reuse detection is never weakened |

The cutoff is the database clock minus the margin. The function refuses a margin below 3600 seconds or above one year, and a batch limit outside 1..100000.

**Clock safety.** Each run takes a row lock on the single `retention_state` row, which serializes purgers. It then:

1. refuses to run if the database clock is behind the highest clock value any earlier run observed (a backwards step);
2. raises a monotonic watermark, `purged_before_ms`, to the cutoff before deleting anything.

`BEFORE INSERT` triggers on `proof_nonces` and `identity_assertion_replays` discard any record that expires before the watermark. The insert affects 0 rows, and the existing callers (`authorize_request`, refresh/logout, the identity handoff) already deny on that. A proof or assertion whose replay record might have been purged is therefore rejected even if the database clock is later stepped back. While the clock is behind, affected requests fail closed; they are never accepted twice.

**Locking.** Rows held by in-flight authorization are skipped with `SKIP LOCKED`, never waited on. Each call deletes at most `batch_limit` rows per table. Callers loop until a pass deletes nothing; the Rust helper `postgres_state::purge_expired_state` does this with a pass cap.

**Privileges.** `deploy/roles.sql` grants the `qauth_retention_runtime` group role USAGE on the schema and EXECUTE on the purge function only: no table privileges, and no write access to the watermark. The integration test asserts this.

### Operator runbook

- Schedule `qauth-retention` (feature `postgres-tls`) every 5–15 minutes as a login role whose only membership is `qauth_retention_runtime`. It connects to the authoritative writer with verified TLS. Configuration comes from the environment (see the binary's header). It prints a JSON count report.
- **Margin:** default 86400 seconds. Use at least the largest clock step-back you would accept before denying traffic, and longer than any replica-promotion or restore window you rely on.
- **Exit status 1** means the run failed or was refused. If database logs show "database clock is behind an earlier purge", fix NTP on the database host. Do not edit `retention_state` to force a run: the high-water mark only blocks deletion, and while the clock is behind, traffic it affects is denied.
- **Restore from backup:** a restored database loses every nonce, code and refresh rotation written after the backup was taken. Before reopening traffic:
  1. Keep the service closed for at least the maximum proof lifetime (60 s) plus the code lifetime (60 s) after the backup's point in time, measured on the database clock.
  2. Treat refresh secrets rotated after that point as compromised: revoke the affected grants, or every grant created before the restore point, according to your incident policy.
  3. Raise `purged_before_ms` (as the schema owner) to at least the restore wall-clock time. Proofs and assertions created before the restore are then refused outright.

  This procedure is documented, not automated, and has not been exercised.
- Monitor table sizes, the report counts and the `complete` flag. `complete: false` means the pass cap was reached: increase the frequency or batch size.

Development evidence (2026-12-14, PostgreSQL 14, local, not qualification): `tests/postgres_retention.rs` passes. A mutation that disables the nonce watermark check makes it fail. `qauth-retention` ran against the HTTP fixture database and refused a sub-floor margin, plaintext to a non-loopback host, and plaintext without the development flag.

