# Session authentication (Track C) — status only

**The design, construction, measurements and specification of this track are
withheld from this public repository.** Track C explores compact post-quantum
session authentication. It is potentially patentable, and this GitHub
repository is public, so per the owner's instruction all of it lives in the
owner's **local-only** research workspace (no git remote) pending the IP and
disclosure decision.

## Status (2026-12-14)

- Prototype **implemented and tested** locally.
- **All security self-tests pass** (round-trip, replay, message tamper, stale
  timestamp, revocation, authenticated establishment, and a
  resource-server-cannot-forge property for the stronger option).
- Per-request size and CPU measured against the v3 hybrid-proof baseline;
  results recorded locally.

## Safe-to-state framing

The security model is the **post-quantum TLS model** — a post-quantum,
forward-secret handshake followed by classical/symmetric per-request
authentication — carried to the application layer with body binding,
distributed replay prevention and live revocation. This model is established
prior art (PQ-TLS, KEMTLS); it is **not** per-request post-quantum
authentication. The v3 hybrid-proof profile remains available and
independently enforced; there is **no** automatic downgrade, and high-value
operations keep the asymmetric per-request proof.

## Owner decision needed

Whether, and how, to disclose Track C (publication, patent filing, or keep
internal). Until then nothing from the local workspace — construction, byte
sizes, CPU figures or novelty assessment — is pushed here.
