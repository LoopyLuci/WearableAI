"""
ARP-2040 firmware 0.4.x host protocol: `arp2040-jsonl` v1 telemetry parsing and
command-channel framing (see arp-2040/docs/docs/protocol-spec.md and command-protocol.md).

Only the unauthenticated, read-only operations are framed here. State-changing
operations (set_stream, cal_set, ...) need an X25519 pairing and a MAC, which
Studio owns; the dashboard never sends them.
"""
from __future__ import annotations

import json
import math
from typing import Any, Dict, Optional

PROFILE = "arp2040-jsonl"
PROFILE_VERSION = 1
COMMAND_VERSION = 1
MAX_DEVICE_LINE = 1024
MAX_COMMAND_LINE = 512
MAX_ID = 2**31 - 1

# Operations that need no pairing. Anything else is refused by the host.
READ_ONLY_OPS = ("ping", "info", "status", "challenge", "cal_get")


class ProtocolError(ValueError):
    pass


def _finite_triplet(value: Any, limit: float, name: str) -> list:
    if not isinstance(value, list) or len(value) != 3:
        raise ProtocolError(f"{name} must be 3 numbers")
    out = []
    for v in value:
        if isinstance(v, bool) or not isinstance(v, (int, float)) or not math.isfinite(v):
            raise ProtocolError(f"{name} must be finite numbers")
        if abs(v) > limit:
            raise ProtocolError(f"{name} out of range")
        out.append(float(v))
    return out


def parse_device_line(line: str) -> Optional[Dict[str, Any]]:
    """Parse one device line. Returns the validated record, or None if the line is not
    an arp2040-jsonl record (so callers can fall back to the legacy text parser).
    Raises ProtocolError for a JSON record that claims the profile but is invalid."""
    text = line.strip()
    if not text.startswith("{"):
        return None
    if len(text.encode("utf-8", "replace")) > MAX_DEVICE_LINE:
        raise ProtocolError("line too long")
    try:
        rec = json.loads(text)
    except ValueError:
        return None
    if not isinstance(rec, dict) or not isinstance(rec.get("type"), str):
        return None
    kind = rec["type"]
    if kind == "capabilities":
        if rec.get("protocol") != PROFILE:
            return None
        if rec.get("version") != PROFILE_VERSION:
            raise ProtocolError("unsupported profile version")
        if not isinstance(rec.get("device"), str) or not rec["device"]:
            raise ProtocolError("capabilities.device missing")
        return rec
    if kind == "imu":
        for key in ("seq", "timestamp_ms"):
            v = rec.get(key)
            if isinstance(v, bool) or not isinstance(v, int) or not 0 <= v < 2**32:
                raise ProtocolError(f"imu.{key} invalid")
        rec["accel_g"] = _finite_triplet(rec.get("accel_g"), 4.0, "accel_g")
        rec["gyro_dps"] = _finite_triplet(rec.get("gyro_dps"), 2000.0, "gyro_dps")
        return rec
    if kind == "error":
        if not isinstance(rec.get("operation"), str) or not rec["operation"].strip():
            raise ProtocolError("error.operation missing")
        if isinstance(rec.get("code"), bool) or not isinstance(rec.get("code"), int):
            raise ProtocolError("error.code invalid")
        return rec
    if kind == "resp":
        if not isinstance(rec.get("id"), int) or not isinstance(rec.get("ok"), bool):
            raise ProtocolError("resp malformed")
        return rec
    if kind == "event":
        if not isinstance(rec.get("event"), str):
            raise ProtocolError("event malformed")
        return rec
    return None


def build_command(op: str, cmd_id: int) -> str:
    """Frame an unauthenticated command as one JSON line (with trailing newline)."""
    if op not in READ_ONLY_OPS:
        raise ProtocolError(f"op {op!r} needs a pairing and is not sent by the dashboard")
    if isinstance(cmd_id, bool) or not isinstance(cmd_id, int) or not 1 <= cmd_id <= MAX_ID:
        raise ProtocolError("id must be 1..2^31-1")
    line = json.dumps({"v": COMMAND_VERSION, "id": cmd_id, "op": op}, separators=(",", ":"))
    return line + "\n"


def supports_commands(capabilities: Dict[str, Any]) -> bool:
    return capabilities.get("commands") == 1
