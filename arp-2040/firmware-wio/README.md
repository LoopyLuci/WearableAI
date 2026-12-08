# WearableAI firmware — Seeed Wio Terminal

Native port of the ARP-2040 firmware (command protocol v1 + calibration) to
the Seeed Wio Terminal (ATSAMD51P19 + RTL8720DN). Same wire protocol over USB
CDC as the Nano RP2040 Connect firmware, so Studio, the Wearables Android app
and the dashboard serial transport work against it unchanged once the device
is matched (VID 2886 / PID 802D). Design and research:
[`docs/WIO_TERMINAL_PORT.md`](../../docs/WIO_TERMINAL_PORT.md).

## Layout

- `wio_terminal/wio_terminal.ino` — platform layer: LIS3DHTR accel driver
  (Wire1), SAMD51 NVM settings store (last flash page, same v2 record layout
  as the Nano), ADC-noise entropy, LCD status display, telemetry loop.
- `wio_terminal/transport/`, `wio_terminal/calibration/`, `wio_terminal/monocypher.*`
  — vendored copies of the portable core, refreshed by
  `scripts/sync-shared-core.ps1` (also stamps firmware version `0.1.0` into
  the Wio copy of CommandProtocol.cpp).
- `scripts/build.ps1` — sync + compile with arduino-cli (`-Flash` to upload).

## Build and flash

Requires arduino-cli with the Seeeduino SAMD core and the ArduinoJson library:

```powershell
arduino-cli core update-index --additional-urls https://files.seeedstudio.com/arduino/package_seeeduino_boards_index.json
arduino-cli core install Seeeduino:samd --additional-urls https://files.seeedstudio.com/arduino/package_seeeduino_boards_index.json
arduino-cli lib install ArduinoJson

cd arp-2040/firmware-wio
./scripts/build.ps1            # sync shared core + compile (FQBN Seeeduino:samd:seeed_wio_terminal)
./scripts/build.ps1 -Flash     # compile + upload to COM21 (default; -Port COMx to change)
```

The sketch uses ~103 KB of the 512 KB flash. Upload is via the SAMD51
bootloader over USB CDC (bossac); if the board ever stops enumerating after a
failed upload, replug/repower it, or slide the power switch twice quickly to
enter bootloader mode (blue LED breathing) and upload again.

## Test

With the board attached and nothing else holding the port:

```powershell
python ../tests/hardware/validate_wio.py --port COM21
```

Requires pyserial and cryptography (via `host-tools/device-emulator`). The
validator checks capabilities/telemetry (including resting accel magnitude
≈ 1 g — lay the device flat), read-only and malformed-input handling,
host-confirm pairing, `set_stream` cadence, calibration round-trip, and
unpair. No physical gesture is needed in the default host-confirm mode.

## Status

Compile-verified (arduino-cli, Seeeduino:samd 1.8.6). First flash attempt on
2026-12-07 left the board non-enumerating on USB after the upload touch
failed; flashing/hardware validation is pending a physical replug or power
cycle of the device, after which `./scripts/build.ps1 -Flash` and the
validator above complete the loop. BLE/WiFi transports (RTL8720DN rpc
libraries) are phase 2 — see the port plan.
