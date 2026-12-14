#!/bin/sh
# Finds sources in the Flatpak manifests that still say UNPINNED, downloads
# each one, and prints the sha256 to paste in. Run it on a computer that can
# reach the hosts. Exit status 1 means something is still unpinned.
#
#   build-aux/pin-sources.sh [manifest...]          list unpinned sources and hashes
#   build-aux/pin-sources.sh --check [manifest...]  only list them, for CI
#
# With no manifest named, every manifest in build-aux is checked.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
check_only=0
if [ "${1:-}" = "--check" ]; then
    check_only=1
    shift
fi
[ "$#" -eq 0 ] && set -- "$here"/*.yaml

for manifest in "$@"; do
    # An UNPINNED sha256 line, and the url line just above it.
    awk -v f="$(basename "$manifest")" '
        /url:/ { url = $2 }
        /sha256: UNPINNED/ { print f "\t" url }
    ' "$manifest" |
    while IFS="$(printf '\t')" read -r file url; do
        if [ "$check_only" = 1 ]; then
            echo "UNPINNED in $file: $url"
        else
            tmp=$(mktemp)
            if curl -sSfL -o "$tmp" "$url"; then
                echo "$file: $url"
                echo "  sha256: $(sha256sum "$tmp" | cut -d' ' -f1)"
            else
                echo "$file: could not download $url"
            fi
            rm -f "$tmp"
        fi
    done
done

# Exit 1 while anything is still unpinned.
if grep -q 'sha256: UNPINNED' "$@"; then
    exit 1
fi
