# Experimental issuer key lifecycle (keystore + migration 0010)

Status: experimental, development-run evidence only. Not independently reviewed.

## Key sets

A key set is one Ed25519 + ML-DSA-65 signing pair plus the XChaCha20-Poly1305 key that encrypts claims of tokens signed with it. It is identified by the hybrid key ID (`QAUTH-V3.md` §2) that every QToken header already carries, so rotation changes no wire format.

| Bound | Meaning |
|---|---|
| `not_before` | First moment the set may sign or verify. It cannot be backdated by more than 60 s at generation. |
| `sign_until` | Issuance stops. At any time, the newest set inside its signing window signs. With none, issuance fails closed. |
| `verify_until` | Tokens naming this key stop validating. It must be at least `sign_until + 600 s (access-token lifetime) + 300 s (max skew)`, so rotation overlap is bounded by the token lifetime. |

**Compromise.** `qauth-keys retire <id> --compromised` sets both `sign_until` and `verify_until` to the present. From the moment the registry update commits, every token naming the key is refused on every instance: the resource gate reads the registry inside its atomic authorization transaction (`authorize_request_keyed`, migration 0012), serialized with the compromise update by row locks. The local keyring catches up at the next keystore reload (`QAUTH_KEYSTORE_RELOAD_SECONDS`, default 30), but no longer bounds the exposure. Before 0012 an instance kept accepting until a successful reload, and indefinitely while reloads failed (`research/formal/KEY-PROPAGATION.md`). Keys absent from the registry (legacy key-file mode) are not covered. Grants survive: refresh issues new tokens under the current key. Revoke grants separately if the compromise also exposed sessions.

**Planned retirement.** `--planned` stops signing at `--at` and keeps the minimum verification overlap. Windows only ever shrink.

## Storage

The keystore directory (0700) holds one `<key_id>.keyset.json` (0600) per set:
- The public keys and window are in clear.
- The secrets are sealed with XChaCha20-Poly1305 under a 32-byte key-encryption key (KEK).
- The associated data binds the format, key ID and all bounds, so validity cannot be extended, shortened or swapped without the KEK. Opening also checks that the secrets derive the declared key ID.

The KEK comes from a `KeyWrapper`. `SoftwareKek` reads a 0600 file. **A cloud KMS or HSM wrapper is not bundled; this is blocked on the owner choosing a provider.** It implements the same two-method trait, and should also handle the ML-DSA limitation noted in the roadmap (most HSMs cannot sign ML-DSA, so the realistic design is KMS-wrapped software keys, not HSM-resident signing).

## Operation

| Command | Effect |
|---|---|
| `qauth-keys init-kek <path>` | Random KEK file (0600, never overwrites) |
| `qauth-keys generate [--activate-in S] [--sign-for S]` | New sealed set (default: active now, signs 90 days), registered in the audited registry. Without the registry the file is deleted again. |
| `qauth-keys retire <key_id> --planned\|--compromised [--at T]` | Atomic re-seal (temp file + rename), then registry update (`key_retire` / `key_compromise`) |
| `qauth-keys list` | Public windows and status (no KEK needed) |

**`qauth-http`:**
- **Keystore mode:** set `QAUTH_KEYSTORE_DIR` and `QAUTH_KEYSTORE_KEK_FILE`. The legacy single-file mode (`QAUTH_SIGNING_KEY_FILE` + `QAUTH_ENCRYPTION_KEY_FILE`) becomes one set without expiry.
- **Reloads:** the keystore is reloaded periodically. A failed reload keeps the previous ring and logs. `/readyz` turns 503 after three missed reload intervals, or when no key can sign.
- **Metadata:** `/.well-known/qauth-configuration` publishes every set still able to verify, with status and windows, plus the current signing key in the top-level fields.

**Registry (migration 0010).** `issuer_keys` stores public keys and windows only. `admin_record_issuer_key` refuses window growth, key changes and un-compromising, and audits `key_generate`, `key_retire` and `key_compromise`.

## Evidence (development run, 2026-12-14; not qualification)

- **`keystore` unit tests:** seal/open; wrong KEK; validity extension and swapped secrets refused; overlap floor; no backdating; rotation selection; compromise; planned retirement; duplicate IDs.
- **`tests/postgres_keys.rs`:** shrink-only, immutable keys, sticky compromise, role boundary, audit sequence.
- **`deploy/mac_smoke.py` with `QAUTH_FIXTURE_ROTATE=1`, through `qauth-http`:**
  - generated a second key;
  - new tokens carried the new key ID while old tokens still verified;
  - a refresh moved the old grant onto the new key;
  - compromise retirement made old-key tokens fail (401) and removed the key from metadata.

## Open

- **KMS/HSM wrapper:** blocked on a provider decision.
- **Multiple claims-encryption keys per audience or tenant:** today, one per key set.
- **Adapter-key rotation:** `qauth-http` pins one adapter public key; rotating it means a configuration change plus restart.
- **Reload on signal:** not implemented.
- **Key backup and recovery drills:** not run.
