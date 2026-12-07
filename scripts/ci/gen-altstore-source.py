#!/usr/bin/env python3
"""Generate an AltStore 2.x & SideStore compatible source JSON for PTFEnhanced iOS releases."""

from __future__ import annotations

import argparse
import datetime
import json
import pathlib
import sys


REPO = "66Leo66/PTFEnhanced"
BUNDLE_ID = "io.unom.punktfunk.enhanced"
ICON_URL = f"https://raw.githubusercontent.com/{REPO}/main/clients/decky/assets/icon.png"
SOURCE_URL = f"https://github.com/{REPO}/releases/latest/download/altstore-source.json"
MAX_VERSIONS = 12


def load_previous_versions(path: pathlib.Path | None) -> list[dict]:
    if path is None or not path.is_file():
        return []
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        for app in data.get("apps", []):
            if app.get("bundleIdentifier") == BUNDLE_ID:
                versions = app.get("versions", [])
                if isinstance(versions, list):
                    return [v for v in versions if isinstance(v, dict)]
    except Exception:
        return []
    return []


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--meta", required=True, help="Path to ios-release-meta.json")
    parser.add_argument("--tag", required=True, help="GitHub Release tag (e.g. v0.48.0-ptfenhanced.11)")
    parser.add_argument("--output", required=True, help="Output path for altstore-source.json")
    parser.add_argument("--prev", default=None, help="Optional previous altstore-source.json to keep version history")
    parser.add_argument("--notes", default="", help="Optional version changelog summary")
    args = parser.parse_args()

    meta = json.loads(pathlib.Path(args.meta).read_text(encoding="utf-8"))
    short_version = str(meta["short_version"])
    build_version = str(meta["build_version"])
    marketing_version = str(meta.get("marketing_version", short_version))
    ipa_filename = str(meta["ipa_filename"])
    size = int(meta["size"])
    sha256 = str(meta.get("sha256", ""))
    min_os = str(meta.get("min_os_version", "17.0"))

    now_iso = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    download_url = f"https://github.com/{REPO}/releases/download/{args.tag}/{ipa_filename}"
    desc = args.notes.strip() or (
        f"PTFEnhanced {args.tag} — low-latency PC streaming client with Master Password pairing, "
        "multi-address failover, embedded no-tun EasyTier, and shared Metal/egui UI."
    )

    new_entry: dict = {
        "version": short_version,
        "buildVersion": build_version,
        "marketingVersion": marketing_version,
        "date": now_iso,
        "localizedDescription": desc,
        "downloadURL": download_url,
        "size": size,
        "minOSVersion": min_os,
    }
    if sha256:
        new_entry["sha256"] = sha256

    prev_path = pathlib.Path(args.prev) if args.prev else None
    history = [
        v
        for v in load_previous_versions(prev_path)
        if not (
            str(v.get("version")) == short_version
            and str(v.get("buildVersion")) == build_version
        )
    ]
    versions = [new_entry, *history][:MAX_VERSIONS]

    source = {
        "name": "PTFEnhanced",
        "identifier": "io.unom.punktfunk.enhanced.source",
        "subtitle": "Customized Punktfunk client for iOS & iPadOS",
        "description": (
            "Official AltStore & SideStore source for PTFEnhanced — unsigned sideloadable arm64 IPA "
            "with VideoToolbox/Metal streaming, embedded no-tun EasyTier, and Master Password pairing."
        ),
        "sourceURL": SOURCE_URL,
        "iconURL": ICON_URL,
        "website": f"https://github.com/{REPO}",
        "tintColor": "#3B82F6",
        "featuredApps": [BUNDLE_ID],
        "apps": [
            {
                "name": "PTFEnhanced",
                "bundleIdentifier": BUNDLE_ID,
                "developerName": "66Leo66",
                "subtitle": "Low-latency PC streaming with EasyTier & Master Password pairing",
                "localizedDescription": (
                    "Customized Punktfunk streaming client for iOS and iPadOS 17+.\n\n"
                    "Features:\n"
                    "- Low-latency VideoToolbox/Metal streaming up to 120 Hz\n"
                    "- Zero-web-panel Master Password pairing (SPAKE2 + Argon2id)\n"
                    "- Multi-address sequential failover (Direct LAN + embedded no-tun EasyTier)\n"
                    "- Physical mouse, keyboard, and MFi/Xbox/PlayStation gamepad forwarding\n"
                    "- Live FPS, DRS quality scale, and bandwidth controls"
                ),
                "iconURL": ICON_URL,
                "tintColor": "#3B82F6",
                "category": "utilities",
                "versions": versions,
                "appPermissions": {
                    "entitlements": [],
                    "privacy": {
                        "NSLocalNetworkUsageDescription": (
                            "PTFEnhanced connects to your Punktfunk streaming hosts on your local network or EasyTier mesh."
                        ),
                        "NSMicrophoneUsageDescription": (
                            "PTFEnhanced streams your microphone audio to the connected remote host when mic uplink is enabled."
                        ),
                        "NSBluetoothAlwaysUsageDescription": (
                            "Bluetooth lets PTFEnhanced communicate with supported game controllers."
                        ),
                    },
                },
            }
        ],
        "news": [],
    }

    out_path = pathlib.Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(source, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
