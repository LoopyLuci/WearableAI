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
    host_pub = cp.public_key(host_priv)
    begin = device.send(cp.build_command(1, "pair_begin", {"host_pub": host_pub.hex()}))
    assert begin["ok"], begin
    device_pub = bytes.fromhex(begin["result"]["device_pub"])
    assert begin["result"]["code"] == cp.comparison_code(host_pub, device_pub)
    key = cp.derive_key(cp.shared_secret(host_priv, device_pub), host_pub, device_pub)
    nonce = bytes.fromhex(begin["result"]["pair_nonce"])
    early = device.send(cp.build_command(2, "pair_confirm", key=key, host_pub=host_pub, nonce=nonce))
    assert early["error"] == "confirm_required"
    device.on_accel_z(-0.95)
    clock.now += cp.PAIR_GESTURE_MS
    device.on_accel_z(-0.95)
    assert device.output[-1] == {"type": "event", "event": "pair_confirmed"}
    done = device.send(cp.build_command(3, "pair_confirm", key=key, host_pub=host_pub, nonce=nonce))
    assert done["ok"] and done["result"]["paired_hosts"] == 1
    return host_pub, key


def authed(device, cmd_id, op, args, host_pub, key):
    nonce = bytes.fromhex(device.send(cp.build_command(cmd_id, "challenge"))["result"]["nonce"])
    return device.send(cp.build_command(cmd_id + 1, op, args, key=key, host_pub=host_pub, nonce=nonce))


def test_read_only_ops_and_framing_errors():
    device, _ = make_device(Clock())
    assert device.send(cp.build_command(1, "ping"))["result"] == {"uptime_ms": 1000}
    info = device.send(cp.build_command(2, "info"))["result"]
    assert info["radios"] == "disabled" and info["commands"] == 1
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
    pair(device, clock, bytes(range(32)))
    old_pub = device.device_pub
    device.on_accel_z(0.0)
    assert device.send(cp.build_command(60, "reset_pairings"))["ok"]
    device.on_accel_z(-1.0)
    clock.now += cp.RESET_GESTURE_MS - 1
    device.on_accel_z(-1.0)
    assert device.pairings
    clock.now += 1
    device.on_accel_z(-1.0)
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
