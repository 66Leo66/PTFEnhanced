#!/usr/bin/env bash
# Phase 4 — Upstream Sync Dry-Run Verification Script.
# Tests merging a newer upstream Punktfunk commit into a temporary detached worktree and verifies
# ZERO merge conflicts inside `custom/` and untouched `pf-vdisplay` / `pf-driver-proto`.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TARGET_REF="${1:-upstream/main}"
WORKTREE="$(mktemp -d)"

cleanup() {
  git -C "$ROOT" worktree remove --force "$WORKTREE" 2>/dev/null || rm -rf "$WORKTREE"
}
trap cleanup EXIT

echo "==> Checking upstream isolation against $TARGET_REF..."
git -C "$ROOT" worktree add --detach "$WORKTREE" HEAD >/dev/null

set +e
git -C "$WORKTREE" merge --no-commit --no-ff "$TARGET_REF"
MERGE_RC=$?
set -e

CONFLICTS="$(git -C "$WORKTREE" diff --name-only --diff-filter=U || true)"
CUSTOM_CONFLICTS="$(echo "$CONFLICTS" | grep '^custom/' || true)"

echo "Merge exit code: $MERGE_RC"
echo "All conflicts: ${CONFLICTS:-<none>}"
echo "custom/ conflicts: ${CUSTOM_CONFLICTS:-<none>}"

if [ -n "$CUSTOM_CONFLICTS" ]; then
  echo "FAIL: conflicts detected inside custom/!"
  exit 1
fi
if [ "$MERGE_RC" -ne 0 ] && [ -z "$CONFLICTS" ]; then
  exit "$MERGE_RC"
fi
bash "$ROOT/custom/packaging/verify-drivers.sh"
echo "PASS: no conflicts in custom/."
