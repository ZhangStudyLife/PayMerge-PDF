#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname -- "$0")/.."

workspace=$(mktemp -d)
trap 'rm -rf -- "$workspace"' EXIT
export PATH="$workspace:$PATH"

download_verified() {
    local url="$1" destination="$2" sha="$3"
    curl --fail --silent --show-error --location --retry 3 "$url" -o "$destination"
    printf '%s  %s\n' "$sha" "$destination" | sha256sum --check
}

install_cargo_tool() {
    local name="$1" url="$2" sha="$3" archive="$workspace/${2##*/}"
    download_verified "$url" "$archive" "$sha"
    tar -xf "$archive" -C "$workspace" --strip-components=1 --wildcards "*/$name"
}

case "${1:-}" in
    audit)
        install_cargo_tool cargo-audit \
            https://github.com/rustsec/rustsec/releases/download/cargo-audit/v0.23.0/cargo-audit-x86_64-unknown-linux-gnu-v0.23.0.tgz \
            b77993532b253fcbf550996d7716465ec3d734d4e74e7f87bfb65a19add0fb59
        install_cargo_tool cargo-deny \
            https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.2/cargo-deny-0.22.2-x86_64-unknown-linux-musl.tar.gz \
            9f831cfb5d03a5093c0810091a7bd3b5e4724a1288cbe5718d8ce8cef2590adf
        cargo audit --file Cargo.lock
        cargo deny --locked check licenses bans
        ;;
    sbom)
        source scripts/env.sh
        raw_bom=$(mktemp --suffix=.json paymerge-sbom.XXXXXXXX)
        trap 'rm -f -- "$raw_bom"; rm -rf -- "$workspace"' EXIT
        install_cargo_tool cargo-cyclonedx \
            https://github.com/CycloneDX/cyclonedx-rust-cargo/releases/download/cargo-cyclonedx-0.5.10/cargo-cyclonedx-x86_64-unknown-linux-gnu.tar.xz \
            2e4ef64a53c0a38d4b7d805c593b5f47ecd29821e98d81e484d03abaa0edb95f
        download_verified \
            https://github.com/CycloneDX/cyclonedx-cli/releases/download/v0.33.1/cyclonedx-linux-x64 \
            "$workspace/cyclonedx" bfc8b2538da86fe239bc53658bbb63c1c8c510a293c1e6891aa5bea5d3c58746
        chmod +x "$workspace/cyclonedx"
        target=x86_64-pc-windows-gnullvm
        cargo metadata --locked --format-version 1 --features desktop --filter-platform "$target" > /dev/null
        cargo cyclonedx --target "$target" --features desktop --format json --spec-version 1.6 \
            --no-build-deps --override-filename "${raw_bom%.json}"
        git diff --exit-code -- Cargo.lock
        python3 scripts/add-embedded-components.py "$raw_bom" "$2"
        "$workspace/cyclonedx" validate --input-file "$2" --fail-on-errors
        ;;
    *)
        echo "Usage: $0 audit | sbom OUTPUT_FILE" >&2
        exit 2
        ;;
esac
