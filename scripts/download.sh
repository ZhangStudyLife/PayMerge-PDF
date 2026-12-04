#!/usr/bin/env bash

download_file() {
    local url="$1" destination="$2" max_time="$3"
    local request_url="$url" delay status exit_code
    local -a options=(--fail --silent --show-error --location --retry 3
        --connect-timeout 20 --max-time "$max_time" --output "$destination")

    for delay in 0 1 2; do
        if (( delay > 0 )); then
            printf 'GitHub returned HTTP 618 for %s. Retrying in %s s.\n' "$url" "$delay" >&2
            sleep "$delay"
            # Request a fresh redirect instead of reusing an expired signed URL.
            request_url="$url?cache-bust=$(date +%s%N)"
        fi

        if status=$(curl "${options[@]}" --write-out '%{http_code}' "$request_url"); then
            return 0
        else
            exit_code=$?
        fi

        if [[ "$status" != 618 || "$url" != https://github.com/*/releases/download/* ]]; then
            break
        fi
    done

    printf 'Download failed for %s (HTTP %s).\n' "$url" "$status" >&2
    return "$exit_code"
}
