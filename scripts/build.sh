#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "$0")/env.sh"
cd "$PAYMERGE_ROOT"
python3 scripts/prepare_bundle.py
version="$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["packages"][0]["version"])')"
# Do not embed local home directories, CI runner paths or the wall-clock link time.
# Use Cargo's unit separator so workspace paths containing spaces remain one flag.
if [[ -n ${CARGO_ENCODED_RUSTFLAGS:-} ]]; then
    IFS=$'\x1f' read -ra rustflags <<< "$CARGO_ENCODED_RUSTFLAGS"
else
    read -ra rustflags <<< "${RUSTFLAGS:-}"
fi
rustflags+=("--remap-path-prefix=$PAYMERGE_ROOT=." "--remap-path-prefix=$CARGO_HOME/registry/src=/registry"
    "-Clink-arg=-Wl,--no-insert-timestamp")
CARGO_ENCODED_RUSTFLAGS=$(IFS=$'\x1f'; printf '%s' "${rustflags[*]}")
export CARGO_ENCODED_RUSTFLAGS
cargo build --locked --release --target x86_64-pc-windows-gnullvm --bin paymerge-pdf
source_exe="$PAYMERGE_ROOT/target/x86_64-pc-windows-gnullvm/release/paymerge-pdf.exe"
chmod u+rx "$source_exe"
package="$PAYMERGE_ROOT/dist/PayMerge-PDF-$version-windows-x64"
mkdir -p "$package"
cp "$source_exe" "$package/PayMerge-PDF.exe"
chmod u+rx "$package/PayMerge-PDF.exe"
python3 - "$package" <<'PY'
from pathlib import Path
import hashlib, os, sys
root = Path(sys.argv[1])
assert [p.name for p in root.iterdir()] == ['PayMerge-PDF.exe'], 'Single-file distribution must contain only the EXE'
executable = root / 'PayMerge-PDF.exe'
payload = executable.read_bytes()
for name in ('PAYMERGE_ROOT', 'CARGO_HOME'):
    assert os.fsencode(os.environ[name]) not in payload, f'Build path from {name} leaked into EXE'
print('Single EXE:', executable)
print('Bytes:', len(payload))
print('SHA256:', hashlib.sha256(payload).hexdigest())
PY
