"""Build and run the host-compiled firmware command-protocol tests.

Usage: python tests/host/run_host_tests.py [--emit-vectors]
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
        suffix = ".exe" if os.name == "nt" else ""
        command_exe = Path(tmp) / f"command_tests{suffix}"
        radio_exe = Path(tmp) / f"radio_tests{suffix}"
        subprocess.run([cc, "-std=c99", "-O1", "-Wall", "-Wextra", "-Werror", "-c",
                        str(monocypher / "monocypher.c"), "-o", str(obj)], check=True)
        common = [cxx, "-std=c++17", "-O1", "-Wall", "-Wextra", "-Werror",
                  "-I", str(FIRMWARE / "include"), "-I", str(monocypher),
                  "-I", str(arduinojson_include())]
        transport = FIRMWARE / "src" / "transport"
        subprocess.run(common + [str(transport / "CommandProtocol.cpp"),
                                 str(FIRMWARE / "src" / "calibration" / "Calibration.cpp"),
                                 str(Path(__file__).resolve().parent / "test_command_protocol.cpp"),
                                 str(obj), "-o", str(command_exe)], check=True)
        subprocess.run(common + [str(transport / "CommandProtocol.cpp"),
                                 str(transport / "RadioSession.cpp"),
                                 str(transport / "RadioScheduler.cpp"),
                                 str(transport / "Mdns.cpp"),
                                 str(FIRMWARE / "src" / "calibration" / "Calibration.cpp"),
                                 str(Path(__file__).resolve().parent / "test_radio_session.cpp"),
                                 str(obj), "-o", str(radio_exe)], check=True)
        vectors = ROOT / "tests" / "vectors"
        if "--emit-vectors" in sys.argv:
            subprocess.run([str(radio_exe), str(vectors / "radio_session_v1.json"), "--emit"], check=True)
        result = subprocess.run([str(command_exe), str(vectors / "command_protocol_v1.json")])
        if result.returncode != 0:
            return result.returncode
        return subprocess.run([str(radio_exe), str(vectors / "radio_session_v1.json")]).returncode


if __name__ == "__main__":
    sys.exit(main())
