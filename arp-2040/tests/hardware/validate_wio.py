"""Hardware validation of the WearableAI command channel v1 on a Seeed Wio Terminal.

Adapted from validate_command_channel.py (Nano RP2040 Connect). The Wio runs
the same portable protocol core over USB CDC; differences: device string
"wio-terminal", firmware 0.1.0, accel-only IMU (gyro reads as zeros), default
host-confirm pairing (no gesture needed), and a resting-|a| sanity check for
the LIS3DHTR scale.

Run with the board attached and nothing else holding the serial port:

    python tests/hardware/validate_wio.py --port COM21

Phase A is read-only plus rejection/malformed checks and leaves nothing
paired. Phase B pairs with an ephemeral host key (host-confirm mode),
exercises set_stream and the calibration round-trip, then unpairs again.
Prints PASS/FAIL per check and exits non-zero on failure.
"""
from __future__ import annotations

import argparse
import json
import math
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
        self.lines: list[dict] = []
        self.bad: list[str] = []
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
    mags = []
    for r in imu:
        a = r.get("accel_g") or []
        if len(a) == 3:
            mags.append(math.sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2]))
    mean_mag = sum(mags) / len(mags) if mags else 0.0
    return {"count": len(imu), "gaps": gaps, "hz": round(hz, 1), "mean_mag_g": round(mean_mag, 3)}


def phase_a(b: Board) -> None:
    print("== Phase A: telemetry, read-only ops, rejections, malformed input ==")
    b.pump(0.5)
    mark = len(b.lines)
    b.pump(5)
    stats = imu_stats(b.lines[mark:])
    check("telemetry streams ~20 Hz with no sequence gaps", 15 <= stats["hz"] <= 25 and stats["gaps"] == 0, str(stats))
    check("resting accel magnitude is ~1 g (LIS3DHTR scale sane)", 0.75 <= stats["mean_mag_g"] <= 1.25, str(stats))
    caps = next((r for r in b.lines if r.get("type") == "capabilities"), None)
    check("capabilities advertises wio-terminal with commands:1 and the v1 fields",
          bool(caps) and caps.get("commands") == 1 and caps.get("protocol") == "arp2040-jsonl" and caps.get("version") == 1
          and caps.get("device") == "wio-terminal" and caps.get("imu") is True and caps.get("init_error") is None
          and caps.get("sensor_rate_hz") == 100, json.dumps({k: v for k, v in (caps or {}).items() if k != "_t"}))
    r = b.command("ping")
    check("ping", r.get("ok") is True and isinstance(r.get("result", {}).get("uptime_ms"), int), str(r.get("result")))
    info = b.command("info")
    res = info.get("result", {})
    check("info: firmware 0.1.0, commands 1, rng ok, radios disabled, RAM-only pairings, 0 paired",
          info.get("ok") is True and res.get("firmware") == "0.1.0" and res.get("commands") == 1 and res.get("rng") == "ok"
          and res.get("radios") == "disabled" and res.get("pairing_persistence") == "ram" and res.get("paired_hosts") == 0
          and len(res.get("device_pub", "")) == 64, json.dumps({k: res.get(k) for k in ("firmware", "rng", "radios", "paired_hosts")}))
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

    # Pairing start: crypto agrees with the host reference; host-confirm is the default.
    pb = b.command("pair_begin", {"host_pub": host_pub.hex()})
    pres = pb.get("result", {})
    device_pub = bytes.fromhex(pres.get("device_pub", "00"))
    check("pair_begin on hardware: device public key matches info", pb.get("ok") is True and device_pub.hex() == res.get("device_pub"))
    check("pair_begin on hardware: 6-digit comparison code equals the host-side X25519/BLAKE2b result",
          pres.get("code") == cp.comparison_code(host_pub, device_pub), f"device={pres.get('code')} host={cp.comparison_code(host_pub, device_pub)}")
    check("pair_begin asks for host confirmation (default mode)", pres.get("confirm") == "host", json.dumps(pres))
    st = b.command("status")
    check("status shows a pairing pending", st.get("result", {}).get("pairing_pending") is True)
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
    st = b.command("status")["result"]
    check("rejection counters advanced and the stream is still 20 Hz", st.get("commands_rejected", 0) >= 10 and st.get("stream") is True and st.get("rate_hz") == 20, json.dumps(st))


def phase_b(b: Board) -> None:
    print("== Phase B: host-confirm pairing, authenticated commands, calibration ==")
    host_priv = os.urandom(32)
    host_pub = cp.public_key(host_priv)
    pb = b.command("pair_begin", {"host_pub": host_pub.hex()})
    pres = pb.get("result", {})
    if not check("pair_begin", pb.get("ok") is True and pres.get("confirm") == "host"):
        return
    device_pub = bytes.fromhex(pres["device_pub"])
    key = cp.derive_key(cp.shared_secret(host_priv, device_pub), host_pub, device_pub)
    r = b.command("pair_confirm", None, key=key, host_pub=host_pub, nonce=bytes.fromhex(pres["pair_nonce"]))
    check("pair_confirm stores the pairing (host mode, same USB session)", r.get("ok") is True and r["result"].get("paired") is True, str(err(r)))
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
    r = authed("set_stream", {"enabled": True, "rate_hz": 10}, nonce)
    check("replaying the same challenge is rejected (stale_challenge -5)", err(r) == (False, "stale_challenge", -5), str(err(r)))
    r = authed("set_stream", {"enabled": True, "rate_hz": 7})
    check("invalid rate is rejected (bad_args)", err(r) == (False, "bad_args", -3), str(err(r)))

    cal = authed("cal_get")
    check("cal_get returns the default profile, persisted", cal.get("ok") is True and cal["result"].get("persisted") is True
          and cal["result"].get("ab") == [0.0, 0.0, 0.0], json.dumps(cal.get("result", {}))[:200])
    r = authed("cal_set", {"ab": [0.01, -0.01, 0.005]})
    got = (r.get("result") or {}).get("ab") or []
    check("cal_set accel offset accepted and persisted",
          r.get("ok") is True and len(got) == 3 and all(abs(a - b) < 1e-4 for a, b in zip(got, [0.01, -0.01, 0.005]))
          and r["result"].get("persisted") is True, str(err(r)))
    r = authed("cal_reset")
    got = (r.get("result") or {}).get("ab") or []
    check("cal_reset restores defaults", r.get("ok") is True and got == [0.0, 0.0, 0.0], str(err(r)))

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


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", required=True)
    ap.add_argument("--report", help="write a JSON report to this path")
    args = ap.parse_args()
    board = Board(args.port)
    version = (board.command("info").get("result") or {}).get("firmware")
    if version != "0.1.0":
        board.ser.close()
        print(f"The board runs firmware {version}; this script validates the Wio 0.1.0 port only.")
        return 2
    try:
        phase_a(board)
        phase_b(board)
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
