"""The hardware validator's firmware gating (no board needed)."""
import importlib.util
import sys
import types
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "host-tools" / "device-emulator"))


@pytest.fixture(scope="module")
def validator():
    if "serial" not in sys.modules:
        try:
            import serial  # noqa: F401
        except ImportError:
            sys.modules["serial"] = types.ModuleType("serial")
    spec = importlib.util.spec_from_file_location("validate_command_channel", ROOT / "tests" / "hardware" / "validate_command_channel.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


@pytest.mark.parametrize("version,ok", [("0.2.0", True), ("0.3.0", True), ("0.4.0", True), ("0.4.3", True), ("0.5.0", True),
                                        ("0.1.9", False), ("0.6.0", False), ("1.4.0", False), (None, False), ("", False)])
def test_firmware_gate(validator, version, ok):
    assert validator.firmware_supported(version) is ok


def test_confirm_mode_selection(validator):
    assert validator.gesture_confirm({}) is True                      # 0.2.x has no confirm_mode
    assert validator.gesture_confirm({"confirm_mode": "face_down"}) is True
    assert validator.gesture_confirm({"confirm_mode": "host"}) is False


def test_firmware_minor(validator):
    assert validator.firmware_minor("0.4.0") == (0, 4)
    assert validator.firmware_minor("0.3.1") < (0, 4)
    assert validator.firmware_minor(None) == (0, 0)
