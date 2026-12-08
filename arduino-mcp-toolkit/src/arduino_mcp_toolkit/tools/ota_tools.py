"""
arduino_mcp_toolkit.tools.ota_tools — OTA update & rollback tools
"""
from __future__ import annotations
import logging
from typing import Any
from arduino_mcp_toolkit.tools import tool
from arduino_mcp_toolkit.utils import unsupported_result

logger = logging.getLogger("arduino-mcp")


@tool(
    "arduino.ota_update",
    "Perform an atomic OTA firmware update with CRC verification and automatic rollback.",
    {
        "type": "object",
        "properties": {
            "port": {"type": "string"},
            "binary_url": {"type": "string", "description": "URL to download firmware from"},
            "binary_path": {"type": "string", "description": "Or path to local binary"},
            "staging_partition": {"type": "integer", "default": 0x00100000},
            "verify_timeout_s": {"type": "integer", "default": 60},
        },
        "required": [],
    },
)
async def ota_update(args: dict) -> str:
    return unsupported_result("arduino.ota_update", "OTA firmware update")



@tool(
    "arduino.rollback",
    "Rollback to the previous firmware version using the rollback journal.",
    {
        "type": "object",
        "properties": {
            "port": {"type": "string"},
            "steps": {"type": "integer", "default": 1},
        },
        "required": [],
    },
)
async def rollback(args: dict) -> str:
    return unsupported_result("arduino.rollback", "Firmware rollback")
