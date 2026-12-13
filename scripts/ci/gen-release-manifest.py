#!/usr/bin/env python3
"""Generate a static non-API release manifest for PTFEnhanced update checkers."""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import pathlib
import sys

REPO = "66Leo66/PTFEnhanced"
EXCLUDED = {"SHA256SUMS.txt", "ptfenhanced-release.json"}


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dir", required=True, help="Directory holding release assets")
    parser.add_argument("--tag", required=True, help="Release tag (e.g. v0.49.0-ptfenhanced.1)")
    parser.add_argument("--output", required=True, help="Output path for ptfenhanced-release.json")
    args = parser.parse_args()

    asset_dir = pathlib.Path(args.dir)
    tag = args.tag.strip()
    version = tag[1:] if tag.startswith(("v", "V")) else tag
    now_iso = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    assets = []
    for path in sorted(asset_dir.iterdir(), key=lambda p: p.name):
        if not path.is_file() or path.name in EXCLUDED:
            continue
        assets.append(
            {
                "name": path.name,
                "size": path.stat().st_size,
                "sha256": sha256_file(path),
                "browser_download_url": (
                    f"https://github.com/{REPO}/releases/download/{tag}/{path.name}"
                ),
            }
        )

    manifest = {
        "schema": 1,
        "tag_name": tag,
        "version": version,
        "published_at": now_iso,
        "html_url": f"https://github.com/{REPO}/releases/tag/{tag}",
        "assets": assets,
    }

    out = pathlib.Path(args.output)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
