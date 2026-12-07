"""Build and run the host-compiled firmware command-protocol tests.

Usage: python tests/host/run_host_tests.py
Needs gcc/g++ (or set CC/CXX). ArduinoJson is taken from ARDUINOJSON_INCLUDE, the PlatformIO
libdeps folder, or downloaded (single header, pinned) into tests/host/.deps.
"""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FIRMWARE = ROOT / "firmware"
ARDUINOJSON_VERSION = "7.4.3"
ARDUINOJSON_URL = (f"https://github.com/bblanchon/ArduinoJson/releases/download/"
                   f"v{ARDUINOJSON_VERSION}/ArduinoJson-v{ARDUINOJSON_VERSION}.h")


def arduinojson_include() -> Path:
    env = os.environ.get("ARDUINOJSON_INCLUDE")
    if env:
        return Path(env)
    libdeps = FIRMWARE / ".pio" / "libdeps" / "nanorp2040connect" / "ArduinoJson" / "src"
    if (libdeps / "ArduinoJson.h").exists():
        return libdeps
    deps = Path(__file__).resolve().parent / ".deps"
    header = deps / "ArduinoJson.h"
    if not header.exists():
        deps.mkdir(exist_ok=True)
        with urllib.request.urlopen(ARDUINOJSON_URL, timeout=60) as response:
            header.write_bytes(response.read())
    return deps


def main() -> int:
    cc = os.environ.get("CC") or shutil.which("gcc") or "cc"
    cxx = os.environ.get("CXX") or shutil.which("g++") or "c++"
    monocypher = FIRMWARE / "lib" / "monocypher" / "src"
    with tempfile.TemporaryDirectory() as tmp:
        obj = Path(tmp) / "monocypher.o"
        exe = Path(tmp) / ("command_tests.exe" if os.name == "nt" else "command_tests")
        subprocess.run([cc, "-std=c99", "-O1", "-Wall", "-Wextra", "-Werror", "-c",
                        str(monocypher / "monocypher.c"), "-o", str(obj)], check=True)
        subprocess.run([cxx, "-std=c++17", "-O1", "-Wall", "-Wextra", "-Werror",
                        "-I", str(FIRMWARE / "include"), "-I", str(monocypher),
                        "-I", str(arduinojson_include()),
                        str(FIRMWARE / "src" / "transport" / "CommandProtocol.cpp"),
                        str(FIRMWARE / "src" / "calibration" / "Calibration.cpp"),
                        str(Path(__file__).resolve().parent / "test_command_protocol.cpp"),
                        str(obj), "-o", str(exe)], check=True)
        result = subprocess.run([str(exe), str(ROOT / "tests" / "vectors" / "command_protocol_v1.json")])
        return result.returncode


if __name__ == "__main__":
    sys.exit(main())
