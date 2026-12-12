#!/usr/bin/env python3
"""Reads flatpak-builder-lint JSON output and fails on errors not allowed.

Usage: lint-check.py REPORT.json [REPORT.json ...]
Allowed ids live in lint-allowed.txt, next to this file.
"""
import json
import pathlib
import sys


def allowed_ids():
    path = pathlib.Path(__file__).with_name("lint-allowed.txt")
    ids = set()
    for line in path.read_text().splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            ids.add(line.split()[0])
    return ids


def main(paths):
    allowed = allowed_ids()
    failed = False
    for name in paths:
        text = pathlib.Path(name).read_text().strip()
        if not text:
            print(f"{name}: error: the linter wrote no report")
            failed = True
            continue
        report = json.loads(text)
        for level in ("errors", "warnings"):
            for item in report.get(level, []):
                tag = "allowed" if item in allowed else level[:-1]
                print(f"{name}: {tag}: {item}")
                if level == "errors" and item not in allowed:
                    failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    sys.exit(main(sys.argv[1:]))
