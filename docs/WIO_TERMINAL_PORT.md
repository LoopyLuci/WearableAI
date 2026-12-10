# Wio Terminal port plan

Bringing the WearableAI device stack to the Seeed Wio Terminal as a second
hardware target alongside the Arduino Nano RP2040 Connect.

## Research summary (Seeed wiki, 2026-12-07)

Source: <https://wiki.seeedstudio.com/Wio-Terminal-Getting-Started/> and
<https://wiki.seeedstudio.com/Wio_Terminal_Intro/> plus the installed
Seeeduino SAMD core 1.8.6 sources.

| Item | Wio Terminal |
|---|---|
| MCU | ATSAMD51P19, ARM Cortex-M4F @ 120 MHz (boost 200 MHz), 512 KB internal flash, 192 KB RAM, 4 MB external QSPI flash |
| Wireless | Realtek RTL8720DN (dual-band Wi-Fi 802.11 a/b/g/n, BLE 5.0) — **Arduino only**, needs the RTL8720 firmware update from Seeed's wiki |
| Display | 2.4" ILI9341, 320×240 (`Seeed_Arduino_LCD` in the core, TFT_eSPI-based; do not install a second TFT_eSPI) |
| Sensors | LIS3DHTR 3-axis accelerometer (I2C on Wire1, SDA 78 / SCL 77, addr 0x18), light sensor (analog), MEMS microphone (pin 39) |
| Other I/O | Piezo buzzer (pin 12), IR emitter 940 nm, microSD slot, RTC (in SAMD51), 3 buttons (28/29/30), 5-way switch (31–35), 2 Grove ports, 40-pin GPIO, USB-C OTG |
| Toolchain | Arduino IDE / arduino-cli with `Seeeduino:samd:seeed_wio_terminal`; bootloader entered manually by double-sliding the power switch if USB serial vanishes |

Installed here: arduino-cli 1.4.0, `Seeeduino:samd` 1.8.6 (bundles
`Seeed_Arduino_LCD`, Wire/SPI/I2S/USBHost/FreeRTOS (FlashStorage is bundled but SAMD21-only — unused, see Settings persistence)), and a
Wio Terminal attached on COM21 (USB VID 2886 / PID 802D). PlatformIO is not
installed; arduino-cli is the build path (matches the wiki).

## Device role

The Wio Terminal becomes a **protocol-identical second board**: it speaks
`arp2040-jsonl` v1 telemetry plus command channel v1 over USB CDC, exactly
like the Nano RP2040 Connect firmware 0.4.0. Existing hosts therefore work
unchanged over USB serial:

- **WearableAI Studio** (Devices tab, pairing, calibration wizards, validation)
- **Wearables Android app** (USB-host CDC at 921600 with DTR session semantics)
- **arduino-dashboard** serial transport and the **MCP toolkit** device queries

## Architecture

Reuse the portable core; write only a platform layer:

| Piece | Source | Wio reuse |
|---|---|---|
| Command protocol (framing, ops, auth, pairing) | `arp-2040/firmware/src/transport/CommandProtocol.cpp` + `include/transport/CommandProtocol.h` | Copied flat into `firmware-wio/wio_terminal/` (transport/, calibration/, monocypher at sketch root — arduino-cli only compiles sketch-root sources) by `scripts/sync-shared-core.ps1`, which also stamps the Wio firmware version; host tests in `arp-2040/tests` remain the guard for the original |
| Calibration pipeline/profile | `firmware/src/calibration/` + `include/calibration/` | Same copy; accel path fully exercised, gyro path fed zeros (no gyro on Wio) |
| Crypto | Monocypher (vendored CC0/BSD-2) | Same copy; X25519/BLAKE2b pairing identical |
| Platform (Serial, settings store, entropy) | new `wio_terminal.ino` | USB CDC `write_line`; raw SAMD51 NVM last-page record (same v2 binary layout + FNV-1a check as the Nano settings sector; the core-bundled FlashStorage 0.5.0 is SAMD21-only and does not compile here); entropy from ADC noise + jitter hashed with BLAKE2b, health-checked like the Nano ROSC path (pairing fails closed when unhealthy) |
| Sensor HAL | new minimal LIS3DHTR driver in the sketch | I2C Wire1 @ 0x18, WHO_AM_I 0x33 check, 100 Hz ODR, ±2 g; raw→g via 12-bit scaling, verified live against resting |a| ≈ 1 g |
| Display | `Seeed_Arduino_LCD` (core-bundled) | Status screen only: device/link state, stream rate, live accel, pairing/calibration state. No protocol role. |

Notes and constraints:

- **Gyro is absent.** Telemetry keeps the `gyro_dps` field (zeros) so parsers
  see the same shape; `calibration.gb` is accepted/validated/stored but has no
  effect; the mount permutation and low-pass apply to accel as on the Nano.
  The face-down pairing gesture works unchanged (accel Z ≤ −0.8 g).
- **Settings persistence** uses a minimal raw SAMD51 NVMCTRL page store in the
  last 512-byte flash page (0x7FE00) with the same 256-byte v2 record layout
  as the Nano (`0x43505241` magic, FNV-1a check), read-back verified on every
  save, so confirm mode + calibration survive reboot; pairings stay RAM-only
  per ADR 0002. (The core-bundled FlashStorage 0.5.0 is SAMD21-only and does
  not compile for SAMD51 — discovered at first build.)
- **Firmware version string** is overridable without touching Nano builds:
  `CommandProtocol.cpp` now honors `-DARP_FIRMWARE_VERSION=...`; the Wio
  build defines `"0.1.0"` (its own release line), the Nano build keeps
  `"0.4.0"`.
- **Transports, phase 1:** USB CDC only (921600 8N1 hosts work as-is; the
  SAMD51 USB CDC ignores baud). **Phase 2 (future):** BLE/WiFi via the
  RTL8720DN rpc libraries (`Seeed_Arduino_rpcWiFi` / rpc BLE) after the
  wireless-core firmware update the wiki requires; the command processor
  already distinguishes `Transport::Usb` vs `Transport::Radio` for the
  USB-only pairing operations.
- **Sync discipline:** `arp-2040/firmware-wio/scripts/sync-shared-core.ps1`
  re-copies the portable files; run it after any core change and rebuild.
  The copies carry subdir layout (`shared/transport/`, `shared/calibration/`)
  plus flat `monocypher.{c,h}`; the build adds `-I<sketch>/shared`.

## App integration

| Surface | Change |
|---|---|
| Wearables Android | `usb_device_filter.xml` gains VID 10374 / PID 32813 (0x2886/0x802D); `KnownDevices` gains `isWioTerminal` + label. CDC candidate logic already accepts any CDC-ACM device. |
| WearableAI Studio | `board.rs` device matching gains the Seeed VID/PID as a runtime device (Devices tab, pairing, calibration). Firmware-tab flashing stays RP2040/picotool-only for now (Wio flashes via arduino-cli/bossac). |
| Studio MCP server | `supported_device_mode` gains (0x2886, 0x802D) → `"runtime"` so read-only `device_query` works. |
| arduino-mcp-toolkit | VID:PID table entry for board identification. |
| arduino-dashboard | No change: serial transport is generic. |

## Build, flash, test

```powershell
# from arp-2040/firmware-wio/
./scripts/build.ps1                 # sync shared core + arduino-cli compile
./scripts/build.ps1 -Flash          # upload to the attached board (COM21 default)
python ../tests/hardware/validate_wio.py --port COM21
```

`validate_wio.py` mirrors the Nano hardware validation in miniature: read-only
ops, malformed-input handling, telemetry rate/gap check, resting-|a| sanity,
host-confirmed pairing, `set_stream`, cal get/set/reset round-trip, unpair.
Hardware-in-the-loop limits: the six-position accel wizard and face-down
strict mode need a person moving the device; the resting-magnitude check
catches LIS3DHTR scale/register mistakes immediately.

## Risks

- LIS3DHTR scale/address/register details are verified live via the
  resting-magnitude check; if WHO_AM_I or magnitude disagrees, fix the driver
  constants, not the protocol.
- FlashStorage board support for SAMD51/Wio is compile-verified; if the
  library rejects the board's flash layout at runtime, fall back to the
  microSD record file (same byte layout).
- TFT_eSPI duplicate-library conflicts (wiki FAQ): use only the core-bundled
  `Seeed_Arduino_LCD`; do not install a separate TFT_eSPI.
- Shared-core copies can drift; the host C++/Python/Rust vector tests guard
  the originals, and the sync script is the only sanctioned refresh path.
