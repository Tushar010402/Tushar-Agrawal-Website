# QAuth v3 measurements (development, not qualification)

`benches/v3_benchmarks.rs` (criterion) measures the operations that dominate QAuth request cost.

```bash
cargo bench --features postgres-state --bench v3_benchmarks
```

**Recorded 2026-12-14:**
- **Hardware and build:** Intel Core i9-9980HK (x86_64), macOS, rustc 1.93.0, release profile (LTO, one codegen unit), criterion with 1 s warm-up and 3 s measurement.
- **Status:** a development laptop with other work running, so these are indicative numbers, not a qualified baseline.

| Operation | Median |
|---|---|
| Hybrid key generation (Ed25519 + ML-DSA-65) | 78.5 µs |
| Access token issue (CBOR, XChaCha20-Poly1305, dual signature) | 199 µs |
| Access token validate (dual verify, decrypt, claims) | 121 µs |
| Hybrid request proof create | 201 µs |
| Hybrid request proof verify | 150 µs |
| Policy evaluation (2 rules, deny precedence) | 0.35 µs |

**Wire sizes (base64url):**

| Item | Characters |
|---|---|
| Access token | 5,219 |
| Request proof | 4,531 |
| Client hybrid public keys | 2,646 |

A protected request therefore carries about 12.4 KB of QAuth headers. The `deploy/production/nginx-qauth.conf` header budget is sized for that (`large_client_header_buffers 4 32k`), and CDNs or load balancers with smaller header limits will reject QAuth requests.

**What this does not show:**
- End-to-end latency including the database (each resource request is one `authorize_request` round trip plus the pool).
- Throughput under concurrency.
- p95/p99.
- Memory use.
- A comparison with OAuth/OIDC with DPoP or mTLS on the same hardware.

The roadmap's targets (local validation p95 ≤ 10 ms, distributed p95 ≤ 30 ms at 1,000 requests/s) remain unmeasured. A load test against the HTTP service is the next step; no load-testing tool was available offline on the development Mac.
