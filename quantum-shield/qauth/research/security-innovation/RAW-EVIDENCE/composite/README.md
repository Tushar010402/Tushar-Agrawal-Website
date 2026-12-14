# Composite (RFC 10073) raw evidence

- `conformance.jsonl`: `composite/` conformance binary vs the official LAMPS WG
  vector for id-MLDSA65-Ed25519-SHA512.
- `separability.jsonl`: separability comparison, QAuth-current vs composite.
- Vector source: `lamps-wg/draft-composite-sigs` `src/testvectors.json`
  (entry `id-MLDSA65-Ed25519-SHA512`), extracted to
  `composite/vectors/mldsa65-ed25519-sha512.json`. The composite spec is
  RFC 10073 (Standards Track, Nov 2026).
- Reproduce: `cd composite && cargo run --bin conformance && cargo run --bin separability`.
