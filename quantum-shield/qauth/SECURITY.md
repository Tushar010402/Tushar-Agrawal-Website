# Security policy (QAuth, experimental)

QAuth v3 on this branch is an **experimental development candidate**. No
version is supported for production use, no release has been published,
and the cryptographic design has not been independently reviewed.

## Reporting a vulnerability

Do not open a public issue or pull request. Report privately through
GitHub's private vulnerability reporting for this repository, or through
the security contact in [CONTRIBUTING.md](CONTRIBUTING.md#reporting-vulnerabilities).
Please include the commit, component, a description, the impact you
expect, and reproduction steps with synthetic data only. Never send real
credentials, tokens, keys or personal data.

The owner acknowledges reports and coordinates disclosure.
Because nothing is deployed or published, fixes land on the development
branch first, with an entry in `HANDOFF.md` and the changelog.

## Scope

**In scope:**
- the Rust crate (`rust/`) and its binaries;
- the SQL migrations and role grants;
- the v3 SDK wrappers (`sdks/*/v3`);
- the OIDC adapter;
- the deployment templates.

**Out of scope:**
- the legacy v1 APIs (feature `legacy-v1`, legacy SDK modules, WASM): they are not v3 authorization paths;
- the website;
- third-party providers (Keycloak, the PostgreSQL server, operating systems).

## Handling commitments for future releases

- Security fixes are released as patch versions with advisories that name the affected versions and the migration steps.
- Signing, issuer or adapter key compromise follows `deploy/RUNBOOK.md` §6.
- No downgrade or classical-only fallback is ever introduced as a fix.
