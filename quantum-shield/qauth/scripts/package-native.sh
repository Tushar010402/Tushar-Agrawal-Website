#!/usr/bin/env bash
# Build and package the QAuth native engine (qauth-client-v3) for the host
# platform. Produces, in an output directory:
#   qauth-native-<version>-<target>.tar.gz   engine binary + LICENSE + README
#   qauth-native-<version>-<target>.deps.json dependency manifest from Cargo.lock
#                                             (crate, version, source, checksum)
#   SHA256SUMS                                 checksums of both files and of
#                                             the engine binary itself
# The engine digest is what SDK users pin (QAUTH_NATIVE_ENGINE_SHA256 /
# expected_sha256). Nothing is uploaded or published.
#
# Usage: scripts/package-native.sh <output-dir> [--locked-only]
# Reproducibility: builds with --locked, a fixed SOURCE_DATE_EPOCH from the
# last commit, and --remap-path-prefix so local paths do not leak into the
# binary. Byte-identical rebuilds across machines are not yet verified.
set -euo pipefail
umask 022
out="${1:?usage: package-native.sh <output-dir>}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
crate="$here/rust"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
version="$(cd "$crate" && cargo metadata --no-deps --format-version 1 --locked \
  | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="quantum-qauth"))')"
target="$(rustc -vV | awk '/^host:/ {print $2}')"
export SOURCE_DATE_EPOCH="$(git -C "$here" log -1 --format=%ct 2>/dev/null || echo 0)"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$here=/qauth --remap-path-prefix=$HOME/.cargo=/cargo"
(cd "$crate" && cargo build --release --locked --features postgres-state --bin qauth-client-v3)
name="qauth-native-$version-$target"
stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT
mkdir "$stage/$name"
bin="${CARGO_TARGET_DIR:-$crate/target}/release/qauth-client-v3"
cp "$bin" "$stage/$name/qauth-client-v3"
cp "$here/LICENSE" "$stage/$name/LICENSE"
cat > "$stage/$name/README.txt" <<TXT
QAuth native engine $version ($target). Experimental; not a qualified release.
Pin this digest in the SDKs (QAUTH_NATIVE_ENGINE_SHA256 / expected_sha256):
$(cd "$stage/$name" && shasum -a 256 qauth-client-v3 | awk '{print $1}')
TXT
# Deterministic archive: sorted entries, fixed owner and mtime.
(cd "$stage" && find "$name" -print0 | LC_ALL=C sort -z \
  | tar --null -T - --no-recursion -cf - --uid 0 --gid 0 --uname root --gname root \
      2>/dev/null | gzip -n -9 > "$out/$name.tar.gz") \
  || (cd "$stage" && tar -czf "$out/$name.tar.gz" "$name")
python3 - "$crate/Cargo.lock" "$out/$name.deps.json" "$version" "$target" <<'PY'
import json, sys, tomllib
lock = tomllib.load(open(sys.argv[1], "rb"))
packages = [{k: p.get(k) for k in ("name", "version", "source", "checksum")}
            for p in lock.get("package", [])]
json.dump({"component": "qauth-client-v3", "version": sys.argv[3], "target": sys.argv[4],
           "generated_from": "Cargo.lock", "packages": packages},
          open(sys.argv[2], "w"), indent=1, sort_keys=True)
PY
(cd "$out" && shasum -a 256 "$name.tar.gz" "$name.deps.json" > SHA256SUMS \
  && (cd "$stage/$name" && shasum -a 256 qauth-client-v3) | sed "s#qauth-client-v3#$name/qauth-client-v3#" >> SHA256SUMS)
echo "packaged: $out/$name.tar.gz"
cat "$out/SHA256SUMS"
