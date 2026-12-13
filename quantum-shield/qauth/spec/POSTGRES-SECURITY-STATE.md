# Experimental PostgreSQL security state

This increment implements the first durable RequestSecurityState adapter and schema. It is not a complete authentication server or an approved deployment. No database was provisioned in production.

## Trust boundaries

Use a dedicated database, verified TLS connections, bounded statement/lock/connection timeouts, and restricted database roles. Apply migrations with a dedicated non-login schema owner through an authorized migration role. The resource worker must receive only CONNECT, schema USAGE and EXECUTE on qauth_security.authorize_request; never table writes or ownership. PUBLIC access is revoked by the migration. The identity service requires separately reviewed, restricted issuance/revocation operations. Do not expose this database function directly to clients: the Rust gate first authenticates all request inputs. Do not use a superuser as the runtime role. Review role grants before staging.

## Issuance contract

Create active scope, enrolled subject and hybrid client records. Generate a cryptographically random 128-bit grant ID encoded as 32 lowercase hex characters. Persist a grant binding tenant, issuer, subject and client, with absolute expiry. The token issuer includes authenticated tenant and grant claims. Before returning an access token, transactionally register its decrypted revocation ID, grant, exact issued-at/not-before/expiration timestamps. Never store raw tokens. No missing row authorizes a request. Persist token rows and grants before delivery; failures deny issuance. Use database time or verify that issuance clocks agree.

## Revocation and replay

The database is the source of truth. Revoke a token, grant, client, subject or tenant/issuer scope by changing its active flag to false. Resource transactions take shared locks on all matching rows; revocation updates take conflicting row locks. A request already authorized before a revocation commits may finish; resource actions are not part of this transaction. Do not reactivate revoked IDs: issue new grant/key/subject lifecycle IDs through reviewed enrollment. Multi-row control-plane operations must use a consistent lock order, handle deadlocks and fail closed. Current schema has no administrative API; direct DML is restricted to a trusted owner and staging tests.

The nonce uniqueness constraint spans all grants and access tokens for the same tenant/issuer/client. It coordinates across workers and survives restarts. The database clock is checked after lock acquisition and after nonce insertion. Nonces are never removed by this adapter; retention/partitioning must be designed with bounded clock rollback and deployment-specific safety margin before load testing. Database loss/rollback, uncertain transaction outcomes, replica lag, or failover to stale state must deny access until reconciled. Connect only to the authoritative writer; asynchronous read replicas are not sufficient. Monitor clock offset, capacity, lock latency, DB availability and backup/recovery behavior.

## Build and testing

The native feature is postgres-state (pinned postgres 0.19.14, Rust 1.85 declared floor, not yet MSRV-tested). Supply an already connected postgres::Client to PostgresSecurityState::new. The implementation uses blocking calls and one mutex per connection; use bounded worker/pool infrastructure before async HTTP integration. This first adapter deliberately avoids Redis, so correctness can be established against one durable transactional source before optimizing. It is not benchmarked or horizontally available by default.

Apply rust/migrations/0001_security_state.sql once in a disposable database. Run the dedicated integration test against a disposable database only; never use a production connection. Tests cover concurrent duplicate proofs from independent connections, missing token records, cross-tenant/grant mismatches, revocation at each scope, persistence after a new connection, and expiration. Remaining gates include verified CI, actual test results, role-separation and migration rollback tests, revocation-vs-authorization races, failover/outage tests, independent security review, bounded retention, identity-service issuance and refresh rotation.

All changes remain experimental. Legacy proof/SDK interfaces do not enforce this adapter and must not be exposed as resource authorization alternatives.

## Dedicated verification workflow

The isolated state verification workflow is pull-request-only and read-only; it uses a disposable PostgreSQL 16 service and a test-only database password. It runs native core tests and explicitly opts in to the integration test, which refuses an existing security schema or a database other than qauth_test. Each test service must be fresh. It preserves diagnostics as an artifact without suppressing failed cargo commands. The existing CI matrix remains unchanged. The integration fixture verifies privilege separation, concurrent nonce consumption from independent connections, reconnect persistence, missing/mismatched records, proof and token expiry, all five revocation levels and fail-closed connection loss. Test code is not proof of a passing run.
