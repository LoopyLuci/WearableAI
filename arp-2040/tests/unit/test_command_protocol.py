"""Command channel v1: Python reference/simulator tests and cross-language vectors."""
import json
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "host-tools" / "device-emulator"))

import command_protocol as cp  # noqa: E402

VECTORS = json.loads((ROOT / "tests" / "vectors" / "command_protocol_v1.json").read_text())


class Clock:
    def __init__(self):
        self.now = 1000

    def __call__(self):
        return self.now


def make_device(clock, device_priv=None):
    queue = [bytes.fromhex(device_priv)] if device_priv else []

    counter = [0]

    def rng(n):
        if queue and len(queue[0]) == n:
            return queue.pop(0)
        counter[0] += 1
        return bytes((i * 7 + counter[0]) & 0xFF for i in range(n))

    return cp.DeviceSimulator(clock=clock, rng=rng), queue


def test_vectors_are_reproducible():
    assert cp.generate_vectors() == VECTORS


def pair(device, clock, host_priv):
    """Pairs in whatever confirmation mode the device is in (host click or face-down hold)."""
    host_pub = cp.public_key(host_priv)
    begin = device.send(cp.build_command(1, "pair_begin", {"host_pub": host_pub.hex()}))
    assert begin["ok"], begin
    assert begin["result"]["confirm"] == device.confirm_mode
    device_pub = bytes.fromhex(begin["result"]["device_pub"])
    assert begin["result"]["code"] == cp.comparison_code(host_pub, device_pub)
    key = cp.derive_key(cp.shared_secret(host_priv, device_pub), host_pub, device_pub)
    nonce = bytes.fromhex(begin["result"]["pair_nonce"])
    if device.confirm_mode == "face_down":
        early = device.send(cp.build_command(2, "pair_confirm", key=key, host_pub=host_pub, nonce=nonce))
        assert early["error"] == "confirm_required"
        device.on_accel_z(-0.95)
        clock.now += cp.PAIR_GESTURE_MS
        device.on_accel_z(-0.95)
        assert device.output[-1] == {"type": "event", "event": "pair_confirmed"}
        device.on_accel_z(0.0)
    done = device.send(cp.build_command(3, "pair_confirm", key=key, host_pub=host_pub, nonce=nonce))
    assert done["ok"] and done["result"]["paired_hosts"] >= 1
    return host_pub, key


def authed(device, cmd_id, op, args, host_pub, key):
    nonce = bytes.fromhex(device.send(cp.build_command(cmd_id, "challenge"))["result"]["nonce"])
    return device.send(cp.build_command(cmd_id + 1, op, args, key=key, host_pub=host_pub, nonce=nonce))


def test_read_only_ops_and_framing_errors():
    device, _ = make_device(Clock())
    assert device.send(cp.build_command(1, "ping"))["result"] == {"uptime_ms": 1000}
    info = device.send(cp.build_command(2, "info"))["result"]
    assert info["radios"] == "disabled" and info["commands"] == 1
    assert info["confirm_mode"] == "host" and info["pairing_transport"] == "usb"
    assert info["firmware"] == cp.FIRMWARE_VERSION and info["ops"] == cp.OPS
    assert device.send("nope")["error"] == "bad_frame"
    assert device.send('{"v":2,"id":3,"op":"ping"}')["error"] == "bad_version"
    assert device.send('{"v":1,"id":4,"op":"format_flash"}')["error"] == "unknown_op"
    assert device.send("x" * 600)["error"] == "line_too_long"
    assert device.send(cp.build_command(5, "ping"))["ok"]


def test_pairing_authenticated_command_replay_and_revocation():
    clock = Clock()
    device, _ = make_device(clock)
    host_priv = bytes(range(32))
    unpaired = device.send(cp.build_command(9, "set_stream", {"enabled": True, "rate_hz": 10},
                                            key=bytes(32), host_pub=cp.public_key(host_priv), nonce=bytes(16)))
    assert unpaired["error"] == "not_paired"
    host_pub, key = pair(device, clock, host_priv)
    ok = authed(device, 10, "set_stream", {"enabled": False, "rate_hz": 5}, host_pub, key)
    assert ok["ok"] and ok["result"] == {"stream": False, "rate_hz": 5, "volatile": True}
    # Replay of the previous authenticated line fails: the challenge is single use.
    replay_line = cp.build_command(11, "set_stream", {"enabled": True, "rate_hz": 20}, key=key, host_pub=host_pub,
                                   nonce=bytes(16))
    assert device.send(replay_line)["error"] == "stale_challenge"
    # Wrong key is rejected.
    wrong = authed(device, 20, "set_stream", {"enabled": True, "rate_hz": 20}, host_pub, bytes(32))
    assert wrong["error"] == "unauthorized" and device.sample_rate_hz == 5
    assert authed(device, 30, "unpair", None, host_pub, key)["result"] == {"paired_hosts": 0}
    assert authed(device, 40, "set_stream", {"enabled": True, "rate_hz": 20}, host_pub, key)["error"] == "not_paired"


def test_vector_line_is_accepted_by_simulator():
    clock = Clock()
    device, queue = make_device(clock, VECTORS["device_priv"])
    assert device.device_pub.hex() == VECTORS["device_pub"]
    pair(device, clock, bytes.fromhex(VECTORS["host_priv"]))
    queue.append(bytes.fromhex(VECTORS["nonce"]))
    assert device.send(cp.build_command(50, "challenge"))["result"]["nonce"] == VECTORS["nonce"]
    response = device.send(VECTORS["set_stream_line"])
    assert response["ok"] and device.sample_rate_hz == 10


def test_reset_gesture_clears_pairings_and_rotates_identity():
    clock = Clock()
    device, _ = make_device(clock)
    device.confirm_mode = "face_down"
    pair(device, clock, bytes(range(32)))
    old_pub = device.device_pub
    device.on_accel_z(0.0)
    reset = device.send(cp.build_command(60, "reset_pairings"))
    assert reset["ok"] and reset["result"]["confirm"] == "face_down"
    refused = device.send(cp.build_command(61, "reset_confirm", {"reset_nonce": reset["result"]["reset_nonce"]}))
    assert refused["error"] == "confirm_required" and device.pairings
    device.on_accel_z(-1.0)
    clock.now += cp.RESET_GESTURE_MS - 1
    device.on_accel_z(-1.0)
    assert device.pairings
    clock.now += 1
    device.on_accel_z(-1.0)
    assert device.output[-1] == {"type": "event", "event": "pairings_reset"}
    assert not device.pairings and device.device_pub != old_pub
    assert device.confirm_mode == "face_down"


def test_host_confirmed_pairing_needs_no_gesture_and_is_session_bound():
    clock = Clock()
    device, _ = make_device(clock)
    device.on_host_session(True)
    host_priv = bytes(range(32))
    host_pub = cp.public_key(host_priv)
    begin = device.send(cp.build_command(1, "pair_begin", {"host_pub": host_pub.hex()}))
    assert begin["result"]["confirm"] == "host"
    device_pub = bytes.fromhex(begin["result"]["device_pub"])
    key = cp.derive_key(cp.shared_secret(host_priv, device_pub), host_pub, device_pub)
    nonce = bytes.fromhex(begin["result"]["pair_nonce"])
    device.on_host_session(False)  # the USB session that asked is gone
    assert device.output[-1] == {"type": "event", "event": "pair_cancelled"}
    device.on_host_session(True)
    stale = device.send(cp.build_command(2, "pair_confirm", key=key, host_pub=host_pub, nonce=nonce))
    assert stale["error"] == "no_pending_pairing"
    pair(device, clock, host_priv)
    assert len(device.pairings) == 1


def test_pairing_ops_are_usb_only():
    device, _ = make_device(Clock())
    host_pub = cp.public_key(bytes(range(32)))
    for op, args in (("pair_begin", {"host_pub": host_pub.hex()}), ("reset_pairings", None),
                     ("reset_confirm", {"reset_nonce": "00" * 16}), ("set_confirm_mode", {"mode": "host"})):
        response = device.send(cp.build_command(5, op, args), transport="radio")
        assert (response["error"], response["code"]) == ("usb_required", -9), op
    assert device.send(cp.build_command(6, "ping"), transport="radio")["ok"]
    assert device._pending is None and device._reset_started is None


def test_host_confirmed_reset_and_confirm_mode_switch():
    clock = Clock()
    device, _ = make_device(clock)
    host_pub, key = pair(device, clock, bytes(range(32)))
    assert authed(device, 10, "set_confirm_mode", {"mode": "sideways"}, host_pub, key)["error"] == "bad_args"
    strict = authed(device, 12, "set_confirm_mode", {"mode": "face_down"}, host_pub, key)
    assert strict["result"] == {"confirm_mode": "face_down", "persisted": True}
    assert device.send(cp.build_command(14, "status"))["result"]["confirm_mode"] == "face_down"
    relaxed = authed(device, 15, "set_confirm_mode", {"mode": "host"}, host_pub, key)
    assert relaxed["result"]["confirm_mode"] == "host"
    old_pub = device.device_pub
    reset = device.send(cp.build_command(20, "reset_pairings"))["result"]
    assert reset["confirm"] == "host" and len(reset["reset_nonce"]) == 32
    wrong = device.send(cp.build_command(21, "reset_confirm", {"reset_nonce": "00" * 16}))
    assert wrong["error"] == "no_pending_reset" and device.pairings
    assert device.send(cp.build_command(22, "pair_cancel"))["result"] == {"cancelled": True}
    reset = device.send(cp.build_command(23, "reset_pairings"))["result"]
    device.send(cp.build_command(24, "reset_confirm", {"reset_nonce": reset["reset_nonce"]}))
    assert device.output[-2]["result"] == {"reset": True, "paired_hosts": 0}
    assert device.output[-1] == {"type": "event", "event": "pairings_reset"}
    assert not device.pairings and device.device_pub != old_pub


def test_pending_pairing_expires():
    clock = Clock()
    device, _ = make_device(clock)
    device.send(cp.build_command(1, "pair_begin", {"host_pub": cp.public_key(bytes(range(32))).hex()}))
    clock.now += cp.PAIRING_TIMEOUT_MS
    device.tick()
    assert device.output[-1] == {"type": "event", "event": "pair_expired"}


def test_responses_never_split_telemetry_lines():
    """Hosts demultiplex by record type; every emitted record is a single JSON line."""
    device, _ = make_device(Clock())
    device.send(cp.build_command(1, "status"))
    stream = "\n".join(
        ['{"type":"imu","seq":1,"timestamp_ms":10,"accel_g":[0,0,1],"gyro_dps":[0,0,0]}']
        + [json.dumps(record, separators=(",", ":")) for record in device.output]
        + ['{"type":"imu","seq":2,"timestamp_ms":60,"accel_g":[0,0,1],"gyro_dps":[0,0,0]}']) + "\n"
    types = [json.loads(line)["type"] for line in stream.splitlines()]
    assert types == ["imu", "resp", "imu"]
    assert all(len(line.encode()) <= 1024 for line in stream.splitlines())


@pytest.mark.skipif(shutil.which("g++") is None, reason="needs a host C++ compiler")
def test_firmware_command_processor_host_build():
    result = subprocess.run([sys.executable, str(ROOT / "tests" / "host" / "run_host_tests.py")],
                            capture_output=True, text=True, timeout=300)
    assert result.returncode == 0, result.stdout + result.stderr


def test_calibration_get_set_reset_matches_firmware():
    clock = Clock()
    device, _ = make_device(clock)
    got = device.send(cp.build_command(1, "cal_get"))
    assert got["ok"] and got["result"]["rev"] == 0 and got["result"]["default"] is True
    assert got["result"]["mount"] == "+x+y+z" and got["result"]["persisted"] is False
    host_pub, key = pair(device, clock, bytes(range(32)))
    ok = authed(device, 2, "cal_set", {"ab": [0.01, 0, -0.02], "mount": "-y+x+z", "rate_hz": 10}, host_pub, key)
    assert ok["ok"] and ok["result"]["rev"] == 1 and ok["result"]["persisted"] is True
    assert ok["result"]["mount"] == "-y+x+z" and device.sample_rate_hz == 10 and ok["result"]["default"] is False
    for bad in ({"as": [1.5, 1, 1]}, {"mount": "+y+x+z"}, {"rate_hz": 7}, {"bogus": 1}, {}, {"persist": True}):
        assert authed(device, 3, "cal_set", bad, host_pub, key)["error"] == "bad_args"
    assert device.cal_rev == 1
    volatile = authed(device, 4, "cal_set", {"roll0": 4, "persist": False}, host_pub, key)
    assert volatile["result"]["persisted"] is False and volatile["result"]["ab"] == [0.01, 0, -0.02]
    reset = authed(device, 5, "cal_reset", None, host_pub, key)
    assert reset["result"]["default"] is True and reset["result"]["rev"] == 3 and device.sample_rate_hz == 20
