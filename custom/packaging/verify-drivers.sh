#!/usr/bin/env bash
# The fork carries upstream's signed display driver and its protocol unchanged.
set -euo pipefail
cd "$(dirname "$0")/../.."

# Punktfunk v0.49.0. Fork checkouts have its history without the upstream tag.
baseline=1e6fdab64d1d25b85ba917602ef59da1239a1314
git diff --exit-code --stat "$baseline" HEAD -- crates/host/pf-vdisplay crates/host/pf-driver-proto
