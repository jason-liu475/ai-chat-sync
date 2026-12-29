"""Collect notices from verified, cached crates. Python 3.11+, no network."""
from __future__ import annotations

import hashlib
import os
import re
import tarfile
import tomllib
from pathlib import Path, PurePosixPath


ROOT = Path(__file__).resolve().parents[1]
CACHE = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry" / "cache"
OUTPUT = ROOT / "THIRD-PARTY-NOTICES.txt"
NOTICE = re.compile(r"^(?:licen[cs]e|unlicense|copying|copyright|notice|authors)(?:[-._].*)?$", re.I)
HEADER = """AI Chat Sync | Third-party notices
===================================

This inventory covers crates in Cargo.lock for Windows, macOS and Linux.
It also includes build dependencies and packages for other targets. An entry
does not mean every binary uses the package or every optional component.
The only omitted crate is r-efi 7.2.0, used by getrandom for UEFI only.

Each entry gives the upstream package, version, license expression and
references to files in the original package. Identical texts share a number.
License alternatives and third-party terms apply to their own components.
This document does not grant a license to AI Chat Sync itself.

The original, unmodified source for each listed package is available at
https://crates.io/crates/{name}/{version} using the name and version below.
In particular, the MPL-2.0 source for option-ext is available at
https://crates.io/crates/option-ext/0.2.0.

SQLite is bundled through libsqlite3-sys. SQLCipher is not enabled.
The Zstandard source tree includes alternative BSD and GPLv2 texts.
ring includes notices for BoringSSL, fiat-crypto and once_cell.

Generated offline with Python 3.11+ by running python tools/notices.py
after fetching the locked dependencies. This inventory covers the Cargo
packages, not the compiler, platform SDKs or system runtime libraries.
"""


def collect(pkg: dict) -> tuple[str, dict[str, str]]:
    name = pkg["name"]
    prefix = f"{name}-{pkg['version']}"
    for folder in sorted(CACHE.iterdir()):
        archive = folder / f"{prefix}.crate"
        if archive.is_file() and hashlib.sha256(archive.read_bytes()).hexdigest() == pkg["checksum"]:
            break
    else:
        raise RuntimeError(f"Missing or unverified cached archive for {prefix}")

    notices = {}
    with tarfile.open(archive, "r:gz") as crate:
        def read(relative: str) -> str:
            with crate.extractfile(f"{prefix}/{relative}") as file:
                return file.read().decode("utf-8-sig").replace("\r\n", "\n").strip("\n")

        meta = tomllib.loads(read("Cargo.toml"))["package"]
        if (meta["name"], meta["version"]) != (name, pkg["version"]):
            raise ValueError(f"Manifest mismatch for {prefix}")
        for entry in crate.getmembers():
            if not entry.isfile():
                continue
            path = PurePosixPath(entry.name).relative_to(prefix)
            if name == "libsqlite3-sys" and path.parts[0] == "sqlcipher":
                continue
            if NOTICE.fullmatch(path.name) or path.as_posix() == meta.get("license-file"):
                notices[path.as_posix()] = read(path.as_posix())
        if name == "libsqlite3-sys":
            source = read("sqlite3/sqlite3.h")
            if "author disclaims copyright" not in source[:512]:
                raise RuntimeError("Review the bundled SQLite copyright statement")
            notices["sqlite3/sqlite3.h (opening statement)"] = source.split("\n*******", 1)[0] + "\n*/"
        if name == "zstd-sys":
            source = read("zstd/lib/common/xxhash.h")
            notices["zstd/lib/common/xxhash.h (opening notice)"] = source.split("*/", 1)[0] + "*/"
    if not notices or not all(notices.values()):
        raise RuntimeError(f"No valid notice for {prefix}")
    return meta.get("license") or meta["license-file"], notices


def main() -> None:
    packages = tomllib.loads((ROOT / "Cargo.lock").read_text("utf-8"))["package"]
    inventory, texts = [], {}
    for pkg in packages:
        if "source" not in pkg:
            continue
        name, version = pkg["name"], pkg["version"]
        if (name, version) == ("r-efi", "7.2.0"):
            continue  # getrandom's cfg(all(target_os = "uefi", getrandom_backend = "efi_rng"))
        license_id, files = collect(pkg)
        inventory.append(f"\n{name} {version}  |  {license_id}")
        for filename, body in sorted(files.items()):
            number = texts.setdefault(body, len(texts) + 1)
            inventory.append(f"  [{number:03}] {filename}")
    output = [HEADER, "Packages\n--------", *inventory, "\n\nLicense texts and notices\n-------------------------"]
    for body, number in texts.items():
        output.extend([f"\n[{number:03}] " + "=" * 65, body])
    result = "\n".join(output) + "\n"
    if str(Path.home()).casefold() in result.casefold() or re.search(r"(?i)[a-z]:[\\/]users[\\/]", result):
        raise RuntimeError("Unexpected local profile path in notices")
    OUTPUT.write_text(result, encoding="utf-8", newline="\n")
    print(f"{OUTPUT.name}: {len(texts)} different texts, {OUTPUT.stat().st_size} bytes")


if __name__ == "__main__":
    main()
