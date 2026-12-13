# Shared native v3 client (experimental)

Build qauth-client-v3 with the postgres-state feature on the target host. This process uses the same Rust Ed25519 + ML-DSA-65 proof and transcript implementation as the service. The Python, Go and Node/TypeScript wrappers spawn this binary by an absolute, trusted path, without a shell or private keys on command lines. One process owns one ephemeral client keypair, retained only in the process; closing it loses that identity, so re-enrollment/reauthentication is necessary. This is a local development bridge, not a browser SDK, hardware-backed keystore, stable native ABI or fully packaged production SDK. Do not share it across users or expose its stdin/stdout over a network. Do not run an unverified binary or log IPC. Supervise timeouts and process lifecycle in the application.

Python: from qauth.v3 import NativeClient. Go: github.com/Tushar010402/qauth-go/qauth/v3. Node: NativeClient exported from TypeScript index. Each has call(operation, fields) or equivalent, plus close. All operations return JSON objects. Use the returned token request JSON unchanged in the HTTPS POST to the exact endpoint, and use the returned headers on the exact resource request. The bridge does not perform HTTP or authenticate users. HTTP clients must verify TLS, reject redirects that carry credentials, never log tokens, and handle failed/uncertain exchanges by reauthenticating rather than retrying with a new proof on spent secrets.

Operations: public_keys (returns client public components and hex key_id), pkce (verifier and S256 challenge), code_exchange (tenant, issuer, endpoint, code, verifier, application_id, redirect_uri), refresh and logout (tenant, issuer, endpoint, refresh_token, application_id), resource_headers (token, method, target, optional unpadded base64url body_base64), enrollment_proof (tenant, issuer, application_id; returns the single-use key-enrollment proof and client public keys for `qauth-admin enroll-key`, see EXPERIMENTAL-CONTROL-PLANE.md). Absent body must be distinguished from an empty body. The wrappers do not sign identity assertions, export secret keys, accept v1/v2, or fall back to classical cryptography. The legacy SDK implementations and WASM bindings are not conformant with this new profile and remain explicitly unsupported for v3. Publishing, persistent client key management, native/FFI packaging and cross-platform conformance are separate release gates.

## Persistent identity, wrapper contract and packaging (2026-12-14)

### Persistent client identity

By default the engine's hybrid key pair is ephemeral (one per process).

**How to enable it:** with `QAUTH_CLIENT_KEY_FILE`, the engine instead loads or creates a sealed identity (`src/client_identity.rs`).
- **Storage:** the public keys and key ID are in clear; the secrets are encrypted with XChaCha20-Poly1305.
- **Binding:** the associated data binds the format, `QAUTH_CLIENT_PROFILE`, key ID and creation time.
- **Wrapping key sources:**
  - **`QAUTH_CLIENT_KEK_FILE`** (default backend `kek-file`): a 0600 file. Suited to servers and BFFs; provision it from a secrets manager, systemd credentials or a TPM-sealed secret.
  - **`QAUTH_CLIENT_KEY_BACKEND=os-keychain`** (feature `os-keychain`, macOS Keychain / Windows Credential Manager): a random wrapping key kept in the OS store. Other platforms get an explicit error rather than the keyring crate's in-memory mock.

**Failure behaviour:** files are created 0600 and never overwritten. A group- or world-readable file, a missing KEK, a wrong KEK or a profile mismatch is fatal, never a silent fallback to an ephemeral key. `public_keys` reports `persistent`. The engine never exports secrets. To replace a lost or compromised identity, generate a new one and enroll it; the operator withdraws the old key.

### Wrapper contract (Python `qauth.v3`, Go `qauth/v3`, TypeScript `v3.ts`)

All three wrappers implement the same contract:
- **Path:** the engine path must be absolute.
- **Pinning:** optionally, the binary is hashed (SHA-256) before it starts and refused on mismatch: `expected_sha256` / `Options.ExpectedSHA256` / `expectedSha256`, or `QAUTH_NATIVE_ENGINE_SHA256` with `from_env` / `NewNativeClientFromEnv` / `NativeClient.fromEnv`.
- **Deadline:** every call has one (default 10 s, at most 300 s). A late, malformed, oversized (> 256 KiB) or truncated response, or an exited engine, kills the engine and makes the client unusable.
- **Process group:** on POSIX the engine runs in its own process group, and the whole group is killed.
- **Rejections:** `ok:false`, or a non-object value, is a rejection.
- **Environment:** an explicit environment can be passed, for example for a persistent identity.

**Tests:** `sdks/python/tests/test_v3.py`, `sdks/go/qauth/v3/native_test.go` and `sdks/typescript/src/v3.test.ts` drive each wrapper against misbehaving fake engines (POSIX).

### Packaging

`scripts/package-native.sh <out>` builds `qauth-client-v3` in release mode (`--locked`, `SOURCE_DATE_EPOCH` from the last commit, path remapping) and writes:
- a deterministic tarball (binary, LICENSE, README with the digest to pin);
- a dependency manifest from `Cargo.lock` (name, version, source, checksum);
- `SHA256SUMS` covering the tarball, the manifest and the binary.

**Not done:**
- Nothing is uploaded or published.
- Byte-identical rebuilds across machines are not verified.
- There is no signed provenance or full SBOM format (SPDX/CycloneDX) yet.
- Python wheels with an embedded engine, Go/Node native modules (FFI/N-API) and browser/WASM support remain out of scope. Browsers should use the OIDC adapter BFF; hybrid signing keys are not exposed to page script.

### Evidence (development run, 2026-12-14; not qualification)

- **Wrapper tests:** Python 13 (38 in the package), Go `go test -race` (v3 package), TypeScript 10 (32 in the package), all pass.
- **Engine checks:** ephemeral by default; persistent identity stable across restarts; missing KEK and profile mismatch fatal; files 0600.
- **`deploy/mac_smoke.py` with `QAUTH_FIXTURE_PERSISTENT=1`:** enrolled a sealed identity, restarted the engine, and the same key ID completed code exchange and resource access without re-enrolling.
- **Packaging:** `package-native.sh` ran on x86_64 macOS (release build, 393 locked dependencies). `SHA256SUMS` verifies, and the Python wrapper pinned the packaged engine's digest and refused a wrong pin.
