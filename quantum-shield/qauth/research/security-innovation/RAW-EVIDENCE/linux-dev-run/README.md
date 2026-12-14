# Linux development run at d4ea481 (R2-GPU, 2026-12-14)

**Where:** the isolated research host (container with 16 vCPU and 32 GiB). Jobs ran under `taskset 0-7` and `nice 10`. Host-wide load average was 16–19, from other tenants.

**Toolchain:** user-level tools only, installed with owner approval into a private workspace:
- rustc/cargo 1.100.1;
- PostgreSQL 16.10 (conda-forge);
- OpenJDK 21;
- TLC from the official `tla2tools.jar`, SHA-256 `a44d1d01…`, the same asset as on the Mac.

**Database:** a throwaway PostgreSQL 16 cluster on loopback TCP with SCRAM authentication and one fresh database per suite. This is the major version the formal harness uses; earlier development runs used PostgreSQL 14.

| Step | File | Result |
|---|---|---|
| TLC, 4 original + 5 key-propagation configurations | `tlc-*.txt` | Same verdicts and identical state counts to the Mac run (MC-safe 144,896 / 795,649 / depth 13) |
| `cargo test --lib --features http-service` | `lib.txt` | 54 passed |
| `conformance_vectors` + `property_v3` | `vectors-property.txt` | 5 + 11 passed |
| PostgreSQL 16 suites: state (incl. 0012 compromise race), retention, admin, adapter, policy, keys, audit, concurrency | `<suite>.txt` | **all 8 passed** |
| `cargo clippy` | `clippy.txt` | **not run**: the minimal rustup profile has no clippy component (it passed on the Mac at the same commit) |
| Double-branch accounting (TLC vs `qmc.py` generated counts) | `branch-count.txt` | Explains the gap exactly (see `research/formal/KEY-PROPAGATION.md`) |

Development evidence only; not qualification. The Docker harness, k6 load and SDK fixtures did not run on this host.
