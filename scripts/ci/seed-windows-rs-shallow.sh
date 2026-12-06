#!/usr/bin/env bash
# Pre-seed Cargo's microsoft/windows-rs git db as a shallow bare repo (~36 MB vs 1.5 GB full history)
# so CI caches stay well under GitHub's 10 GB repo quota and avoid 4-minute cold git clones.
set -euo pipefail

CARGO_DIR="${CARGO_HOME:-$HOME/.cargo}"
if command -v cygpath >/dev/null 2>&1; then
  CARGO_DIR="$(cygpath -u "$CARGO_DIR")"
fi

DB="${CARGO_DIR}/git/db/windows-rs-a5de4a2dc783ec71"
REVS="$(grep -oE 'windows-rs\?rev=[0-9a-f]+#[0-9a-f]+' Cargo.lock | cut -d'#' -f2 | sort -u)"

if [ -z "$REVS" ]; then
  exit 0
fi

needs_seed=0
if [ ! -d "$DB/objects" ]; then
  needs_seed=1
else
  size_mb="$(du -sm "$DB" | awk '{print $1}')"
  if [ "${size_mb:-999}" -gt 150 ]; then
    needs_seed=1
  else
    for rev in $REVS; do
      if ! git -C "$DB" cat-file -e "${rev}^{commit}" 2>/dev/null; then
        needs_seed=1
        break
      fi
    done
  fi
fi

if [ "$needs_seed" -eq 1 ]; then
  rm -rf "$DB" "${CARGO_DIR}/git/checkouts/windows-rs-a5de4a2dc783ec71"
  mkdir -p "$DB"
  git -C "$DB" init --bare -q
  refspecs=()
  idx=0
  for rev in $REVS; do
    idx=$((idx + 1))
    refspecs+=("${rev}:refs/heads/rev${idx}")
  done
  git -C "$DB" fetch --depth=1 --no-tags -q https://github.com/microsoft/windows-rs.git "${refspecs[@]}"
  echo "Seeded shallow windows-rs git db ($(du -sh "$DB" | awk '{print $1}'))"
fi

if [ "${PTF_CI_FAST_RELEASE:-0}" = "1" ]; then
  mkdir -p "$CARGO_DIR"
  cat > "${CARGO_DIR}/config.toml" <<'EOF'
[profile.release]
lto = false
codegen-units = 16
debug = false

[profile.release.package."*"]
codegen-units = 16
EOF
fi
