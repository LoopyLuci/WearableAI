"""Hardware validation of the ARP-2040 command channel v1 on a real Nano RP2040 Connect (firmware 0.2.x to 0.5.x).

Firmware 0.3.0 and later confirm pairing in Studio by default (`confirm_mode:"host"`), and 0.2.x required the
face-down gesture. The script reads `confirm_mode` from `info` and checks whichever applies; on 0.4.x it also
checks `cal_get`. Studio's Validation panel (arp-2040-studio/src-tauri/src/validation.rs) remains the fuller suite.
It refuses to run against other firmware versions.

Run with the board attached and nothing else holding the serial port (close Studio):

    python tests/hardware/validate_command_channel.py --port COM20            # no physical action
    python tests/hardware/validate_command_channel.py --port COM20 --pair     # needs the board held face down
    python tests/hardware/validate_command_channel.py --port COM20 --pair --reset   # also the 5 s reset hold

Phase A (default) changes nothing on the board except a short-lived pending-pairing state, which it cancels.
Phase B (--pair) pairs with an ephemeral host key, changes the stream rate, and unpairs again; the stream
settings are volatile and are restored to 20 Hz on. It prints PASS/FAIL per check and exits non-zero on failure.
"""
from __future__ import annotations

import argparse
import json
import os
import sys
import time
from pathlib import Path

import serial  # pyserial

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "host-tools" / "device-emulator"))
import command_protocol as cp  # noqa: E402


class Board:
    def __init__(self, port: str, baud: int = 921600):
        self.ser = serial.Serial(port, baud, timeout=0.05)
        self.ser.dtr = True
        self.ser.rts = True
        self.buf = b""
        self.lines: list[dict] = []   # every parsed record in order
        self.bad: list[str] = []      # lines that were not valid JSON objects
        self.next_id = 100

    def pump(self, seconds: float) -> None:
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            self._read()

    def _read(self) -> None:
        chunk = self.ser.read(4096)
        if not chunk:
            return
        self.buf += chunk
        while b"\n" in self.buf:
            raw, self.buf = self.buf.split(b"\n", 1)
            text = raw.decode("utf-8", "replace").strip()
            if not text:
                continue
            try:
                value = json.loads(text)
                if not isinstance(value, dict):
                    raise ValueError
                value["_t"] = time.monotonic()
                self.lines.append(value)
            except ValueError:
                self.bad.append(text[:80])

    def send_raw(self, data: bytes) -> None:
        self.ser.write(data)
        self.ser.flush()

    def command(self, op: str, args=None, timeout: float = 3.0, line: str | None = None, **kw) -> dict:
        self.next_id += 1
        cmd_id = self.next_id
        text = line if line is not None else cp.build_command(cmd_id, op, args, **kw)
        if line is not None:
            cmd_id = 0
        start = len(self.lines)
        self.send_raw(text.encode() + b"\n")
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self._read()
            for rec in self.lines[start:]:
                if rec.get("type") == "resp" and (cmd_id == 0 or rec.get("id") == cmd_id):
                    return rec
        return {"type": "timeout"}

    def wait_event(self, name: str, timeout: float) -> bool:
        start = len(self.lines)
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self._read()
            if any(r.get("type") == "event" and r.get("event") == name for r in self.lines[start:]):
                return True
        return False


SUPPORTED_FIRMWARE_PREFIXES = ("0.2.", "0.3.", "0.4.", "0.5.")


def firmware_supported(version) -> bool:
    return isinstance(version, str) and version.startswith(SUPPORTED_FIRMWARE_PREFIXES)


def firmware_minor(version) -> tuple:
    """(major, minor) of a "x.y.z" firmware string, or (0, 0) if unparseable."""
    try:
        major, minor = version.split(".")[:2]
        return int(major), int(minor)
    except (AttributeError, ValueError):
        return (0, 0)


def gesture_confirm(info_result: dict) -> bool:
    """True when pairing needs the face-down gesture (0.2.x always; 0.3+ only in strict mode)."""
    return info_result.get("confirm_mode", "face_down") == "face_down"


results: list[tuple[str, bool, str]] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    results.append((name, bool(ok), detail))
    print(f"{'PASS' if ok else 'FAIL'}  {name}" + (f"  [{detail}]" if detail else ""), flush=True)
    return bool(ok)


def err(resp: dict) -> tuple:
    return (resp.get("ok"), resp.get("error"), resp.get("code"))


def imu_stats(records: list[dict]) -> dict:
    imu = [r for r in records if r.get("type") == "imu"]
    gaps = sum(1 for a, b in zip(imu, imu[1:]) if (b["seq"] - a["seq"]) & 0xFFFFFFFF != 1)
    span = (imu[-1]["_t"] - imu[0]["_t"]) if len(imu) > 1 else 0
    hz = (len(imu) - 1) / span if span > 0 else 0.0
    return {"count": len(imu), "gaps": gaps, "hz": round(hz, 1)}


def phase_a(b: Board) -> None:
    print("== Phase A: no physical action ==")
    b.pump(0.5)
    mark = len(b.lines)
    b.pump(5)
    stats = imu_stats(b.lines[mark:])
    check("telemetry streams ~20 Hz with no sequence gaps", 15 <= stats["hz"] <= 25 and stats["gaps"] == 0, str(stats))
    caps = next((r for r in b.lines if r.get("type") == "capabilities"), None)
    check("capabilities advertises commands:1 and keeps the v1 fields",
          bool(caps) and caps.get("commands") == 1 and caps.get("protocol") == "arp2040-jsonl" and caps.get("version") == 1
          and caps.get("imu") is True and caps.get("init_error") is None, json.dumps({k: v for k, v in (caps or {}).items() if k != "_t"}))

    r = b.command("ping")
    check("ping", r.get("ok") is True and isinstance(r.get("result", {}).get("uptime_ms"), int), str(r.get("result")))
    info = b.command("info")
    res = info.get("result", {})
    # 0.2.x-0.4.x never have radios; 0.5.x reports "ble+wifi" when the radio is present, else "disabled".
    radios_ok = res.get("radios") == "disabled" or (firmware_minor(res.get("firmware")) >= (0, 5) and res.get("radios") == "ble+wifi")
    check("info: firmware 0.2.x-0.5.x, commands 1, rng ok, radios disabled (or ble+wifi on 0.5.x), RAM-only pairings, 0 paired",
          info.get("ok") is True and firmware_supported(res.get("firmware")) and res.get("commands") == 1 and res.get("rng") == "ok"
          and radios_ok and res.get("pairing_persistence") == "ram" and res.get("paired_hosts") == 0
          and len(res.get("device_pub", "")) == 64, json.dumps({k: res.get(k) for k in ("firmware", "rng", "radios", "paired_hosts")}))
    if res.get("radios") == "ble+wifi":
        check("info (radio present): reports radio, radio_mode and wifi state fields",
              all(isinstance(res.get(k), str) for k in ("radio", "radio_mode", "wifi")),
              json.dumps({k: res.get(k) for k in ("radio", "radio_mode", "wifi")}))
    st = b.command("status")
    sres = st.get("result", {})
    check("status: IMU ready, streaming at 20 Hz, nothing pending",
          st.get("ok") is True and sres.get("imu") is True and sres.get("stream") is True and sres.get("rate_hz") == 20
          and sres.get("pairing_pending") is False and sres.get("reset_pending") is False, json.dumps(sres))
    ch = b.command("challenge")
    check("challenge returns a 16-byte nonce", ch.get("ok") is True and len(ch.get("result", {}).get("nonce", "")) == 32)

    # Rejections without a pairing.
    host_priv = os.urandom(32)
    host_pub = cp.public_key(host_priv)
    bogus_key = os.urandom(32)
    nonce = bytes.fromhex(b.command("challenge")["result"]["nonce"])
    r = b.command("set_stream", {"enabled": False, "rate_hz": 20}, key=bogus_key, host_pub=host_pub, nonce=nonce)
    check("set_stream from an unpaired host is rejected (not_paired, NOT_READY -1)", err(r) == (False, "not_paired", -1), str(err(r)))
    r = b.command("set_stream", {"enabled": False, "rate_hz": 20})
    check("set_stream with no auth fields is rejected (unauthorized -9)", err(r) == (False, "unauthorized", -9), str(err(r)))
    r = b.command("unpair", None, key=bogus_key, host_pub=host_pub, nonce=nonce)
    check("unpair from an unpaired host is rejected (not_paired)", err(r) == (False, "not_paired", -1), str(err(r)))
    r = b.command("pair_confirm", None, key=bogus_key, host_pub=host_pub, nonce=os.urandom(16))
    check("pair_confirm with no pending pairing is rejected (-4)", err(r) == (False, "no_pending_pairing", -4), str(err(r)))
    st = b.command("status")
    check("stream was not changed by rejected commands", st.get("result", {}).get("stream") is True and st["result"].get("rate_hz") == 20)

    # Malformed input.
    r = b.command("ping", line='{"v":2,"id":900,"op":"ping"}')
    check("unsupported version is rejected (bad_version -12)", err(r) == (False, "bad_version", -12), str(err(r)))
    r = b.command("x", line='{"v":1,"id":901,"op":"format_flash"}')
    check("unknown op is rejected and not echoed (unknown_op -3)", err(r) == (False, "unknown_op", -3) and r.get("op") == "", str(r))
    r = b.command("x", line='this is not json')
    check("garbage line is rejected (bad_frame -3)", err(r) == (False, "bad_frame", -3), str(err(r)))
    r = b.command("x", line='{"v":1,"id":902,"op":"pair_begin","args":{"host_pub":"zz"}}')
    check("pair_begin with a bad key is rejected (bad_args -3)", err(r) == (False, "bad_args", -3), str(err(r)))
    long_line = '{"v":1,"id":903,"op":"ping","pad":"' + "a" * 600 + '"}'
    r = b.command("x", line=long_line)
    check("oversize line (>512 B) is rejected (line_too_long -3) and the next command works",
          err(r) == (False, "line_too_long", -3) and b.command("ping").get("ok") is True, str(err(r)))

    # Pairing start: crypto agrees with the host reference, but nothing is confirmed without the gesture.
    pb = b.command("pair_begin", {"host_pub": host_pub.hex()})
    pres = pb.get("result", {})
    device_pub = bytes.fromhex(pres.get("device_pub", "00"))
    check("pair_begin on hardware: device public key matches info", pb.get("ok") is True and device_pub.hex() == res.get("device_pub"))
    check("pair_begin on hardware: 6-digit comparison code equals the host-side X25519/BLAKE2b result",
          pres.get("code") == cp.comparison_code(host_pub, device_pub), f"device={pres.get('code')} host={cp.comparison_code(host_pub, device_pub)}")
    expected_confirm = "face_down" if gesture_confirm(res) else "host"
    check(f"pair_begin asks for the {expected_confirm} confirmation",
          pres.get("confirm") == expected_confirm and (expected_confirm == "host" or pres.get("hold_ms") == 1500))
    st = b.command("status")
    check("status shows a pairing pending", st.get("result", {}).get("pairing_pending") is True)
    shared = cp.shared_secret(host_priv, device_pub)
    key = cp.derive_key(shared, host_pub, device_pub)
    pair_nonce = bytes.fromhex(pres.get("pair_nonce", "00"))
    if gesture_confirm(res):
        r = b.command("pair_confirm", None, key=key, host_pub=host_pub, nonce=pair_nonce)
        check("pair_confirm with a correct MAC but no gesture is refused (confirm_required, NOT_READY -1)",
              err(r) == (False, "confirm_required", -1), str(err(r)))
    # In host-confirm mode a correct pair_confirm would really pair, so Phase A never sends one.
    r2 = b.command("pair_begin", {"host_pub": host_pub.hex()})
    check("second pair_begin while pending is busy (-6)", err(r2) == (False, "busy", -6), str(err(r2)))
    r = b.command("pair_cancel")
    check("pair_cancel clears the pending pairing", r.get("ok") is True and b.command("status")["result"].get("pairing_pending") is False)
    pb = b.command("pair_begin", {"host_pub": host_pub.hex()})
    pn = bytes.fromhex(pb["result"]["pair_nonce"])
    r = b.command("pair_confirm", None, key=os.urandom(32), host_pub=host_pub, nonce=pn)
    check("pair_confirm with a wrong key is unauthorized and abandons the pairing",
          err(r) == (False, "unauthorized", -9) and b.command("status")["result"].get("pairing_pending") is False, str(err(r)))

    # Telemetry integrity under command load.
    mark = len(b.lines)
    for _ in range(40):
        b.command("ping", timeout=1.0)
    b.pump(1)
    seg = b.lines[mark:]
    stats = imu_stats(seg)
    check("telemetry has no gaps and every line parses while 40 commands interleave", stats["gaps"] == 0 and not b.bad and stats["count"] > 40, f"{stats} bad={len(b.bad)}")
    info2 = b.command("info")["result"]
    check("device identity is unchanged and nothing got paired", info2.get("device_pub") == res.get("device_pub") and info2.get("paired_hosts") == 0)
    if firmware_minor(res.get("firmware")) >= (0, 4):
        cal = b.command("cal_get")
        cres = cal.get("result", {})
        check("cal_get (0.4.x) returns the calibration with rev, mount and default flag",
              cal.get("ok") is True and "rev" in cres and isinstance(cres.get("mount"), str) and "default" in cres, json.dumps(cres)[:200])
    st = b.command("status")["result"]
    check("rejection counters advanced and the stream is still 20 Hz", st.get("commands_rejected", 0) >= 10 and st.get("stream") is True and st.get("rate_hz") == 20, json.dumps(st))


def phase_b(b: Board, do_reset: bool) -> None:
    print("== Phase B: needs the board held FACE DOWN (screen/sensor side down, flat) ==")
    host_priv = os.urandom(32)
    host_pub = cp.public_key(host_priv)
    pb = b.command("pair_begin", {"host_pub": host_pub.hex()})
    pres = pb.get("result", {})
    if not check("pair_begin", pb.get("ok") is True):
        return
    device_pub = bytes.fromhex(pres["device_pub"])
    print(f"\n>>> Pairing code (device): {pres['code']}   host-side: {cp.comparison_code(host_pub, device_pub)}")
    if gesture_confirm(b.command("info").get("result", {})):
        print(">>> NOW hold the board flat and FACE DOWN for 2 seconds (you have 60 s)...", flush=True)
        confirmed = b.wait_event("pair_confirmed", 60)
        if not check("pair_confirmed event after the face-down hold", confirmed):
            b.command("pair_cancel")
            return
        print(">>> Gesture received. You may put the board down.")
    key = cp.derive_key(cp.shared_secret(host_priv, device_pub), host_pub, device_pub)
    r = b.command("pair_confirm", None, key=key, host_pub=host_pub, nonce=bytes.fromhex(pres["pair_nonce"]))
    check("pair_confirm stores the pairing", r.get("ok") is True and r["result"].get("paired") is True, str(err(r)))
    check("info reports 1 paired host", b.command("info")["result"].get("paired_hosts") == 1)

    def authed(op, args=None, nonce=None):
        n = nonce or bytes.fromhex(b.command("challenge")["result"]["nonce"])
        return b.command(op, args, key=key, host_pub=host_pub, nonce=n)

    nonce = bytes.fromhex(b.command("challenge")["result"]["nonce"])
    r = authed("set_stream", {"enabled": True, "rate_hz": 10}, nonce)
    check("set_stream 10 Hz accepted", r.get("ok") is True and r["result"].get("rate_hz") == 10, str(err(r)))
    b.pump(0.5)
    mark = len(b.lines)
    b.pump(4)
    s = imu_stats(b.lines[mark:])
    check("telemetry cadence follows 10 Hz", 8 <= s["hz"] <= 12 and s["gaps"] == 0, str(s))
    r = b.command("set_stream", {"enabled": True, "rate_hz": 10}, key=key, host_pub=host_pub, nonce=nonce)
    check("replaying the same challenge is rejected (stale_challenge -5)", err(r) == (False, "stale_challenge", -5), str(err(r)))
    r = authed("set_stream", {"enabled": True, "rate_hz": 7})
    check("invalid rate is rejected (bad_args)", err(r) == (False, "bad_args", -3), str(err(r)))
    r = authed("set_stream", {"enabled": False, "rate_hz": 10})
    check("set_stream off accepted", r.get("ok") is True)
    b.pump(0.5)
    mark = len(b.lines)
    b.pump(2)
    check("no IMU records while streaming is off, commands still answer", imu_stats(b.lines[mark:])["count"] == 0 and b.command("ping").get("ok") is True)
    r = authed("set_stream", {"enabled": True, "rate_hz": 20})
    check("set_stream restored to 20 Hz", r.get("ok") is True)
    b.pump(0.5)
    mark = len(b.lines)
    b.pump(3)
    s = imu_stats(b.lines[mark:])
    check("telemetry back at ~20 Hz", 15 <= s["hz"] <= 25 and s["gaps"] == 0, str(s))
    r = authed("unpair")
    check("unpair succeeds", r.get("ok") is True and r["result"].get("paired_hosts") == 0, str(err(r)))
    n = bytes.fromhex(b.command("challenge")["result"]["nonce"])
    r = b.command("set_stream", {"enabled": True, "rate_hz": 20}, key=key, host_pub=host_pub, nonce=n)
    check("after unpair, set_stream is rejected again (not_paired)", err(r) == (False, "not_paired", -1), str(err(r)))
    if do_reset and not gesture_confirm(b.command("info").get("result", {})):
        print("reset_pairings gesture test skipped: the board confirms in the host (Studio validates that path).")
    elif do_reset:
        print(">>> reset_pairings: after the next prompt, hold FACE DOWN for 6 seconds.")
        before = b.command("info")["result"]["device_pub"]
        r = b.command("reset_pairings")
        check("reset_pairings starts (gesture required)", r.get("ok") is True and r["result"].get("hold_ms") == 5000, str(err(r)))
        print(">>> NOW hold the board FACE DOWN for 6 s...", flush=True)
        done = b.wait_event("pairings_reset", 60)
        check("pairings_reset event after the 5 s hold", done)
        after = b.command("info")["result"]["device_pub"]
        check("device identity rotated by the reset", done and after != before)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", required=True)
    ap.add_argument("--pair", action="store_true", help="also run the pairing phase (board must be held face down)")
    ap.add_argument("--reset", action="store_true", help="with --pair, also test reset_pairings (6 s face-down hold)")
    ap.add_argument("--report", help="write a JSON report to this path")
    args = ap.parse_args()
    board = Board(args.port)
    version = (board.command("info").get("result") or {}).get("firmware")
    if not firmware_supported(version):
        board.ser.close()
        print(f"The board runs firmware {version}; this script validates 0.2.x to 0.5.x only. Use Studio's Validation panel.")
        return 2
    try:
        phase_a(board)
        if args.pair:
            phase_b(board, args.reset)
    finally:
        try:
            board.command("pair_cancel")
        except Exception:
            pass
        board.ser.close()
    failed = [r for r in results if not r[1]]
    print(f"\n{len(results) - len(failed)} passed, {len(failed)} failed")
    if args.report:
        Path(args.report).write_text(json.dumps([{"check": n, "pass": ok, "detail": d} for n, ok, d in results], indent=2), encoding="utf-8")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
