#!/usr/bin/env bash
# Tag a release from the version in crabbase/Cargo.toml.
#
# Bump `version = "X.Y.Z"` in crabbase/Cargo.toml, refresh Cargo.lock, commit
# on main, then run this script. It reads the version, creates the annotated
# `vX.Y.Z` tag, and pushes main + the tag to trigger the Release workflow.
#
# Usage: ./scripts/release.sh
#    or: make release-tag

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [[ $# -gt 0 ]]; then
    echo "error: version is read from crabbase/Cargo.toml; no argument needed" >&2
    echo "       bump it in crabbase/Cargo.toml and commit first" >&2
    exit 1
fi

# Read the [package] version from crabbase/Cargo.toml.
NUM="$(python3 - <<'PY'
import pathlib
import re
import sys

text = pathlib.Path("crabbase/Cargo.toml").read_text()
match = re.search(r'(?m)^version = "([^"]+)"$', text)
if not match:
    raise SystemExit("could not find package version in crabbase/Cargo.toml")
print(match.group(1))
PY
)"

if [[ ! "$NUM" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "error: crabbase/Cargo.toml version must look like X.Y.Z (got '$NUM')" >&2
    exit 1
fi
VERSION="v${NUM}"

if ! command -v git-cliff >/dev/null 2>&1; then
    echo "error: git-cliff is required to update CHANGELOG.md" >&2
    echo "       install: https://git-cliff.org/docs/installation" >&2
    exit 1
fi

# Releases are cut from an up-to-date, clean main branch.
BRANCH="$(git rev-parse --abbrev-ref HEAD)"
if [[ "$BRANCH" != "main" ]]; then
    echo "error: releases must be cut from 'main' (currently on '$BRANCH')" >&2
    exit 1
fi
if [[ -n "$(git status --porcelain)" ]]; then
    echo "error: working tree is dirty; commit or stash changes first" >&2
    exit 1
fi

git fetch origin main
git pull --ff-only origin main

if git rev-parse -q --verify "refs/tags/${VERSION}" >/dev/null; then
    echo "error: tag ${VERSION} already exists locally" >&2
    exit 1
fi
if git ls-remote --exit-code --tags origin "refs/tags/${VERSION}" >/dev/null 2>&1; then
    echo "error: tag ${VERSION} already exists on origin" >&2
    exit 1
fi

# Verify the crate builds and Cargo.lock matches the manifest version.
cargo check -p crabbase --locked >/dev/null

# Regenerate CHANGELOG.md for this version and commit it with the release.
git cliff --tag "${VERSION}" --output CHANGELOG.md
git add CHANGELOG.md
if ! git diff --cached --quiet; then
    git commit -m "chore(release): ${VERSION}"
fi

git tag -a "${VERSION}" -m "${VERSION}"
git push origin main
git push origin "${VERSION}"

echo "Released ${VERSION} (from crabbase/Cargo.toml). Watch the Release workflow:"
echo "  https://github.com/ropali/crabbase/actions/workflows/release.yml"
