#!/usr/bin/env bash
# Explicitly run on a development Mac after the source development handoff.
# Creates ONLY a fresh disposable local Docker database and loopback server.
set -euo pipefail
umask 077
if [[ "${QAUTH_RUN_DISPOSABLE_FIXTURE:-}" != "1" ]]; then
  echo "Set QAUTH_RUN_DISPOSABLE_FIXTURE=1 to run the disposable local fixture." >&2
  exit 1
fi
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
for cmd in cargo rustc docker python3 go node npm; do command -v "$cmd" >/dev/null || { echo "Missing prerequisite: $cmd"; exit 1; }; done
docker info >/dev/null
report="$(mktemp -d "${TMPDIR:-/tmp}/qauth-report.XXXXXXXX")"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/qauth-fixture.XXXXXXXX")"
container="qauth-mac-$(python3 -c 'import secrets; print(secrets.token_hex(8))')"
server_pid=""
idp_pid=""
adapter_pid=""
created_container=0
kc_container=""
kc_adapter_pid=""
cleanup() {
  for pid in "$server_pid" "$idp_pid" "$adapter_pid" "$kc_adapter_pid"; do
    if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  done
  if [[ "$created_container" == "1" ]]; then docker rm -f "$container" >/dev/null 2>&1 || true; fi
  if [[ -n "$kc_container" ]]; then docker rm -f "$kc_container" >/dev/null 2>&1 || true; fi
  # fixture is a unique directory created above; never a caller-provided path.
  rm -rf -- "$fixture"
  echo "Private verification logs: $report"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
cd "$root/rust"
export CARGO_TERM_COLOR=never
rustc --version | tee "$report/toolchain.txt"
cargo --version | tee -a "$report/toolchain.txt"
# Never suppress a failed build/test. Do not mutate the checkout during validation.
cargo test --lib --features http-service 2>&1 | tee "$report/core.txt"
cargo build --features oidc-adapter --bin qauth-http --bin qauth-client-v3 --bin qauth-dev-tools \
  --bin qauth-admin --bin qauth-retention --bin qauth-oidc-adapter --bin qauth-keys 2>&1 | tee "$report/build.txt"

db_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
docker run --rm -d --name "$container" -p 127.0.0.1::5432 \
  -e POSTGRES_DB=qauth_test -e POSTGRES_PASSWORD="$db_password" postgres:16 >/dev/null
created_container=1
for ((i=0;i<60;i++)); do
  if docker exec "$container" pg_isready -U postgres -d qauth_test >/dev/null 2>&1; then break; fi
  if [[ "$i" == "59" ]]; then echo "Disposable database unavailable"; exit 1; fi
  sleep 1
done
db_port="$(docker port "$container" 5432/tcp | awk -F: '/^127\.0\.0\.1:/ {print $NF;exit}')"
[[ "$db_port" =~ ^[0-9]+$ ]] || { echo "No loopback test port"; exit 1; }
export QAUTH_TEST_DATABASE_URL="host=127.0.0.1 port=$db_port user=postgres password=$db_password dbname=qauth_test sslmode=disable"
cargo test --features postgres-state --test postgres_state -- --ignored 2>&1 | tee "$report/postgres.txt"
unset QAUTH_TEST_DATABASE_URL
# Retention runs against its own fresh database (all migrations, 0001-0006).
docker exec "$container" createdb -U postgres qauth_retention_test
export QAUTH_RETENTION_TEST_DATABASE_URL="host=127.0.0.1 port=$db_port user=postgres password=$db_password dbname=qauth_retention_test sslmode=disable"
cargo test --features postgres-state --test postgres_retention -- --ignored 2>&1 | tee "$report/retention.txt"
unset QAUTH_RETENTION_TEST_DATABASE_URL
docker exec "$container" createdb -U postgres qauth_admin_test
export QAUTH_ADMIN_TEST_DATABASE_URL="host=127.0.0.1 port=$db_port user=postgres password=$db_password dbname=qauth_admin_test sslmode=disable"
cargo test --features postgres-state --test postgres_admin -- --ignored 2>&1 | tee "$report/admin.txt"
unset QAUTH_ADMIN_TEST_DATABASE_URL
docker exec "$container" createdb -U postgres qauth_adapter_test
export QAUTH_ADAPTER_TEST_DATABASE_URL="host=127.0.0.1 port=$db_port user=postgres password=$db_password dbname=qauth_adapter_test sslmode=disable"
cargo test --features postgres-state --test postgres_adapter -- --ignored 2>&1 | tee "$report/adapter.txt"
unset QAUTH_ADAPTER_TEST_DATABASE_URL
docker exec "$container" createdb -U postgres qauth_policy_test
export QAUTH_POLICY_TEST_DATABASE_URL="host=127.0.0.1 port=$db_port user=postgres password=$db_password dbname=qauth_policy_test sslmode=disable"
cargo test --features postgres-state --test postgres_policy -- --ignored 2>&1 | tee "$report/policy.txt"
unset QAUTH_POLICY_TEST_DATABASE_URL
docker exec "$container" createdb -U postgres qauth_keys_test
export QAUTH_KEYS_TEST_DATABASE_URL="host=127.0.0.1 port=$db_port user=postgres password=$db_password dbname=qauth_keys_test sslmode=disable"
cargo test --features postgres-state --test postgres_keys -- --ignored 2>&1 | tee "$report/keys.txt"
unset QAUTH_KEYS_TEST_DATABASE_URL
docker exec "$container" createdb -U postgres qauth_audit_test
export QAUTH_AUDIT_TEST_DATABASE_URL="host=127.0.0.1 port=$db_port user=postgres password=$db_password dbname=qauth_audit_test sslmode=disable"
cargo test --features postgres-state --test postgres_audit -- --ignored 2>&1 | tee "$report/audit.txt"
unset QAUTH_AUDIT_TEST_DATABASE_URL
docker exec "$container" createdb -U postgres qauth_race_test
export QAUTH_RACE_TEST_DATABASE_URL="host=127.0.0.1 port=$db_port user=postgres password=$db_password dbname=qauth_race_test sslmode=disable"
cargo test --features postgres-state --test postgres_concurrency -- --ignored 2>&1 | tee "$report/concurrency.txt"
unset QAUTH_RACE_TEST_DATABASE_URL

# Separate, fresh HTTP fixture database; no integration-test state reused.
docker exec "$container" createdb -U postgres qauth_http_test
for migration in "$root/rust/migrations/"*.sql; do
  docker exec -i "$container" psql -X -U postgres -d qauth_http_test -v ON_ERROR_STOP=1 < "$migration" >> "$report/migrations.txt" 2>&1
done
issuer_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
resource_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
admin_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
adapter_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
auditor_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
# Credentials below are random, disposable, and never printed to report.
docker exec -i "$container" psql -X -U postgres -d qauth_http_test -v ON_ERROR_STOP=1 >/dev/null <<SQL
CREATE ROLE qauth_issuer_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_resource_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_retention_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_admin_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_adapter_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_auditor_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_fixture_issuer LOGIN NOSUPERUSER PASSWORD '$issuer_password';
CREATE ROLE qauth_fixture_resource LOGIN NOSUPERUSER PASSWORD '$resource_password';
CREATE ROLE qauth_fixture_admin LOGIN NOSUPERUSER PASSWORD '$admin_password';
CREATE ROLE qauth_fixture_adapter LOGIN NOSUPERUSER PASSWORD '$adapter_password';
CREATE ROLE qauth_fixture_auditor LOGIN NOSUPERUSER PASSWORD '$auditor_password';
GRANT qauth_issuer_runtime TO qauth_fixture_issuer;
GRANT qauth_resource_runtime TO qauth_fixture_resource;
GRANT qauth_admin_runtime TO qauth_fixture_admin;
GRANT qauth_adapter_runtime TO qauth_fixture_adapter;
GRANT qauth_auditor_runtime TO qauth_fixture_auditor;
REVOKE CONNECT ON DATABASE qauth_http_test FROM PUBLIC;
GRANT CONNECT ON DATABASE qauth_http_test TO qauth_fixture_issuer,qauth_fixture_resource,qauth_fixture_admin,qauth_fixture_adapter,qauth_fixture_auditor;
SQL
docker exec -i "$container" psql -X -U postgres -d qauth_http_test -v ON_ERROR_STOP=1 \
  < "$root/deploy/roles.sql" >> "$report/migrations.txt" 2>&1

export QAUTH_FIXTURE_DEV_TOOLS="$root/rust/target/debug/qauth-dev-tools"
export QAUTH_FIXTURE_CLIENT="$root/rust/target/debug/qauth-client-v3"
export QAUTH_FIXTURE_ADMIN="$root/rust/target/debug/qauth-admin"
export QAUTH_FIXTURE_KEYS_DIR="$fixture/keys"
QAUTH_DEV_TOOLS=1 "$QAUTH_FIXTURE_DEV_TOOLS" init "$QAUTH_FIXTURE_KEYS_DIR"
export QAUTH_TENANT=mac-fixture QAUTH_IDENTITY_ADAPTER=mac-fixture-adapter
export QAUTH_ISSUER=https://qauth.example.test/
export QAUTH_TOKEN_ENDPOINT=https://qauth.example.test/v3/token
export QAUTH_RESOURCE_ENDPOINT=https://qauth.example.test/v3/resource
export QAUTH_AUDIENCE=https://resource.example.test
export QAUTH_SIGNING_KEY_FILE="$QAUTH_FIXTURE_KEYS_DIR/issuer.private.json"
export QAUTH_ENCRYPTION_KEY_FILE="$QAUTH_FIXTURE_KEYS_DIR/encryption.key"
export QAUTH_ADAPTER_PUBLIC_KEY_FILE="$QAUTH_FIXTURE_KEYS_DIR/adapter.public.json"
export QAUTH_POLICY_FILE="$root/deploy/fixture-policy.json"
export QAUTH_ISSUANCE_DATABASE_URL="host=127.0.0.1 port=$db_port user=qauth_fixture_issuer password=$issuer_password dbname=qauth_http_test"
export QAUTH_RESOURCE_DATABASE_URL="host=127.0.0.1 port=$db_port user=qauth_fixture_resource password=$resource_password dbname=qauth_http_test"
export QAUTH_ADMIN_DATABASE_URL="host=127.0.0.1 port=$db_port user=qauth_fixture_admin password=$admin_password dbname=qauth_http_test"
export QAUTH_DEV_DB_NO_TLS=1
export QAUTH_FIXTURE_CONTAINER="$container"
# Fixture policy through the versioned lifecycle (migration 0009): scope,
# publish, activate; qauth-http then reads active versions from the database.
python3 - "$root/deploy/fixture-policy.json" "$root/rust/target/debug/qauth-admin" <<'PYPOLICY'
import json, subprocess, sys
doc = json.load(open(sys.argv[1]))
base = {"tenant": "mac-fixture", "issuer": "https://qauth.example.test/"}
def admin(cmd, **extra):
    out = subprocess.run([sys.argv[2], cmd], input=json.dumps(dict(base, **extra)).encode(),
                         stdout=subprocess.PIPE, check=True).stdout
    return json.loads(out)
admin("create-scope")
pub = admin("publish-policy", policy_ref=doc["id"], document=doc)
admin("activate-policy", policy_ref=doc["id"], version=pub["version"],
      document_sha256=pub["document_sha256"])
PYPOLICY
export QAUTH_POLICY_SOURCE=database QAUTH_POLICY_REFRESH_SECONDS=1 QAUTH_POLICY_MAX_STALE_SECONDS=5
# Issuer keys from a sealed keystore (KEK file, audited registry).
export QAUTH_KEYSTORE_DIR="$fixture/keystore"
mkdir -m 700 "$QAUTH_KEYSTORE_DIR"
export QAUTH_FIXTURE_KEYS_BIN="$root/rust/target/debug/qauth-keys"
"$QAUTH_FIXTURE_KEYS_BIN" init-kek "$fixture/keystore.kek" >/dev/null
export QAUTH_KEYSTORE_KEK_FILE="$fixture/keystore.kek" QAUTH_KEYSTORE_RELOAD_SECONDS=1
"$QAUTH_FIXTURE_KEYS_BIN" generate >/dev/null
unset QAUTH_SIGNING_KEY_FILE QAUTH_ENCRYPTION_KEY_FILE
export QAUTH_FIXTURE_POLICY_DB=1
export QAUTH_FIXTURE_HTTP_PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
export QAUTH_BIND="127.0.0.1:$QAUTH_FIXTURE_HTTP_PORT"
"$root/rust/target/debug/qauth-http" > "$report/http-service.txt" 2>&1 &
server_pid=$!
python3 - <<'PY'
import os,time,urllib.request
url="http://127.0.0.1:"+os.environ["QAUTH_FIXTURE_HTTP_PORT"]+"/healthz"
opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
for _ in range(50):
    try:
        with opener.open(url,timeout=1) as r:
            if r.status==200: break
    except OSError: pass
    time.sleep(.2)
else: raise SystemExit("Disposable HTTP service did not start")
PY
# Use exactly the same HTTP fixture with all three SDK transports.
export QAUTH_NATIVE_ENGINE="$QAUTH_FIXTURE_CLIENT"
export QAUTH_FIXTURE_WITHDRAW_APP=0
QAUTH_FIXTURE_ROTATE=1 QAUTH_FIXTURE_PERSISTENT=1 python3 "$root/deploy/mac_smoke.py" 2>&1 | tee "$report/http-python.txt"

(
  cd "$root/sdks/go"
  go build -o "$fixture/go-sdk-driver" ./cmd/v3-fixture-driver
) 2>&1 | tee "$report/go-build.txt"
QAUTH_FIXTURE_CLIENT="$fixture/go-sdk-driver" python3 "$root/deploy/mac_smoke.py" 2>&1 | tee "$report/http-go.txt"

# OIDC adapter browser flow against the TEST-ONLY mock provider (before the
# TypeScript run, which withdraws the fixture application at its end).
free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'; }
idp_port="$(free_port)"; adapter_port="$(free_port)"
idp_issuer="http://127.0.0.1:$idp_port/realms/qauth-dev"
printf '%s' '{"tenant":"mac-fixture","issuer":"https://qauth.example.test/","oidc_issuer":"'"$idp_issuer"'","oidc_subject":"dev-user-1"}' \
  | "$QAUTH_FIXTURE_ADMIN" create-oidc-subject >/dev/null
python3 -c 'import secrets,base64; print(base64.urlsafe_b64encode(secrets.token_bytes(32)).rstrip(b"=").decode())' > "$fixture/adapter.secret"
python3 -c 'import secrets; print(secrets.token_hex(24))' > "$fixture/oidc-client.secret"
QAUTH_DEV_TOOLS=1 QAUTH_DEV_OIDC_ISSUER="$idp_issuer" QAUTH_DEV_OIDC_CLIENT_ID=qauth-adapter \
  QAUTH_DEV_OIDC_CLIENT_SECRET="$(cat "$fixture/oidc-client.secret")" \
  QAUTH_DEV_OIDC_REDIRECT=https://login.example.test/v3/oidc/callback QAUTH_DEV_OIDC_SUBJECT=dev-user-1 \
  "$QAUTH_FIXTURE_DEV_TOOLS" oidc-provider "127.0.0.1:$idp_port" > "$report/mock-idp.txt" 2>&1 &
idp_pid=$!
sleep 1
QAUTH_BIND="127.0.0.1:$adapter_port" QAUTH_ADAPTER_PUBLIC_URL=https://login.example.test/ \
  QAUTH_CODE_ENDPOINT="http://127.0.0.1:$QAUTH_FIXTURE_HTTP_PORT/v3/authorization-code" \
  QAUTH_DEV_ALLOW_LOOPBACK_HTTP=1 QAUTH_ADAPTER_SIGNING_KEY_FILE="$QAUTH_FIXTURE_KEYS_DIR/adapter.private.json" \
  QAUTH_ADAPTER_SECRET_FILE="$fixture/adapter.secret" \
  QAUTH_ADAPTER_DATABASE_URL="host=127.0.0.1 port=$db_port user=qauth_fixture_adapter password=$adapter_password dbname=qauth_http_test" \
  QAUTH_OIDC_ISSUER="$idp_issuer" QAUTH_OIDC_CLIENT_ID=qauth-adapter \
  QAUTH_OIDC_CLIENT_SECRET_FILE="$fixture/oidc-client.secret" QAUTH_OIDC_ALGORITHMS=EdDSA \
  "$root/rust/target/debug/qauth-oidc-adapter" > "$report/oidc-adapter.txt" 2>&1 &
adapter_pid=$!
python3 -c '
import sys,time,urllib.request
opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
for _ in range(50):
    try:
        with opener.open("http://127.0.0.1:"+sys.argv[1]+"/readyz",timeout=1) as r:
            if r.status==200: break
    except OSError: pass
    time.sleep(.2)
else: raise SystemExit("Disposable OIDC adapter did not become ready")
' "$adapter_port"
QAUTH_FIXTURE_ADAPTER_PORT="$adapter_port" QAUTH_FIXTURE_IDP_PORT="$idp_port" \
  python3 "$root/deploy/oidc_smoke.py" 2>&1 | tee "$report/oidc.txt"

# Optional: the same browser flow against a real, disposable Keycloak.
if [[ "${QAUTH_RUN_KEYCLOAK_FIXTURE:-}" == "1" ]]; then
  kc_port="$(free_port)"; kc_adapter_port="$(free_port)"
  kc_container="qauth-kc-$(python3 -c 'import secrets; print(secrets.token_hex(8))')"
  kc_client_secret="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
  kc_user_password="$(python3 -c 'import secrets; print(secrets.token_hex(16))')"
  mkdir -p "$fixture/realm"
  QAUTH_KC_CLIENT_SECRET="$kc_client_secret" QAUTH_KC_USER_PASSWORD="$kc_user_password" \
    QAUTH_KC_REDIRECT=https://login.example.test/v3/oidc/callback \
    python3 "$root/deploy/keycloak/make_realm.py" "$fixture/realm/qauth-dev.json"
  chmod 0755 "$fixture/realm"; chmod 0644 "$fixture/realm/qauth-dev.json"  # container user must read it
  docker run --rm -d --name "$kc_container" -p "127.0.0.1:$kc_port:8080" \
    -e KC_BOOTSTRAP_ADMIN_USERNAME="admin-$(python3 -c 'import secrets; print(secrets.token_hex(4))')" \
    -e KC_BOOTSTRAP_ADMIN_PASSWORD="$(python3 -c 'import secrets; print(secrets.token_hex(24))')" \
    -v "$fixture/realm:/opt/keycloak/data/import:ro" \
    "${QAUTH_KEYCLOAK_IMAGE:-quay.io/keycloak/keycloak:26.0}" start-dev --import-realm --http-port=8080 \
    --hostname="http://127.0.0.1:$kc_port" >/dev/null
  kc_issuer="http://127.0.0.1:$kc_port/realms/qauth-dev"
  python3 -c '
import sys,time,urllib.request
opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
for _ in range(180):
    try:
        with opener.open(sys.argv[1]+"/.well-known/openid-configuration",timeout=2) as r:
            if r.status==200: break
    except OSError: pass
    time.sleep(1)
else: raise SystemExit("Disposable Keycloak did not start")
' "$kc_issuer"
  printf '%s' "$kc_client_secret" > "$fixture/kc-client.secret"
  QAUTH_BIND="127.0.0.1:$kc_adapter_port" QAUTH_ADAPTER_PUBLIC_URL=https://login.example.test/ \
    QAUTH_CODE_ENDPOINT="http://127.0.0.1:$QAUTH_FIXTURE_HTTP_PORT/v3/authorization-code" \
    QAUTH_DEV_ALLOW_LOOPBACK_HTTP=1 QAUTH_ADAPTER_SIGNING_KEY_FILE="$QAUTH_FIXTURE_KEYS_DIR/adapter.private.json" \
    QAUTH_ADAPTER_SECRET_FILE="$fixture/adapter.secret" QAUTH_SUBJECT_PROVISIONING=jit \
    QAUTH_ADAPTER_DATABASE_URL="host=127.0.0.1 port=$db_port user=qauth_fixture_adapter password=$adapter_password dbname=qauth_http_test" \
    QAUTH_OIDC_ISSUER="$kc_issuer" QAUTH_OIDC_CLIENT_ID=qauth-adapter \
    QAUTH_OIDC_CLIENT_SECRET_FILE="$fixture/kc-client.secret" QAUTH_OIDC_ALGORITHMS=RS256 \
    "$root/rust/target/debug/qauth-oidc-adapter" > "$report/keycloak-adapter.txt" 2>&1 &
  kc_adapter_pid=$!
  sleep 2
  QAUTH_FIXTURE_PROVIDER=keycloak QAUTH_FIXTURE_ADAPTER_PORT="$kc_adapter_port" QAUTH_FIXTURE_IDP_PORT="$kc_port" \
    QAUTH_FIXTURE_KEYCLOAK_USER=qauth-fixture-user QAUTH_FIXTURE_KEYCLOAK_PASSWORD="$kc_user_password" \
    python3 "$root/deploy/oidc_smoke.py" 2>&1 | tee "$report/oidc-keycloak.txt"
fi

(
  cd "$root/sdks/typescript"
  npm ci --ignore-scripts --no-audit --no-fund
  npm run typecheck
  npm run build
) 2>&1 | tee "$report/typescript-build.txt"
QAUTH_FIXTURE_CLIENT="$root/sdks/typescript/test-support/v3-fixture-driver.cjs" QAUTH_FIXTURE_WITHDRAW_APP=1 \
  python3 "$root/deploy/mac_smoke.py" 2>&1 | tee "$report/http-typescript.txt"
# Every audited change made during this run must form an intact hash chain.
QAUTH_AUDITOR_DATABASE_URL="host=127.0.0.1 port=$db_port user=qauth_fixture_auditor password=$auditor_password dbname=qauth_http_test" \
  "$QAUTH_FIXTURE_ADMIN" audit-verify < /dev/null | tee "$report/audit-chain.txt" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["intact"], "audit chain broken"; print("audit chain intact:", d["events"], "events")'
echo "PASS: native core, PostgreSQL, all three SDK HTTP fixture gates and the OIDC adapter flow (mock provider). Keycloak integration (deploy/keycloak), independent audit and production tests are still required."
