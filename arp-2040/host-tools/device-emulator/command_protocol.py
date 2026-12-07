"""Host-side reference for the arp2040 command channel v1 and a device simulator.

The simulator mirrors firmware/src/transport/CommandProtocol.cpp so hosts (Studio,
MCP, tests) can be exercised without hardware. See docs/docs/command-protocol.md.
"""
from __future__ import annotations

import hashlib
import hmac
import json
import os
import time
from dataclasses import dataclass, field
from typing import Callable, Dict, List, Optional

from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey, X25519PublicKey
from cryptography.hazmat.primitives import serialization

COMMAND_PROTOCOL_VERSION = 1
MAX_COMMAND_LINE = 512
MAX_PAIRINGS = 4
CHALLENGE_TTL_MS = 30_000
PAIRING_TIMEOUT_MS = 60_000
PAIR_GESTURE_MS = 1_500
RESET_GESTURE_MS = 5_000
FACE_DOWN_Z_G = -0.8
PAIR_KEY_LABEL = b"arp2040-pair-v1"
PAIR_CODE_LABEL = b"arp2040-pair-code-v1"
CMD_MAC_LABEL = b"arp2040-cmd-v1\n"
MAC_MARKER = ',"mac":"'
FIRMWARE_VERSION = "0.4.0"
OPS = ["ping", "info", "status", "challenge", "set_stream", "pair_begin", "pair_confirm",
       "pair_cancel", "unpair", "reset_pairings", "reset_confirm", "set_confirm_mode",
       "cal_get", "cal_set", "cal_reset"]
# Pairing, its confirmation and the confirmation-mode switch are accepted over USB only.
USB_ONLY_OPS = {"pair_begin", "pair_confirm", "reset_pairings", "reset_confirm", "set_confirm_mode"}
CONFIRM_MODES = ("host", "face_down")
# Calibration profile (firmware 0.4.0, docs/CALIBRATION.md). Same members, defaults and ranges.
CAL_DEFAULTS = {"ab": [0.0, 0.0, 0.0], "as": [1.0, 1.0, 1.0], "gb": [0.0, 0.0, 0.0], "mount": "+x+y+z",
                "lpf_hz": 0.0, "rate_hz": 20, "roll0": 0.0, "pitch0": 0.0, "stride_m": 0.0,
                "height_cm": 0, "speed_scale": 1.0}


def _num(value) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and value == value


def _mount_valid(text) -> bool:
    if not isinstance(text, str) or len(text) != 6:
        return False
    axes, signs = [], 1
    for i in range(3):
        sign, axis = text[2 * i], text[2 * i + 1].lower()
        if sign not in "+-" or axis not in "xyz":
            return False
        axes.append("xyz".index(axis))
        signs *= -1 if sign == "-" else 1
    if sorted(axes) != [0, 1, 2]:
        return False
    inversions = sum(1 for i in range(3) for j in range(i + 1, 3) if axes[i] > axes[j])
    return (1 if inversions % 2 == 0 else -1) * signs == 1


def calibration_valid(cal: dict) -> bool:
    def triple(key, lo, hi):
        v = cal[key]
        return isinstance(v, list) and len(v) == 3 and all(_num(x) and lo <= x <= hi for x in v)
    return (triple("ab", -0.5, 0.5) and triple("as", 0.8, 1.25) and triple("gb", -50, 50)
            and _mount_valid(cal["mount"]) and _num(cal["lpf_hz"]) and 0 <= cal["lpf_hz"] <= 25
            and cal["rate_hz"] in (5, 10, 20, 50) and not isinstance(cal["rate_hz"], bool)
            and _num(cal["roll0"]) and -180 <= cal["roll0"] <= 180
            and _num(cal["pitch0"]) and -90 <= cal["pitch0"] <= 90
            and _num(cal["stride_m"]) and (cal["stride_m"] == 0 or 0.2 <= cal["stride_m"] <= 2.5)
            and isinstance(cal["height_cm"], int) and not isinstance(cal["height_cm"], bool)
            and (cal["height_cm"] == 0 or 50 <= cal["height_cm"] <= 250)
            and _num(cal["speed_scale"]) and 0.5 <= cal["speed_scale"] <= 2.0)


def public_key(private: bytes) -> bytes:
    return X25519PrivateKey.from_private_bytes(private).public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw)


def shared_secret(private: bytes, peer_public: bytes) -> bytes:
    return X25519PrivateKey.from_private_bytes(private).exchange(
        X25519PublicKey.from_public_bytes(peer_public))


def derive_key(shared: bytes, host_pub: bytes, device_pub: bytes) -> bytes:
    return hashlib.blake2b(PAIR_KEY_LABEL + host_pub + device_pub, key=shared, digest_size=32).digest()


def comparison_code(host_pub: bytes, device_pub: bytes) -> str:
    digest = hashlib.blake2b(PAIR_CODE_LABEL + host_pub + device_pub, digest_size=32).digest()
    return f"{int.from_bytes(digest[:4], 'big') % 1_000_000:06d}"


def command_mac(key: bytes, prefix: str) -> bytes:
    return hashlib.blake2b(CMD_MAC_LABEL + prefix.encode(), key=key, digest_size=32).digest()


def build_command(cmd_id: int, op: str, args: Optional[dict] = None, *, key: Optional[bytes] = None,
                  host_pub: Optional[bytes] = None, nonce: Optional[bytes] = None) -> str:
    """Builds one command line (without newline). Authenticated commands end with "mac"."""
    body = {"v": COMMAND_PROTOCOL_VERSION, "id": cmd_id, "op": op}
    if args is not None:
        body["args"] = args
    if host_pub is not None:
        body["host"] = host_pub.hex()
    if nonce is not None:
        body["nonce"] = nonce.hex()
    prefix = json.dumps(body, separators=(",", ":"))
    if key is None:
        return prefix
    prefix = prefix[:-1]  # drop the closing brace; the MAC member closes the object
    return f'{prefix}{MAC_MARKER}{command_mac(key, prefix).hex()}"}}'


@dataclass
class _Pending:
    host_pub: bytes
    key: bytes
    nonce: bytes
    started_ms: int
    confirmed: bool = False
    face_down_since: Optional[int] = None
    session: int = 0


class DeviceSimulator:
    """Behavioural model of the firmware command processor (single-threaded, line based)."""

    def __init__(self, *, clock: Callable[[], int] = None, rng: Callable[[int], bytes] = os.urandom,
                 imu_ready: bool = True, confirm_mode: str = "host"):
        self._clock = clock or (lambda: int(time.monotonic() * 1000))
        self._rng = rng
        self.imu_ready = imu_ready
        self.rng_healthy = True
        self.stream_enabled = True
        self.sample_rate_hz = 20
        self.samples_sent = 0
        self.calibration: dict = json.loads(json.dumps(CAL_DEFAULTS))
        self.cal_rev = 0
        self.cal_persisted = False
        self.output: List[dict] = []
        self.pairings: Dict[bytes, bytes] = {}
        self._pending: Optional[_Pending] = None
        self._reset_started: Optional[int] = None
        self._reset_face_down_since: Optional[int] = None
        self._reset_nonce: Optional[bytes] = None
        self._reset_session = 0
        self.confirm_mode = confirm_mode
        self.persisted_mode: Optional[str] = None
        self.session = 1
        self._host_connected = False
        self._line_transport = "usb"
        self._challenge: Optional[tuple] = None
        self.rx = 0
        self.rejected = 0
        self._buffer = b""
        self._discarding = False
        self._new_identity()

    def _new_identity(self) -> None:
        self._device_priv = self._rng(32)
        self.device_pub = public_key(self._device_priv)

    # ---- framing -------------------------------------------------------------------
    def push_bytes(self, data: bytes, transport: str = "usb") -> None:
        if data and transport != self._line_transport:
            self._buffer, self._discarding, self._line_transport = b"", False, transport
        for byte in data:
            if byte == 0x0A:
                if self._discarding:
                    self._discarding = False
                    self.rx += 1
                    self.rejected += 1
                    self._error(0, "", "line_too_long", -3)
                elif self._buffer:
                    line = self._buffer[:-1] if self._buffer.endswith(b"\r") else self._buffer
                    if line:
                        self._handle(line.decode("utf-8", errors="replace"))
                self._buffer = b""
            elif not self._discarding:
                if len(self._buffer) == MAX_COMMAND_LINE:
                    self._buffer = b""
                    self._discarding = True
                else:
                    self._buffer += bytes([byte])

    def send(self, line: str, transport: str = "usb") -> dict:
        """Convenience: push one line and return the last record emitted."""
        self.push_bytes(line.encode() + b"\n", transport)
        return self.output[-1]

    def on_host_session(self, connected: bool) -> None:
        """USB DTR changes start a new session and cancel pending confirmations."""
        if connected == self._host_connected:
            return
        self._host_connected = connected
        self.session += 1
        if self._line_transport == "usb":
            self._buffer, self._discarding = b"", False
        if self._pending is not None:
            self._pending = None
            self._event("pair_cancelled")
        if self._reset_started is not None:
            self._clear_reset()
            self._event("reset_cancelled")

    def _clear_reset(self) -> None:
        self._reset_started = self._reset_face_down_since = self._reset_nonce = None

    def _reset_all(self) -> None:
        self.pairings.clear()
        self._challenge = None
        self._new_identity()
        self._clear_reset()

    # ---- records -------------------------------------------------------------------
    def _ok(self, cmd_id: int, op: str, result: dict) -> None:
        self.output.append({"type": "resp", "id": cmd_id, "op": op, "ok": True, "result": result})

    def _error(self, cmd_id: int, op: str, error: str, code: int) -> None:
        self.output.append({"type": "resp", "id": cmd_id, "op": op, "ok": False, "error": error, "code": code})

    def _event(self, event: str) -> None:
        self.output.append({"type": "event", "event": event})

    def _reject(self, cmd_id: int, op: str, error: str, code: int) -> None:
        self.rejected += 1
        self._error(cmd_id, op, error, code)

    @staticmethod
    def _verify_mac(line: str, key: bytes) -> bool:
        suffix = len(MAC_MARKER) + 64 + 2
        if len(line) <= suffix or not line.endswith('"}'):
            return False
        prefix = line[:-suffix]
        if line[len(prefix):len(prefix) + len(MAC_MARKER)] != MAC_MARKER:
            return False
        claimed = line[len(prefix) + len(MAC_MARKER):-2]
        if any(c not in "0123456789abcdef" for c in claimed):
            return False
        return hmac.compare_digest(bytes.fromhex(claimed), command_mac(key, prefix))

    @staticmethod
    def _hex(value, size: int) -> Optional[bytes]:
        if not isinstance(value, str) or len(value) != size * 2 or any(c not in "0123456789abcdef" for c in value):
            return None
        return bytes.fromhex(value)

    def _handle(self, line: str) -> None:
        self.rx += 1
        try:
            command = json.loads(line)
        except ValueError:
            command = None
        if not isinstance(command, dict):
            return self._reject(0, "", "bad_frame", -3)
        cmd_id = command.get("id")
        if not isinstance(cmd_id, int) or isinstance(cmd_id, bool) or not 0 < cmd_id <= 0x7FFFFFFF:
            return self._reject(0, "", "bad_frame", -3)
        op = command.get("op") if command.get("op") in OPS else ""
        if command.get("v") != COMMAND_PROTOCOL_VERSION or isinstance(command.get("v"), bool):
            return self._reject(cmd_id, op, "bad_version", -12)
        if not op:
            return self._reject(cmd_id, "", "unknown_op", -3)
        if op in USB_ONLY_OPS and self._line_transport != "usb":
            return self._reject(cmd_id, op, "usb_required", -9)
        args = command.get("args") if isinstance(command.get("args"), dict) else {}
        now = self._clock()

        if op == "ping":
            return self._ok(cmd_id, op, {"uptime_ms": now})
        if op == "info":
            return self._ok(cmd_id, op, {
                "device": "nano-rp2040-connect", "firmware": FIRMWARE_VERSION, "commands": 1, "ops": OPS,
                "device_pub": self.device_pub.hex(), "paired_hosts": len(self.pairings),
                "pairing_persistence": "ram", "radios": "disabled",
                "rng": "ok" if self.rng_healthy else "unavailable",
                "confirm_mode": self.confirm_mode, "pairing_transport": "usb"})
        if op == "status":
            return self._ok(cmd_id, op, {
                "imu": self.imu_ready, "stream": self.stream_enabled, "rate_hz": self.sample_rate_hz,
                "samples": self.samples_sent, "commands_received": self.rx,
                "commands_rejected": self.rejected, "pairing_pending": self._pending is not None,
                "reset_pending": self._reset_started is not None, "confirm_mode": self.confirm_mode})
        if op == "challenge":
            self._challenge = (self._rng(16), now)
            return self._ok(cmd_id, op, {"nonce": self._challenge[0].hex(), "ttl_ms": CHALLENGE_TTL_MS})
        if op == "cal_get":
            return self._ok(cmd_id, op, self._cal_result())
        if op == "pair_cancel":
            was_active = self._pending is not None or self._reset_started is not None
            self._pending = None
            self._clear_reset()
            return self._ok(cmd_id, op, {"cancelled": was_active})
        if op == "reset_pairings":
            if self._pending is not None:
                return self._reject(cmd_id, op, "busy", -6)
            self._reset_started, self._reset_face_down_since = now, None
            self._reset_nonce, self._reset_session = self._rng(16), self.session
            return self._ok(cmd_id, op, {"confirm": self.confirm_mode, "reset_nonce": self._reset_nonce.hex(),
                                         "hold_ms": RESET_GESTURE_MS, "timeout_ms": PAIRING_TIMEOUT_MS})
        if op == "reset_confirm":
            reset_nonce = self._hex(args.get("reset_nonce"), 16)
            if reset_nonce is None:
                return self._reject(cmd_id, op, "bad_args", -3)
            if (self._reset_started is None or self._reset_session != self.session
                    or not hmac.compare_digest(self._reset_nonce, reset_nonce)):
                return self._reject(cmd_id, op, "no_pending_reset", -4)
            if self.confirm_mode == "face_down":
                return self._reject(cmd_id, op, "confirm_required", -1)
            self._reset_all()
            self._ok(cmd_id, op, {"reset": True, "paired_hosts": 0})
            return self._event("pairings_reset")
        if op == "pair_begin":
            host_pub = self._hex(args.get("host_pub"), 32)
            if host_pub is None:
                return self._reject(cmd_id, op, "bad_args", -3)
            if self._reset_started is not None or self._pending is not None:
                return self._reject(cmd_id, op, "busy", -6)
            if not self.rng_healthy:
                return self._reject(cmd_id, op, "rng_unavailable", -1)
            if host_pub not in self.pairings and len(self.pairings) >= MAX_PAIRINGS:
                return self._reject(cmd_id, op, "too_many_pairings", -11)
            try:
                shared = shared_secret(self._device_priv, host_pub)
            except ValueError:
                shared = bytes(32)
            if shared == bytes(32):
                return self._reject(cmd_id, op, "bad_args", -3)
            self._pending = _Pending(host_pub, derive_key(shared, host_pub, self.device_pub), self._rng(16), now,
                                     session=self.session)
            return self._ok(cmd_id, op, {
                "device_pub": self.device_pub.hex(), "code": comparison_code(host_pub, self.device_pub),
                "pair_nonce": self._pending.nonce.hex(), "confirm": self.confirm_mode,
                "hold_ms": PAIR_GESTURE_MS, "timeout_ms": PAIRING_TIMEOUT_MS})

        host_pub = self._hex(command.get("host"), 32)
        nonce = self._hex(command.get("nonce"), 16)
        if host_pub is None or nonce is None:
            return self._reject(cmd_id, op, "unauthorized", -9)
        if op == "pair_confirm":
            pending = self._pending
            if (pending is None or pending.session != self.session or pending.host_pub != host_pub
                    or pending.nonce != nonce):
                return self._reject(cmd_id, op, "no_pending_pairing", -4)
            if not self._verify_mac(line, pending.key):
                self._pending = None
                return self._reject(cmd_id, op, "unauthorized", -9)
            if self.confirm_mode == "face_down" and not pending.confirmed:
                return self._reject(cmd_id, op, "confirm_required", -1)
            if host_pub not in self.pairings and len(self.pairings) >= MAX_PAIRINGS:
                self._pending = None
                return self._reject(cmd_id, op, "too_many_pairings", -11)
            self.pairings[host_pub] = pending.key
            self._pending = None
            return self._ok(cmd_id, op, {"paired": True, "paired_hosts": len(self.pairings)})

        key = self.pairings.get(host_pub)
        if key is None:
            return self._reject(cmd_id, op, "not_paired", -1)
        challenge, self._challenge = self._challenge, None
        if challenge is None or now - challenge[1] >= CHALLENGE_TTL_MS or challenge[0] != nonce:
            return self._reject(cmd_id, op, "stale_challenge", -5)
        if not self._verify_mac(line, key):
            return self._reject(cmd_id, op, "unauthorized", -9)
        if op == "unpair":
            del self.pairings[host_pub]
            return self._ok(cmd_id, op, {"paired_hosts": len(self.pairings)})
        if op == "set_confirm_mode":
            mode = args.get("mode")
            if mode not in CONFIRM_MODES:
                return self._reject(cmd_id, op, "bad_args", -3)
            if self._pending is not None or self._reset_started is not None:
                return self._reject(cmd_id, op, "busy", -6)
            self.confirm_mode = self.persisted_mode = mode
            return self._ok(cmd_id, op, {"confirm_mode": mode, "persisted": True})
        if op in ("cal_set", "cal_reset"):
            persist = args.get("persist", True)
            if not isinstance(persist, bool):
                return self._reject(cmd_id, op, "bad_args", -3)
            if op == "cal_reset":
                nxt = json.loads(json.dumps(CAL_DEFAULTS))
            else:
                members = {k: v for k, v in args.items() if k != "persist"}
                if not members or any(k not in CAL_DEFAULTS for k in members):
                    return self._reject(cmd_id, op, "bad_args", -3)
                nxt = dict(self.calibration, **members)
                if isinstance(nxt["mount"], str):
                    nxt["mount"] = nxt["mount"].lower()
                if not calibration_valid(nxt):
                    return self._reject(cmd_id, op, "bad_args", -3)
            if nxt["rate_hz"] != self.calibration["rate_hz"]:
                self.sample_rate_hz = nxt["rate_hz"]
            self.calibration, self.cal_rev = nxt, self.cal_rev + 1
            self.cal_persisted = persist
            return self._ok(cmd_id, op, self._cal_result())
        if op == "set_stream":
            enabled, rate = args.get("enabled"), args.get("rate_hz")
            if not isinstance(enabled, bool) or rate not in (5, 10, 20, 50) or isinstance(rate, bool):
                return self._reject(cmd_id, op, "bad_args", -3)
            if enabled and not self.imu_ready:
                return self._reject(cmd_id, op, "not_ready", -1)
            self.stream_enabled, self.sample_rate_hz = enabled, rate
            return self._ok(cmd_id, op, {"stream": enabled, "rate_hz": rate, "volatile": True})
        return self._reject(cmd_id, op, "unknown_op", -3)

    def _cal_result(self) -> dict:
        cal = self.calibration
        return dict(rev=self.cal_rev, **cal, default=cal == CAL_DEFAULTS, persisted=self.cal_persisted)

    # ---- physical confirmation and timeouts ------------------------------------------
    def on_accel_z(self, az_g: float) -> None:
        now = self._clock()
        face_down = az_g <= FACE_DOWN_Z_G
        pending = self._pending
        if pending is not None and not pending.confirmed:
            if not face_down:
                pending.face_down_since = None
            elif pending.face_down_since is None:
                pending.face_down_since = now
            elif now - pending.face_down_since >= PAIR_GESTURE_MS:
                pending.confirmed = True
                self._event("pair_confirmed")
        if self._reset_started is not None:
            if not face_down:
                self._reset_face_down_since = None
            elif self._reset_face_down_since is None:
                self._reset_face_down_since = now
            elif now - self._reset_face_down_since >= RESET_GESTURE_MS:
                self._reset_all()
                self._event("pairings_reset")

    def tick(self) -> None:
        now = self._clock()
        if self._challenge is not None and now - self._challenge[1] >= CHALLENGE_TTL_MS:
            self._challenge = None
        if self._pending is not None and now - self._pending.started_ms >= PAIRING_TIMEOUT_MS:
            self._pending = None
            self._event("pair_expired")
        if self._reset_started is not None and now - self._reset_started >= PAIRING_TIMEOUT_MS:
            self._clear_reset()
            self._event("reset_expired")


def generate_vectors() -> dict:
    """Deterministic cross-language vectors (firmware C++, Studio Rust, Python)."""
    host_priv = bytes(range(32))
    device_priv = bytes(range(32, 64))
    host_pub, device_pub = public_key(host_priv), public_key(device_priv)
    shared = shared_secret(host_priv, device_pub)
    key = derive_key(shared, host_pub, device_pub)
    nonce = bytes(range(16))
    line = build_command(7, "set_stream", {"enabled": True, "rate_hz": 10}, key=key, host_pub=host_pub, nonce=nonce)
    return {
        "host_priv": host_priv.hex(), "host_pub": host_pub.hex(),
        "device_priv": device_priv.hex(), "device_pub": device_pub.hex(),
        "shared": shared.hex(), "key": key.hex(), "code": comparison_code(host_pub, device_pub),
        "nonce": nonce.hex(), "set_stream_line": line,
    }


if __name__ == "__main__":
    print(json.dumps(generate_vectors(), indent=2))
