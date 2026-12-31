#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "$0")/env.sh"
cd "$PAYMERGE_ROOT"
source scripts/download.sh
download() {
    local url="$1" file="$2" sha="$3"
    if [[ -f "$file" ]] && echo "$sha  $file" | sha256sum --check --status; then
        return
    fi
    rm -f -- "$file"
    download_file "$url" "$file" 1800
    echo "$sha  $file" | sha256sum --check
}
mkdir -p .cache/downloads .tools assets
if [[ ! -x "$CARGO_HOME/bin/rustup" ]]; then
    installer="$PAYMERGE_ROOT/.cache/downloads/rustup-init"
    curl --fail --location --retry 3 https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init.sha256 -o "$installer.sha256"
    download https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init "$installer" "$(cut -d' ' -f1 "$installer.sha256")"
    chmod +x "$installer"
    "$installer" -y --no-modify-path --profile minimal --default-toolchain 1.100.0
fi
rustup component add rustfmt clippy --toolchain 1.100.0
rustup target add x86_64-pc-windows-gnullvm --toolchain 1.100.0
if [[ ! -x .tools/llvm-mingw/bin/x86_64-w64-mingw32-clang ]]; then
    archive="$PAYMERGE_ROOT/.cache/downloads/llvm-mingw.tar.xz"
    download https://github.com/mstorsjo/llvm-mingw/releases/download/20261117/llvm-mingw-20261117-ucrt-ubuntu-22.04-x86_64.tar.xz "$archive" e7a15a49a2ea95e9f3d8a9d0cfabe5052a4b10fb4777cc54de5a8c27b64bb701
    mkdir -p .tools/llvm-mingw
    tar -xJf "$archive" --strip-components=1 -C .tools/llvm-mingw
fi
for platform in linux win; do
    if [[ "$platform" == linux ]]; then
        sha=ad5d71bf468039425f6022ddcb1e4e30059dba4f5b72c65a22cd1f9b4d9aff44
    else
        sha=10b05c6add7e0cdc5d675321b794215356c3ec48bff410c673d62a83538b798b
    fi
    archive="$PAYMERGE_ROOT/.cache/downloads/pdfium-$platform.tgz"
    download "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/$PAYMERGE_PDFIUM_VERSION/pdfium-$platform-x64.tgz" "$archive" "$sha"
    mkdir -p ".tools/pdfium-$platform"
    tar -xzf "$archive" -C ".tools/pdfium-$platform"
done
# Different host zstd versions produce different bytes even at the same level.
if [[ ! -x "$PAYMERGE_ZSTD" ]]; then
    archive="$PAYMERGE_ROOT/.cache/downloads/zstd-$PAYMERGE_ZSTD_VERSION.tar.gz"
    download "https://github.com/facebook/zstd/releases/download/v$PAYMERGE_ZSTD_VERSION/zstd-$PAYMERGE_ZSTD_VERSION.tar.gz" \
        "$archive" 2ba599ae2a257976278e7e71e998433a387bfd18aa7b78678229fd5d84f5e9b8
    zstd_dir="$PAYMERGE_ROOT/.tools/zstd-$PAYMERGE_ZSTD_VERSION"
    mkdir -p "$zstd_dir"
    tar -xzf "$archive" --strip-components=1 -C "$zstd_dir"
    # libzstd.mk otherwise splits the absolute source path at spaces.
    make -s -j4 -C "$zstd_dir/programs" LIB_SRCDIR=../lib zstd
fi
"$PAYMERGE_ZSTD" --version
python3 scripts/setup_font.py
fonttools="$PAYMERGE_ROOT/.cache/downloads/fonttools-4.69.1-py3-none-any.whl"
download "https://files.pythonhosted.org/packages/43/ef/3575cacafe63d7d78b639e815bb3637cd0a66c6365efc5aed636a92cdb12/fonttools-4.69.1-py3-none-any.whl" \
    "$fonttools" 20e9dfac71694d9eeae48bb53c877bdf43b914794d69a769940728a1929cc835
PYTHONPATH="$fonttools" python3 scripts/build_fonts.py
rustc --version
cargo --version
"$CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER" --version | head -n 1
