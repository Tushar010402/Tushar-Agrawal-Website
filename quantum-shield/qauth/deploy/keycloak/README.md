# Keycloak reference provider for the QAuth OIDC adapter

The adapter (`qauth-oidc-adapter`) is provider-independent: any OpenID
Connect provider that supports the authorization-code flow with PKCE S256,
discovery and asymmetric ID-token signatures works through configuration
alone. Self-hosted Keycloak is the reference development and integration
provider.

## Automated qualification run

```bash
QAUTH_RUN_DISPOSABLE_FIXTURE=1 QAUTH_RUN_KEYCLOAK_FIXTURE=1 bash deploy/mac-validation.sh
```

With `QAUTH_RUN_KEYCLOAK_FIXTURE=1` the harness additionally:

1. generates a realm (`make_realm.py`) with a random client secret and user
   password, mode 0600, in the private fixture directory;
2. starts `quay.io/keycloak/keycloak` on a random loopback port with that
   realm and a random bootstrap admin;
3. starts a second adapter instance for Keycloak (RS256, client secret,
   just-in-time subject provisioning because Keycloak assigns `sub` UUIDs);
4. runs `deploy/oidc_smoke.py` with `QAUTH_FIXTURE_PROVIDER=keycloak`, which
   submits Keycloak's real login form, and checks consent, CSRF/origin
   refusals, remembered consent, device enrollment and denial;
5. removes the container.

It needs Docker and about 1 GB of free disk for the image. Status: written,
**not yet executed** (the development Mac had no running Docker and too
little free disk during development).

## Adapter settings for any provider

| Variable | Meaning |
|---|---|
| `QAUTH_OIDC_ISSUER` | Exact issuer (Keycloak: `https://<host>/realms/<realm>`) |
| `QAUTH_OIDC_CLIENT_ID` / `QAUTH_OIDC_CLIENT_SECRET_FILE` | Confidential client; secret file mode 0600 |
| `QAUTH_OIDC_ALGORITHMS` | Allowed ID-token algorithms, default `RS256,PS256,ES256,EdDSA` (HMAC and `none` are refused) |
| `QAUTH_OIDC_SCOPES` | Extra scopes (space separated) besides `openid` |
| `QAUTH_OIDC_MAX_AGE` | Require re-authentication within N seconds (`auth_time` required) |
| `QAUTH_OIDC_ACR_VALUES` | Required assurance (`acr` must be one of these) |
| `QAUTH_SUBJECT_PROVISIONING` | `preregistered` (default) or `jit` (audited) |
| `QAUTH_ADAPTER_PUBLIC_URL` | External https origin of the adapter; callback is `<origin>/v3/oidc/callback` |

Register the callback as the only redirect URI at the provider, require PKCE
S256, disable implicit and password grants, and keep the client secret in a
secrets manager.
