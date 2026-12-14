"""Generate a disposable Keycloak realm for the QAuth OIDC adapter fixture.

Secrets are random per run and passed in through the environment; nothing
secret is committed. The realm is for local qualification only.

Environment: QAUTH_KC_CLIENT_SECRET, QAUTH_KC_USER_PASSWORD,
QAUTH_KC_REDIRECT (adapter callback). Writes the realm JSON to argv[1]
with mode 0600.
"""
import json
import os
import sys

realm = {
    "realm": "qauth-dev",
    "enabled": True,
    "sslRequired": "external",  # loopback HTTP allowed only for this local realm
    "registrationAllowed": False,
    "loginWithEmailAllowed": False,
    "bruteForceProtected": True,
    "accessTokenLifespan": 300,
    "defaultSignatureAlgorithm": "RS256",
    "clients": [{
        "clientId": "qauth-adapter",
        "name": "QAuth OIDC adapter (disposable fixture)",
        "enabled": True,
        "protocol": "openid-connect",
        "publicClient": False,
        "clientAuthenticatorType": "client-secret",
        "secret": os.environ["QAUTH_KC_CLIENT_SECRET"],
        "standardFlowEnabled": True,
        "implicitFlowEnabled": False,
        "directAccessGrantsEnabled": False,
        "serviceAccountsEnabled": False,
        "redirectUris": [os.environ["QAUTH_KC_REDIRECT"]],
        "webOrigins": [],
        "attributes": {
            "pkce.code.challenge.method": "S256",
            "id.token.signed.response.alg": "RS256",
        },
    }],
    "users": [{
        "username": "qauth-fixture-user",
        "enabled": True,
        "email": "qauth-fixture-user@example.test",
        "emailVerified": True,
        "firstName": "Fixture",
        "lastName": "User",
        "credentials": [{
            "type": "password",
            "value": os.environ["QAUTH_KC_USER_PASSWORD"],
            "temporary": False,
        }],
        "requiredActions": [],
    }],
}

fd = os.open(sys.argv[1], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
with os.fdopen(fd, "w") as f:
    json.dump(realm, f)
