#!/usr/bin/env bash
# Cut a release: bump (or set) the version, update Cargo.lock and CHANGELOG.md,
# commit on main, create the annotated `vX.Y.Z` tag, and push main + tag to
# trigger the Release workflow.
#
# Usage:
#   ./scripts/release.sh                    # bump patch (0.1.0 -> 0.1.1)
#   ./scripts/release.sh patch|minor|major
#   ./scripts/release.sh X.Y.Z              # complete version (vX.Y.Z also accepted)
#   ./scripts/release.sh --version X.Y.Z
#   make release-tag [version=minor|major|X.Y.Z]

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

usage() {
    cat <<'EOF'
Usage:
  ./scripts/release.sh                    # bump patch (0.1.0 -> 0.1.1)
  ./scripts/release.sh patch|minor|major
  ./scripts/release.sh X.Y.Z              # complete version (vX.Y.Z also accepted)
  ./scripts/release.sh --version X.Y.Z
  make release-tag [version=minor|major|X.Y.Z]
EOF
}

TARGET="patch"
if [[ $# -eq 1 ]]; then
    case "$1" in
        -h|--help)
            usage
            exit 0
            ;;
        --version)
            echo "error: --version requires a complete version (e.g. --version 1.2.3)" >&2
            usage >&2
            exit 1
            ;;
        *)
            TARGET="$1"
            ;;
    esac
elif [[ $# -eq 2 ]]; then
    if [[ "$1" != "--version" ]]; then
        echo "error: expected at most one argument (got $*)" >&2
        usage >&2
        exit 1
    fi
    TARGET="$2"
elif [[ $# -gt 2 ]]; then
    echo "error: expected at most one argument (got $*)" >&2
    usage >&2
    exit 1
fi

if [[ ! "$TARGET" =~ ^(patch|minor|major)$ && ! "$TARGET" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "error: expected patch, minor, major, or a complete version X.Y.Z (got '$TARGET')" >&2
    usage >&2
    exit 1
fi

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

read_current_version() {
    python3 - <<'PY'
import pathlib
import re

text = pathlib.Path("Cargo.toml").read_text()
section = re.search(
    r'(?ms)^\[workspace\.package\]\s*\n(.*?)(?=^\[|\Z)', text
)
if not section:
    raise SystemExit("could not find [workspace.package] in Cargo.toml")
match = re.search(r'(?m)^version = "([^"]+)"$', section.group(1))
if not match:
    raise SystemExit("could not find version in [workspace.package] in Cargo.toml")
print(match.group(1))
PY
}

compute_version() {
    python3 - "$1" "$2" <<'PY'
import re
import sys

current_str, target = sys.argv[1], sys.argv[2]
cur = tuple(int(part) for part in current_str.split("."))

if target in ("patch", "minor", "major"):
    major, minor, patch = cur
    if target == "major":
        new = (major + 1, 0, 0)
    elif target == "minor":
        new = (major, minor + 1, 0)
    else:
        new = (major, minor, patch + 1)
else:
    full = re.fullmatch(r"v?([0-9]+)\.([0-9]+)\.([0-9]+)", target)
    if not full:
        raise SystemExit(f"error: invalid version '{target}'")
    new = tuple(int(part) for part in full.groups())
    if new < cur:
        raise SystemExit(
            f"error: version v{'.'.join(map(str, new))} is lower than the "
            f"current version v{current_str}"
        )

print(".".join(map(str, new)))
PY
}

CURRENT_NUM="$(read_current_version)"
if [[ ! "$CURRENT_NUM" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "error: [workspace.package] version in Cargo.toml must look like X.Y.Z (got '$CURRENT_NUM')" >&2
    exit 1
fi

NUM="$(compute_version "$CURRENT_NUM" "$TARGET")"
VERSION="v${NUM}"

if [[ "$NUM" != "$CURRENT_NUM" ]]; then
    echo "Bumping crabbase version ${CURRENT_NUM} -> ${NUM}"
fi

if git rev-parse -q --verify "refs/tags/${VERSION}" >/dev/null; then
    echo "error: tag ${VERSION} already exists locally" >&2
    exit 1
fi
if git ls-remote --exit-code --tags origin "refs/tags/${VERSION}" >/dev/null 2>&1; then
    echo "error: tag ${VERSION} already exists on origin" >&2
    exit 1
fi

if [[ "$NUM" != "$CURRENT_NUM" ]]; then
    # Update the shared [workspace.package] version in Cargo.toml. All crates
    # inherit this version so health checks, the admin UI, and tests match.
    python3 - "$NUM" <<'PY'
import pathlib
import re
import sys

num = sys.argv[1]
path = pathlib.Path("Cargo.toml")
lines = path.read_text().splitlines(keepends=True)
in_section = False
replaced = False
for i, line in enumerate(lines):
    stripped = line.strip()
    if stripped == "[workspace.package]":
        in_section = True
        continue
    if in_section and stripped.startswith("["):
        break
    if in_section and re.fullmatch(r'version = "[^"]+"\s*', line):
        lines[i] = f'version = "{num}"\n'
        replaced = True
        break
if not replaced:
    raise SystemExit("could not update version in [workspace.package] in Cargo.toml")
path.write_text("".join(lines))
PY
fi

# Refresh Cargo.lock for the new package version, then verify it with --locked.
cargo check -p crabbase >/dev/null
cargo check -p crabbase --locked >/dev/null

# Regenerate CHANGELOG.md for this version and commit it with the release.
git cliff --tag "${VERSION}" --output CHANGELOG.md
git add Cargo.toml Cargo.lock CHANGELOG.md
if ! git diff --cached --quiet; then
    git commit -m "chore(release): ${VERSION}"
fi

git tag -a "${VERSION}" -m "${VERSION}"
git push origin main
git push origin "${VERSION}"

echo "Released ${VERSION}."
echo "Watch the Release workflow:"
echo "  https://github.com/ropali/crabbase/actions/workflows/release.yml"
