# QAuth qualification evidence (template)

Copy this file for each formal run. Never paste secrets, tokens,
assertions or unredacted logs.

| Field | Value |
|---|---|
| Date / operator | |
| Commit (full SHA) | |
| Machine (model, CPU, RAM, free disk) | |
| OS / `uname -m` | |
| rustc / cargo | |
| Docker / PostgreSQL image digest | |
| Keycloak image digest (if run) | |
| Python / Go / Node | |

## Commands and results

| # | Command | Exit | Result / notes | Log (private path) |
|---|---|---|---|---|
| 1 | `QAUTH_RUN_DISPOSABLE_FIXTURE=1 bash deploy/mac-validation.sh` | | | |
| 2 | `QAUTH_RUN_DISPOSABLE_FIXTURE=1 QAUTH_RUN_KEYCLOAK_FIXTURE=1 bash deploy/mac-validation.sh` | | | |
| 3 | `cargo fmt -p quantum-qauth -- --check` | | | |
| 4 | `cargo clippy -p quantum-qauth --all-targets --all-features -- -D warnings` | | | |
| 5 | `cargo test --all-features` | | | |
| 6 | `cargo build --release --locked --features oidc-adapter` | | | |
| 7 | `cargo audit` (owner-approved install) | | | |
| 8 | `cargo bench --features postgres-state --bench v3_benchmarks` | | | |
| 9 | `scripts/package-native.sh <out>`, then `shasum -c SHA256SUMS` | | | |
| 10 | cargo-fuzz per target (nightly, duration) | | | |

## Harness stages (from item 1)

| Stage | Pass/Fail | Notes |
|---|---|---|
| Rust unit, property and vector tests | | |
| PostgreSQL: state, retention, admin, adapter, policy, keys, audit, concurrency | | |
| HTTP flow, Python (rotation, persistent identity, policy toggle) | | |
| HTTP flow, Go | | |
| OIDC adapter flow (mock provider) | | |
| OIDC adapter flow (Keycloak) | | |
| HTTP flow, TypeScript (application withdrawal) | | |
| End-of-run audit chain verification | | |

## Findings

| ID | Severity | Component | Description | Status / commit |
|---|---|---|---|---|

## Sign-off

Qualification status (tick one):
- [ ] Not qualified
- [ ] Qualified for pilot with the risks below
- [ ] Qualified

Accepted risks:

Owner signature / date:
