"""Check the two Kotlin bridges against the native libraries in the final APK."""

import re
import subprocess
import sys
import tempfile
import zipfile


BRIDGES = {
    "io.unom.punktfunk.custom.CustomUiBridge": "libpf_custom_android_ui.so",
    "io.unom.punktfunk.kit.NativeBridge": "libpunktfunk_android.so",
}


def exports(path):
    symbols = subprocess.check_output(["readelf", "--dyn-syms", "--wide", path], text=True)
    return set(re.findall(r"\bFUNC\s+GLOBAL\s+DEFAULT\s+\d+\s+(Java_\w+)", symbols))


def methods(apk, bridge):
    dex = subprocess.check_output(
        ["apkanalyzer", "dex", "code", "--class", bridge, apk], text=True
    )
    names = re.findall(r"^\.method [^\n(]*\bnative\s+([^\s(]+)\(", dex, re.MULTILINE)
    if not names or len(names) != len(set(names)):
        raise SystemExit(f"expected distinct native methods in {bridge}")
    return names


def verify(apk):
    with zipfile.ZipFile(apk) as archive, tempfile.TemporaryDirectory() as directory:
        libraries = {
            lib: exports(archive.extract(f"lib/arm64-v8a/{lib}", directory))
            for lib in BRIDGES.values()
        }
    for bridge, expected in BRIDGES.items():
        names = methods(apk, bridge)
        for name in names:
            symbol = f"Java_{bridge.replace('.', '_')}_{name.replace('_', '_1')}"
            # The UI and decoder keep separate state. Only the owning library may bind a call.
            owners = [lib for lib, symbols in libraries.items() if symbol in symbols]
            if owners != [expected]:
                found = ", ".join(owners) or "no library"
                raise SystemExit(f"expected {bridge}.{name} in {expected} alone, found {found}")
        print(f"Verified {len(names)} native methods in {expected}")


if __name__ == "__main__":
    verify(sys.argv[1])
