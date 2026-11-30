#!/usr/bin/env bash
set -euo pipefail
shopt -s inherit_errexit

changelog() {
    awk -v heading="## [$1]" '
        $0 == heading || index($0, heading " - ") == 1 { in_version = 1; next }
        in_version && /^## / { exit }
        in_version { print }
    ' CHANGELOG.md
}

validate_version() {
    python3 - "$VERSION" <<'PY'
import re
import sys
import tomllib

version = sys.argv[1]
if re.fullmatch(r"(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}", version) is None:
    sys.exit("Enter the stable version as X.Y.Z.")
with open("Cargo.toml", "rb") as source:
    package = tomllib.load(source)["package"]
with open("Cargo.lock", "rb") as source:
    locked = [
        item["version"] for item in tomllib.load(source)["package"]
        if item["name"] == package["name"] and "source" not in item
    ]
if version != package["version"] or locked != [version]:
    sys.exit("The requested version must match Cargo.toml and Cargo.lock.")
PY
    if ! changelog "$VERSION" | grep '[^[:space:]]' > /dev/null; then
        echo "CHANGELOG.md is missing a populated section for $VERSION." >&2
        return 1
    fi
}

release_state() {
    local releases existing tag_sha
    releases=$(gh api --paginate --slurp "repos/$GITHUB_REPOSITORY/releases?per_page=100")
    existing=$(jq -c --arg tag "$TAG" '[.[][] | select(.tag_name == $tag)] | .[0]' <<< "$releases")
    tag_sha=$(git ls-remote --tags origin "refs/tags/$TAG" "refs/tags/$TAG^{}" |
        awk -v ref="refs/tags/$TAG" '$2 == ref { tag = $1 } $2 == ref "^{}" { commit = $1 }
            END { print commit ? commit : tag }')
    if [[ -n "$tag_sha" && "$tag_sha" != "$GITHUB_SHA" ]]; then
        echo "Tag $TAG points to $tag_sha instead of $GITHUB_SHA." >&2
        return 1
    fi
    if [[ $(jq -r '.prerelease // false' <<< "$existing") == true ]]; then
        echo "$TAG is already used by a prerelease." >&2
        return 1
    fi
    if [[ $(jq -r .draft <<< "$existing") == false ]]; then
        if [[ "$tag_sha" != "$GITHUB_SHA" ]]; then
            echo "Cannot confirm the commit for published release $TAG." >&2
            return 1
        fi
        echo published
        return
    fi
    if [[ "$existing" != null ]] &&
        [[ $(jq -r .target_commitish <<< "$existing") != "$GITHUB_SHA" ]]; then
        echo "Draft $TAG belongs to a different commit." >&2
        return 1
    fi
    local newer
    newer=$(jq -r --arg tag "$TAG" '
        def version: ltrimstr("v") | split(".") | map(tonumber);
        [.[][] | select(.draft == false and .prerelease == false) | .tag_name |
            select(test("^v[0-9]+\\.[0-9]+\\.[0-9]+$")) | select(version >= ($tag | version))]
        | first // empty
    ' <<< "$releases")
    if [[ -n "$newer" ]]; then
        echo "$TAG must be newer than the published $newer." >&2
        return 1
    fi
    if [[ "$existing" == null ]]; then
        echo new
    else
        echo draft
    fi
}

if [[ ${1:-} == --plan ]]; then
    validate_version
    TAG="v$VERSION"
    build=true
    if [[ "$PUBLISH" == true ]]; then
        state=$(release_state)
        if [[ "$state" == published ]]; then
            echo "$TAG is already published."
            build=false
        fi
    fi
    printf 'tag=%s\nbuild=%s\n' "$TAG" "$build" >> "$GITHUB_OUTPUT"
    exit 0
fi

if [[ ${1:-} != --prepare-only ]]; then
    state=$(release_state)
    if [[ "$state" == published ]]; then
        echo "$TAG is already published."
        exit 0
    fi
fi

download_name="PayMerge-PDF-${TAG}-windows-x64.exe"
download_url="https://github.com/$GITHUB_REPOSITORY/releases/download/$TAG/$download_name"
exe=package/PayMerge-PDF.exe
sbom="package/PayMerge-PDF-${TAG}-windows-x64.cdx.json"
test -s "$exe"
test -s "$sbom"
cp -- "$exe" "package/$download_name"
(cd package && sha256sum -- "$download_name" > "$download_name.sha256")
{
    printf '[下载 %s](%s)\n\n' "$download_name" "$download_url"
    if [[ "$SIGNED" == true ]]; then
        printf '此版本的 EXE 已通过 SignPath 签名。\n\n'
    else
        printf '此版本的 EXE 未签名。\n\n'
    fi
    printf '[代码签名策略](https://github.com/%s/blob/%s/docs/code-signing.md)\n' "$GITHUB_REPOSITORY" "$TAG"
    changelog "${TAG#v}"
} > "$RUNNER_TEMP/notes.md"

if [[ ${1:-} == --prepare-only ]]; then
    exit 0
fi

if [[ "$state" == new ]]; then
    gh release create "$TAG" --draft --target "$GITHUB_SHA" --title "合票 $TAG" --notes-file "$RUNNER_TEMP/notes.md"
else
    gh release edit "$TAG" --title "合票 $TAG" --notes-file "$RUNNER_TEMP/notes.md"
fi
gh release upload "$TAG" "package/$download_name" "$exe#应用内自动更新专用" \
    "package/$download_name.sha256" "$sbom" --clobber
id=$(gh release view "$TAG" --json databaseId --jq .databaseId)
digest="sha256:$(cut -d' ' -f1 "package/$download_name.sha256")"
gh api "repos/$GITHUB_REPOSITORY/releases/$id" |
    jq -e --arg tag "$TAG" --arg digest "$digest" --argjson size "$(stat -c %s "$exe")" \
        --arg download "$download_name" \
        --arg url "https://github.com/$GITHUB_REPOSITORY/releases/download/$TAG/PayMerge-PDF.exe" '
        select(.draft and (.prerelease | not) and .tag_name == $tag and $size > 0 and $size <= 268435456) |
        select(any(.assets[]; .name == $download and .digest == $digest and .size == $size)) |
        {tag_name, body, assets: [.assets[] | select(.name == "PayMerge-PDF.exe") |
            {id, name, browser_download_url: $url, digest, size}]} |
        select((.assets | length) == 1 and (.assets[0].id | type == "number" and . > 0)
            and .assets[0].digest == $digest and .assets[0].size == $size)
    ' > "$RUNNER_TEMP/update.json"
gh release upload "$TAG" "$RUNNER_TEMP/update.json" --clobber
gh release edit "$TAG" --draft=false --latest
