"""Pack one release, checking the CPU, executable format and (for musl) static linkage.
Build-time helper only, no Python required on the destination device.
"""
import argparse
import hashlib
import io
from pathlib import Path
import re
import struct
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
NAME = "ai-chat-sync"
VERSION = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
CPU = {"x86_64": "x64", "aarch64": "arm64", "i686": "x86", "armv7": "armv7"}
PE = {"x64": 0x8664, "x86": 0x14C, "arm64": 0xAA64}
ELF = {"x64": 62, "x86": 3, "arm64": 183, "armv7": 40}
MACH = {"x64": 0x01000007, "arm64": 0x0100000C}


def repository_launcher(label):
    if label.startswith("windows-"):
        return "ai-chat-sync-ui.cmd", (
            b"@echo off\r\nsetlocal DisableDelayedExpansion\r\n"
            b'set "exe=%~dp0ai-chat-sync.exe"\r\n'
            b'if not exist "%exe%" set "exe=%LOCALAPPDATA%\\AIChatSync\\bin\\ai-chat-sync.exe"\r\n'
            b'"%exe%" ui\r\nif errorlevel 1 (pause & exit /b 1)\r\n'
        )
    name = "ai-chat-sync-ui.command" if label.startswith("macos-") else "ai-chat-sync-ui.sh"
    return name, b'''#!/bin/sh
set -eu
unset CDPATH
base=$(cd -P "$(dirname "$0")" && pwd -P)
exe=$base/ai-chat-sync
[ -f "$exe" ] || exe=$HOME/.local/bin/ai-chat-sync
exec "$exe" ui
'''


def check(ok, error):
    if not ok:
        raise ValueError(error)


def inspect_mach(data, cpu):
    magic, machine, subtype, filetype, count, size = struct.unpack_from("<6I", data)
    check(magic == 0xFEEDFACF and machine == MACH[cpu] and filetype == 2, "invalid Mach-O or CPU")
    pos = 32
    minimum = None
    signed = False
    libs = []
    for _ in range(count):
        cmd, length = struct.unpack_from("<II", data, pos)
        check(8 <= length <= len(data) - pos, "invalid Mach-O command")
        if cmd == 0x32:  # LC_BUILD_VERSION
            platform, minimum = struct.unpack_from("<II", data, pos + 8)
            check(platform == 1, "expected macOS")
        if cmd == 0x24:  # LC_VERSION_MIN_MACOSX
            minimum = struct.unpack_from("<I", data, pos + 8)[0]
        if cmd == 0x1D:
            off, n = struct.unpack_from("<II", data, pos + 8)
            signed = 0 < n <= len(data) - off and data[off:off + 4] == bytes.fromhex("fade0cc0")
        if cmd in (0xC, 0x80000018, 0x8000001F):
            name = struct.unpack_from("<I", data, pos + 8)[0]
            lib = data[pos + name:pos + length].split(b"\0", 1)[0].decode()
            check(lib.startswith(("/usr/lib/", "/System/Library/")), f"non-system library {lib}")
            libs.append(lib)
        pos += length
    check(pos == size + 32 and minimum and libs, "missing macOS load commands")
    check(cpu != "arm64" or signed, "unsigned arm64 image")
    print(f"{cpu} macOS target {minimum >> 16}.{minimum >> 8 & 255}, code signature={signed}, libraries={libs}")
    return machine, subtype


def universal(intel, arm):
    # Mach-O FAT_MAGIC. Align both complete, individually linked slices to 16 KiB.
    result = bytearray(struct.pack(">II", 0xCAFEBABE, 2) + bytes(40))
    for index, (cpu, data) in enumerate((("x64", intel), ("arm64", arm))):
        machine, subtype = inspect_mach(data, cpu)
        result.extend(bytes(-len(result) % 16384))
        struct.pack_into(">5I", result, 8 + 20 * index, machine, subtype, len(result), len(data), 14)
        result.extend(data)
    return bytes(result)


def inspect(target, data, arm):
    if target == "universal-apple-darwin":
        check(arm, "specify --binary Intel --arm64 AppleSilicon")
        return "macos-universal", universal(data, arm.read_bytes())
    check(not arm, "--arm64 is only for universal-apple-darwin")
    cpu = CPU[target.split("-")[0]]
    if "-windows-" in target:
        pos = struct.unpack_from("<I", data, 60)[0]
        check(data[:2] == b"MZ" and data[pos:pos + 4] == b"PE\0\0"
              and struct.unpack_from("<H", data, pos + 4)[0] == PE[cpu], "invalid PE or CPU")
        return "windows-" + cpu, data
    if target.endswith("-apple-darwin"):
        inspect_mach(data, cpu)
        return "macos-" + cpu, data
    check("-linux-" in target, "unsupported target")
    check(data[:4] == b"\x7fELF" and data[5] == 1
          and struct.unpack_from("<H", data, 18)[0] == ELF[cpu], "invalid ELF or CPU")
    label = "linux-" + cpu
    if "musl" in target:
        little = data[4] == 1
        phoff = struct.unpack_from("<I" if little else "<Q", data, 28 if little else 32)[0]
        size, count = struct.unpack_from("<HH", data, 42 if little else 54)
        check(count > 0 and all(struct.unpack_from("<I", data, phoff + i * size)[0] != 3
                                for i in range(count)), "musl binary requires a dynamic loader")
        label += "-musl"
    else:
        label += "-gnu"
    return label, data


def package(target, binary, out, arm64=None):
    label, data = inspect(target, binary.read_bytes(), arm64)
    win = label.startswith("windows-")
    exe = NAME + (".exe" if win else "")
    script = "setup.ps1" if win else "setup.sh"
    launcher, command = repository_launcher(label)
    files = {
        exe: data,
        script: (ROOT / script).read_bytes(),
        launcher: command,
        "SHA256.txt": (hashlib.sha256(data).hexdigest() + "\n").encode("ascii"),
    }
    for name in ("README.md", "README.zh-CN.md", "THIRD-PARTY-NOTICES.txt",
                 "docs/cover.svg", "docs/setup.png", "docs/setup-en.png", "docs/guide.zh-CN.md", "tools/benchmark.ps1"):
        files[name] = (ROOT / name).read_bytes()
    check(all(name.isascii() for name in files), "package paths must use ASCII characters")
    out.mkdir(parents=True, exist_ok=True)
    path = out / f"{NAME}-{VERSION}-{label}{'.zip' if win else '.tar.gz'}"
    if win:
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
            for name, blob in files.items():
                archive.writestr(name, blob)
        with zipfile.ZipFile(path) as archive:
            check(all(archive.read(n) == b for n, b in files.items()), "zip verification failed")
    else:
        check(b"\r" not in files[script], "setup.sh must use LF")
        with tarfile.open(path, "w:gz") as archive:
            for name, blob in files.items():
                info = tarfile.TarInfo(name)
                info.mode = 0o755 if name in (exe, script, launcher) else 0o644
                info.size = len(blob)
                archive.addfile(info, io.BytesIO(blob))
        with tarfile.open(path) as archive:
            check(all(archive.extractfile(n).read() == b for n, b in files.items()),
                  "tar verification failed")
            check(archive.getmember(launcher).mode == 0o755, "launcher must be executable")
    print(path.name, path.stat().st_size, hashlib.sha256(path.read_bytes()).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--arm64", type=Path)
    parser.add_argument("--out", type=Path, default=ROOT / "dist")
    package(**vars(parser.parse_args()))
