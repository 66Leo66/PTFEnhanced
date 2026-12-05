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
git -C "$WORKTREE" merge --no-commit --no-ff "$TARGET_REF" >/tmp/pf-sync-merge.log 2>&1
MERGE_RC=$?
set -e

CONFLICTS="$(git -C "$WORKTREE" diff --name-only --diff-filter=U || true)"
CUSTOM_CONFLICTS="$(echo "$CONFLICTS" | grep '^custom/' || true)"
DRIVER_TOUCHED="$(git -C "$ROOT" diff --name-only v0.48.0..HEAD -- crates/host/pf-vdisplay crates/host/pf-driver-proto || true)"

echo "Merge exit code: $MERGE_RC"
echo "All conflicts: ${CONFLICTS:-<none>}"
echo "custom/ conflicts: ${CUSTOM_CONFLICTS:-<none>}"
echo "Driver files touched vs v0.48.0: ${DRIVER_TOUCHED:-<none>}"

if [ -n "$CUSTOM_CONFLICTS" ]; then
  echo "FAIL: conflicts detected inside custom/!"
  exit 1
fi
if [ -n "$DRIVER_TOUCHED" ]; then
  echo "FAIL: pf-vdisplay or pf-driver-proto was modified!"
  exit 1
fi

echo "PASS: zero conflicts in custom/ and pf-vdisplay/pf-driver-proto remain byte-for-byte untouched."
