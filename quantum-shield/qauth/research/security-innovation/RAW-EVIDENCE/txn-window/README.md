# Raw evidence: check-to-commit window model (R3, Session B)

Unedited TLC output, one file per (configuration, invariant). Analysis in
`../../../formal/TRANSACTION-WINDOW.md`; the specification is
`../../../formal/QAuthTxnWindow.tla` and the configurations sit beside it.

TLC `2026.12.13.190036`, tla2tools.jar sha256
`a44d1d017b5f3c3c3e55434793e4ab35e740d08f3da2327b4733a184f90ed8b6`
(the same jar verified in R2), OpenJDK 11.0.27 on macOS, single worker.

Two invariants are checked in separate runs because TLC stops at the first
violation; a file therefore reports on one invariant only.

| Configuration | re-check | FOR SHARE | atomic | expiry at write |
|---|---|---|---|---|
| `TW-asis` | no | no | — | no |
| `TW-forshare-only` | no | yes | — | no |
| `TW-recheck-atomic` | yes | no | yes | no |
| `TW-recheck-nonatomic` | yes | no | no | no |
| `TW-recheck-nonatomic-forshare` | yes | yes | no | no |
| `TW-full-fix` | yes | yes | no | yes |

`TW-asis-*` must fail: those runs are the model-validation step, reproducing
two counterexamples that were first measured against a running implementation.
