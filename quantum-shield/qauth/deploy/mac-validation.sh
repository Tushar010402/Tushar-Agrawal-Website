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
created_container=0
cleanup() {
  if [[ -n "$server_pid" ]]; then kill "$server_pid" 2>/dev/null || true; wait "$server_pid" 2>/dev/null || true; fi
  if [[ "$created_container" == "1" ]]; then docker rm -f "$container" >/dev/null 2>&1 || true; fi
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
cargo build --features http-service --bin qauth-http --bin qauth-client-v3 --bin qauth-dev-tools \
  --bin qauth-admin --bin qauth-retention 2>&1 | tee "$report/build.txt"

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

# Separate, fresh HTTP fixture database; no integration-test state reused.
docker exec "$container" createdb -U postgres qauth_http_test
for migration in "$root/rust/migrations/"*.sql; do
  docker exec -i "$container" psql -X -U postgres -d qauth_http_test -v ON_ERROR_STOP=1 < "$migration" >> "$report/migrations.txt" 2>&1
done
issuer_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
resource_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
admin_password="$(python3 -c 'import secrets; print(secrets.token_hex(24))')"
# Credentials below are random, disposable, and never printed to report.
docker exec -i "$container" psql -X -U postgres -d qauth_http_test -v ON_ERROR_STOP=1 >/dev/null <<SQL
CREATE ROLE qauth_issuer_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_resource_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_retention_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_admin_runtime NOLOGIN NOSUPERUSER;
CREATE ROLE qauth_fixture_issuer LOGIN NOSUPERUSER PASSWORD '$issuer_password';
CREATE ROLE qauth_fixture_resource LOGIN NOSUPERUSER PASSWORD '$resource_password';
CREATE ROLE qauth_fixture_admin LOGIN NOSUPERUSER PASSWORD '$admin_password';
GRANT qauth_issuer_runtime TO qauth_fixture_issuer;
GRANT qauth_resource_runtime TO qauth_fixture_resource;
GRANT qauth_admin_runtime TO qauth_fixture_admin;
REVOKE CONNECT ON DATABASE qauth_http_test FROM PUBLIC;
GRANT CONNECT ON DATABASE qauth_http_test TO qauth_fixture_issuer,qauth_fixture_resource,qauth_fixture_admin;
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
python3 "$root/deploy/mac_smoke.py" 2>&1 | tee "$report/http-python.txt"

(
  cd "$root/sdks/go"
  go build -o "$fixture/go-sdk-driver" ./cmd/v3-fixture-driver
) 2>&1 | tee "$report/go-build.txt"
QAUTH_FIXTURE_CLIENT="$fixture/go-sdk-driver" python3 "$root/deploy/mac_smoke.py" 2>&1 | tee "$report/http-go.txt"

(
  cd "$root/sdks/typescript"
  npm ci --ignore-scripts --no-audit --no-fund
  npm run typecheck
  npm run build
) 2>&1 | tee "$report/typescript-build.txt"
QAUTH_FIXTURE_CLIENT="$root/sdks/typescript/test-support/v3-fixture-driver.cjs" QAUTH_FIXTURE_WITHDRAW_APP=1 \
  python3 "$root/deploy/mac_smoke.py" 2>&1 | tee "$report/http-typescript.txt"
echo "PASS: native core, PostgreSQL and all three SDK HTTP fixture gates. Independent audit, external identity-provider and production tests are still required."
