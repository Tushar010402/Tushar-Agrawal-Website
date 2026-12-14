# ACVP conformance raw evidence

- `acvp-mldsa65.jsonl`: output of `conformance/` (one JSON object per suite, then the interop matrix and OVERALL).
- Vectors: NIST `usnistgov/ACVP-Server`, `gen-val/json-files/ML-DSA-{keyGen,sigGen,sigVer}-FIPS204/internalProjection.json`, FIPS204 revision, ACVP-Server `master` at commit `c719d09ba78c58c8a2083f0967c23fafb2e088bc` (2026-12-01). The `internalProjection.json` files carry the expected results.
- The vector files are ~25 MB and are not committed. Reproduce:
  ```bash
  for s in keyGen sigGen sigVer; do mkdir -p ML-DSA-$s-FIPS204; \
    curl -sSfL -o ML-DSA-$s-FIPS204/internalProjection.json \
    https://raw.githubusercontent.com/usnistgov/ACVP-Server/master/gen-val/json-files/ML-DSA-$s-FIPS204/internalProjection.json; done
  cd <repo>/quantum-shield/qauth/research/security-innovation/conformance
  cargo run -- <dir with the three ML-DSA-*-FIPS204 folders>
  ```
