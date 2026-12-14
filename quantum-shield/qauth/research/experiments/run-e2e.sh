#!/usr/bin/env bash
# QAuth research harness: two qauth-http instances (release build) sharing one
# fresh, disposable PostgreSQL database; runs e2e.py (payments demo, distributed
# replay, revocation under load, fail-closed, k6 load, key compromise).
#
# Development research evidence only, NOT formal qualification. Synthetic
# identities, keys and payments. Requires an explicitly disposable local
# PostgreSQL cluster whose owner role may create databases and roles:
#
#   QAUTH_RUN_DISPOSABLE_FIXTURE=1 \
#   QAUTH_RESEARCH_PG_HOST=/path/to/socket-dir QAUTH_RESEARCH_PG_PORT=5432 \
#   QAUTH_RESEARCH_PG_OWNER=qauth_owner \
#   [QAUTH_RESEARCH_PG_DATA=/path/to/data QAUTH_RESEARCH_PG_OPTS='...' QAUTH_RESEARCH_PG_LOG=...] \
#   bash research/experiments/run-e2e.sh
#
# The QAUTH_RESEARCH_PG_DATA trio enables the fail-closed experiment, which
# stops and restarts that cluster: never point it at a shared database.
set -euo pipefail
umask 077
[[ "${QAUTH_RUN_DISPOSABLE_FIXTURE:-}" == 1 ]] || { echo "explicit disposable fixture opt-in required" >&2; exit 2; }
for tool in psql pg_isready k6 python3 cargo; do command -v "$tool" >/dev/null || { echo "missing $tool" >&2; exit 2; }; done
root="$(cd "$(dirname "$0")/../.." && pwd)"
host="${QAUTH_RESEARCH_PG_HOST:?}" port="${QAUTH_RESEARCH_PG_PORT:?}" owner="${QAUTH_RESEARCH_PG_OWNER:?}"
db=qauth_research_test
work="$(mktemp -d "${TMPDIR:-/tmp}/qauth-research.XXXXXX")"
export QAUTH_RESEARCH_OUT="${QAUTH_RESEARCH_OUT:-$work/results}"
echo "work directory: $work"

(cd "$root/rust" && cargo build -q --release --features http-service \
  --bin qauth-http --bin qauth-admin --bin qauth-keys --bin qauth-client-v3 --bin qauth-dev-tools)
bin="$root/rust/target/release"

pw() { python3 -c 'import secrets; print(secrets.token_hex(24))'; }
ip="$(pw)" rp="$(pw)" ap="$(pw)"
q() { psql -X -q -h "$host" -p "$port" -U "$owner" -v ON_ERROR_STOP=1 "$@"; }
q -d postgres -c "DROP DATABASE IF EXISTS $db" >/dev/null
for r in issuer resource admin auditor; do q -d postgres -c "DROP ROLE IF EXISTS qauth_research_$r" >/dev/null; done
q -d postgres -c "CREATE DATABASE $db" >/dev/null
for m in "$root/rust/migrations/"*.sql; do q -d "$db" -f "$m" >/dev/null; done
q -d "$db" >/dev/null <<SQL
DO \$\$BEGIN
 IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='qauth_issuer_runtime') THEN CREATE ROLE qauth_issuer_runtime NOLOGIN NOSUPERUSER; END IF;
 IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='qauth_resource_runtime') THEN CREATE ROLE qauth_resource_runtime NOLOGIN NOSUPERUSER; END IF;
 IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='qauth_retention_runtime') THEN CREATE ROLE qauth_retention_runtime NOLOGIN NOSUPERUSER; END IF;
 IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='qauth_admin_runtime') THEN CREATE ROLE qauth_admin_runtime NOLOGIN NOSUPERUSER; END IF;
 IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='qauth_auditor_runtime') THEN CREATE ROLE qauth_auditor_runtime NOLOGIN NOSUPERUSER; END IF;
 IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='qauth_adapter_runtime') THEN CREATE ROLE qauth_adapter_runtime NOLOGIN NOSUPERUSER; END IF;
END\$\$;
CREATE ROLE qauth_research_issuer LOGIN NOSUPERUSER PASSWORD '$ip';
CREATE ROLE qauth_research_resource LOGIN NOSUPERUSER PASSWORD '$rp';
CREATE ROLE qauth_research_admin LOGIN NOSUPERUSER PASSWORD '$ap';
CREATE ROLE qauth_research_auditor LOGIN NOSUPERUSER PASSWORD '$ap';
GRANT qauth_issuer_runtime TO qauth_research_issuer;
GRANT qauth_resource_runtime TO qauth_research_resource;
GRANT qauth_admin_runtime TO qauth_research_admin;
GRANT qauth_auditor_runtime TO qauth_research_auditor;
SQL
q -d "$db" -f "$root/deploy/roles.sql" >/dev/null

dsn() { echo "host=127.0.0.1 port=$port user=qauth_research_$1 password=$2 dbname=$db"; }
export QAUTH_RUN_DISPOSABLE_FIXTURE=1 QAUTH_DEV_DB_NO_TLS=1
export QAUTH_TENANT=mac-fixture QAUTH_IDENTITY_ADAPTER=mac-fixture-adapter
export QAUTH_ISSUER=https://qauth.example.test/
export QAUTH_TOKEN_ENDPOINT=https://qauth.example.test/v3/token
export QAUTH_RESOURCE_ENDPOINT=https://qauth.example.test/v3/resource
export QAUTH_AUDIENCE=https://resource.example.test
export QAUTH_ISSUANCE_DATABASE_URL="$(dsn issuer "$ip")"
export QAUTH_RESOURCE_DATABASE_URL="$(dsn resource "$rp")"
export QAUTH_ADMIN_DATABASE_URL="$(dsn admin "$ap")"
export QAUTH_FIXTURE_DEV_TOOLS="$bin/qauth-dev-tools" QAUTH_FIXTURE_CLIENT="$bin/qauth-client-v3"
export QAUTH_FIXTURE_ADMIN="$bin/qauth-admin" QAUTH_FIXTURE_KEYS_BIN="$bin/qauth-keys"
export QAUTH_FIXTURE_KEYS_DIR="$work/keys"
QAUTH_DEV_TOOLS=1 "$QAUTH_FIXTURE_DEV_TOOLS" init "$QAUTH_FIXTURE_KEYS_DIR"
export QAUTH_ADAPTER_PUBLIC_KEY_FILE="$QAUTH_FIXTURE_KEYS_DIR/adapter.public.json"
# Policy from the database (published and activated through the audited
# control plane); this also creates the tenant scope.
python3 - "$root/research/experiments/research-policy.json" "$QAUTH_FIXTURE_ADMIN" <<'PY'
import json, subprocess, sys
doc = json.load(open(sys.argv[1]))
base = {"tenant": "mac-fixture", "issuer": "https://qauth.example.test/"}
def admin(cmd, **extra):
    out = subprocess.run([sys.argv[2], cmd], input=json.dumps(dict(base, **extra)).encode(),
                         stdout=subprocess.PIPE, check=True).stdout
    return json.loads(out)
admin("create-scope")
pub = admin("publish-policy", policy_ref=doc["id"], document=doc)
admin("activate-policy", policy_ref=doc["id"], version=pub["version"], document_sha256=pub["document_sha256"])
PY
export QAUTH_POLICY_SOURCE=database QAUTH_POLICY_REFRESH_SECONDS=1 QAUTH_POLICY_MAX_STALE_SECONDS=5
# Issuer keys after the scope exists: generation is recorded in the audited
# key registry. Failures print the tool's JSON error.
export QAUTH_KEYSTORE_DIR="$work/keystore" QAUTH_KEYSTORE_KEK_FILE="$work/keystore.kek"
# Override (e.g. 3600) to show that compromise no longer waits for a reload.
export QAUTH_KEYSTORE_RELOAD_SECONDS="${QAUTH_KEYSTORE_RELOAD_SECONDS:-1}"
mkdir -m 700 "$QAUTH_KEYSTORE_DIR"
"$QAUTH_FIXTURE_KEYS_BIN" init-kek "$QAUTH_KEYSTORE_KEK_FILE" >/dev/null
"$QAUTH_FIXTURE_KEYS_BIN" generate > "$work/keys-generate.json" || { cat "$work/keys-generate.json" >&2; exit 1; }
# Persistent sealed client identity, shared by the parallel proof generators.
"$QAUTH_FIXTURE_KEYS_BIN" init-kek "$work/client.kek" >/dev/null
export QAUTH_CLIENT_KEY_FILE="$work/client.identity" QAUTH_CLIENT_KEK_FILE="$work/client.kek"
# Research features under test; rate limit raised for the load experiment only.
export QAUTH_EXPERIMENTAL_COMPACT=1 QAUTH_DEMO_PAYMENTS=1
export QAUTH_RATE_LIMIT_RPS=100000 QAUTH_RATE_LIMIT_BURST=1000000

free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'; }
export QAUTH_RESEARCH_PORT_A="$(free_port)" QAUTH_RESEARCH_PORT_B="$(free_port)"
QAUTH_BIND="127.0.0.1:$QAUTH_RESEARCH_PORT_A" "$bin/qauth-http" > "$work/instance-a.log" 2>&1 &
pid_a=$!
QAUTH_BIND="127.0.0.1:$QAUTH_RESEARCH_PORT_B" "$bin/qauth-http" > "$work/instance-b.log" 2>&1 &
pid_b=$!
trap 'kill $pid_a $pid_b 2>/dev/null; wait $pid_a $pid_b 2>/dev/null; echo "logs: $work"' EXIT
export QAUTH_RESEARCH_PID_A=$pid_a
for p in "$QAUTH_RESEARCH_PORT_A" "$QAUTH_RESEARCH_PORT_B"; do
  for _ in $(seq 50); do curl -sf "http://127.0.0.1:$p/healthz" >/dev/null && break; sleep 0.2; done
done
python3 "$root/research/experiments/e2e.py"
QAUTH_AUDITOR_DATABASE_URL="$(dsn auditor "$ap")" "$QAUTH_FIXTURE_ADMIN" audit-verify < /dev/null \
  | python3 -c 'import json,sys; d=json.load(sys.stdin); print("audit chain intact:", d["intact"], d["events"], "events"); sys.exit(0 if d["intact"] else 1)'
if grep -qiE 'QAuth [A-Za-z0-9_-]{40}|QAuth-Ref [A-Za-z0-9_-]{43}|refresh_token|x-qauth-proof' "$work"/instance-*.log; then
  echo "SECRET-LIKE CONTENT IN SERVICE LOGS" >&2; exit 1
fi
echo "no tokens, references or proofs in service logs"
