"""
arduino_mcp_toolkit.tools.security_tools — Crypto status & firmware signing tools
"""
from __future__ import annotations
import logging
from typing import Any
from arduino_mcp_toolkit.tools import tool
from arduino_mcp_toolkit.utils import unsupported_result

logger = logging.getLogger("arduino-mcp")


@tool(
    "arduino.crypto_status",
    "Get crypto subsystem status: ATECC608A presence, public key fingerprint, secure boot enabled.",
    {
        "type": "object",
        "properties": {
            "port": {"type": "string"},
        },
        "required": [],
    },
)
async def crypto_status(args: dict) -> str:
    return unsupported_result("arduino.crypto_status", "Crypto subsystem status (ATECC608A, secure boot)")



@tool(
    "arduino.sign_firmware",
    "Sign a firmware binary with the ATECC608A secure element.",
    {
        "type": "object",
        "properties": {
            "binary_path": {"type": "string"},
            "output_path": {"type": "string"},
            "key_slot": {"type": "integer", "default": 0},
        },
        "required": ["binary_path", "output_path"],
    },
)
async def sign_firmware(args: dict) -> str:
    return unsupported_result("arduino.sign_firmware", "Firmware signing with a secure element")
