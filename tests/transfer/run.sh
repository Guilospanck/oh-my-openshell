#!/usr/bin/env bash
# The scripts sandbox_export and sandbox_import run in a sandbox (tui/core/src/transfer-*.sh)
# against real GNU tar, coreutils and findutils, in a throwaway debian container: the unit tests
# stub tar's --compare, so this is where the proof itself is checked. Needs only Docker (or
# Podman as OSH_RUNTIME=podman); creates nothing outside the container, which is removed on
# every path. Usage: tests/transfer/run.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
src="$(cd "$here/../../tui/core/src" && pwd)"
rt="${OSH_RUNTIME:-docker}"
image="${OSH_TRANSFER_IMAGE:-debian:trixie-slim}"
name="osh-transfer-tar-$$"
limit=300

to=timeout
command -v "$to" >/dev/null 2>&1 || to=gtimeout
command -v "$to" >/dev/null 2>&1 || { echo "needs timeout (coreutils; macOS: brew install coreutils)" >&2; exit 1; }

cleanup() { "$rt" rm -f "$name" >/dev/null 2>&1 || true; }
trap cleanup EXIT

"$to" -k 5 "$limit" "$rt" run --name "$name" --rm \
  -v "$src/transfer-common.sh:/osh/common.sh:ro" \
  -v "$src/transfer-export.sh:/osh/export.sh:ro" \
  -v "$src/transfer-import.sh:/osh/import.sh:ro" \
  -v "$here/cases.sh:/osh/cases.sh:ro" \
  "$image" bash /osh/cases.sh
