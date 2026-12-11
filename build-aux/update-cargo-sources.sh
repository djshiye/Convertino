#!/bin/sh
# Regenerates build-aux/cargo-sources.json from Cargo.lock.
# Run it whenever Cargo.lock changes, and commit the result.
#
# It uses flatpak-cargo-generator from flatpak/flatpak-builder-tools, fetched
# at a fixed commit, in a throw-away Python environment. Crate checksums come
# from Cargo.lock, so nothing is downloaded from crates.io here.
set -eu

tools_commit=9d86d336a39b9af38b86f114b6ce5820fe260f91
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

git clone -q https://github.com/flatpak/flatpak-builder-tools "$tmp/tools"
git -C "$tmp/tools" checkout -q "$tools_commit"
python3 -m venv "$tmp/venv"
"$tmp/venv/bin/pip" install -q aiohttp tomlkit PyYAML
"$tmp/venv/bin/python" -I "$tmp/tools/cargo/flatpak-cargo-generator.py" \
    "$root/Cargo.lock" -o "$here/cargo-sources.json"
echo "Wrote build-aux/cargo-sources.json"
