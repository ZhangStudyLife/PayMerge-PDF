#!/usr/bin/env bash
set -euo pipefail

download_name="PayMerge-PDF-${TAG}-windows-x64.exe"
download_url="https://github.com/$GITHUB_REPOSITORY/releases/download/$TAG/$download_name"

if release=$(gh release view "$TAG" --json isDraft,targetCommitish); then
    if [[ $(jq -r .isDraft <<< "$release") == false ]]; then
        echo "$TAG is already published."
        exit 0
    fi
    [[ $(jq -r .targetCommitish <<< "$release") == "$GITHUB_SHA" ]] || {
        echo "Draft $TAG belongs to a different commit." >&2
        exit 1
    }
else
    {
        printf '[下载 %s](%s)\n\n' "$download_name" "$download_url"
        printf '[Code signing policy](https://github.com/%s/blob/main/docs/code-signing.md)\n\n' "$GITHUB_REPOSITORY"
        git log -1 --format=%B
    } > "$RUNNER_TEMP/notes.md"
    gh release create "$TAG" --draft --target "$GITHUB_SHA" --title "合票 $TAG" --notes-file "$RUNNER_TEMP/notes.md"
fi

exe=package/PayMerge-PDF.exe
cp "$exe" "package/$download_name"
gh release upload "$TAG" "package/$download_name" "$exe#应用内自动更新专用" --clobber
id=$(gh release view "$TAG" --json databaseId --jq .databaseId)
digest="sha256:$(sha256sum "$exe" | cut -d' ' -f1)"
gh api "repos/$GITHUB_REPOSITORY/releases/$id" |
    jq -e --arg tag "$TAG" --arg digest "$digest" --argjson size "$(stat -c %s "$exe")" \
        --arg url "https://github.com/$GITHUB_REPOSITORY/releases/download/$TAG/PayMerge-PDF.exe" '
        {tag_name, body, assets: [.assets[] | select(.name == "PayMerge-PDF.exe") |
            {id, name, browser_download_url: $url, digest, size}]} |
        select(.tag_name == $tag and (.assets | length) == 1 and
            .assets[0].digest == $digest and .assets[0].size == $size)
    ' > "$RUNNER_TEMP/update.json"
gh release upload "$TAG" "$RUNNER_TEMP/update.json" --clobber
gh release edit "$TAG" --draft=false
