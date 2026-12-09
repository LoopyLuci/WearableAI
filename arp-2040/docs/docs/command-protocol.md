# ARP-2040 command channel, version 1

**Status:** Implemented in firmware 0.4.0 (calibration ops added; 0.3.0 had the rest), Studio, the host MCP server (read-only queries) and the Python simulator. Host-tested, and flashed and validated end to end on a real board through Studio on 2026-12-06, including pairing, authenticated commands, reset and strict mode (see "Hardware validation").

The command channel lets a host send commands to the Nano RP2040 Connect over the same USB CDC link that carries `arp2040-jsonl` v1 telemetry, without changing or interrupting the telemetry contract. The decision record is `docs/adr/0001-device-command-channel.md`, and the pairing defaults are in `docs/adr/0002-device-pairing-defaults.md`.

## Framing and multiplexing

- **Host to device:** one JSON object per line (UTF-8, `\n` terminated, `\r\n` accepted), at most **512 bytes** per line. Longer lines are discarded up to the next newline and answered with `line_too_long`.
- **Device to host:** one JSON object per line, routed by `"type"`. Telemetry keeps `capabilities`, `imu` and `error`. The command channel adds `resp` (a reply to one command) and `event` (an asynchronous notification). The firmware writes every record whole from its single main loop, so command records can never split or interleave with a telemetry record.
- **Discovery:** `capabilities` gains an optional `"commands":1` member. v1 hosts ignore unknown members, so the telemetry profile stays at version 1. Hosts show command features only when `commands` is present.
- **Bounded cost:** the firmware drains at most 64 received bytes per loop iteration and handles at most one command per line, so the telemetry cadence stays stable.

## Command format

```json
{"v":1,"id":7,"op":"status"}
{"v":1,"id":8,"op":"set_stream","args":{"enabled":true,"rate_hz":10},"host":"<64 hex>","nonce":"<32 hex>","mac":"<64 hex>"}
```

- `v` is the command protocol version, which must be `1`; anything else gets `bad_version` (code -12).
- `id` is an integer from 1 to 2^31-1 that the host chooses and the reply echoes. Unparseable lines get `id: 0`.
- `op` must be a known operation. An unknown operation is echoed as `""`, so host text is never reflected back.
- Authenticated commands carry `host` (the host's X25519 public key), `nonce` and a final `mac` member (see Authentication).

## Replies and events

```json
{"type":"resp","id":7,"op":"status","ok":true,"result":{...}}
{"type":"resp","id":8,"op":"set_stream","ok":false,"error":"not_paired","code":-1}
{"type":"event","event":"pair_confirmed"}
```

Error codes reuse `arp::ErrorCode` values:

| error | code | meaning |
|---|---|---|
| `bad_frame`, `line_too_long`, `unknown_op`, `bad_args` | -3 | Malformed or invalid request |
| `bad_version` | -12 | Unsupported command protocol version |
| `usb_required` | -9 | A reset or confirmation-mode operation arrived over a non-USB transport |
| `usb_or_ble_required` | -9 | `wifi_set` or `wifi_clear` arrived over Wi-Fi (firmware 0.5.0) |
| `session_required` | -9 | A radio peer sent a command that needs a session without having opened one (0.5.0) |
| `pair_window_closed` | -1 (NOT_READY) | Pairing over BLE needs a face-down hold first; the window lasts 60 s and one `pair_begin` (0.5.0) |
| `not_paired`, `confirm_required`, `not_ready`, `rng_unavailable` | -1 | **NOT_READY**: valid request, but the device can't do it yet. The host should not retry blindly. |
| `no_pending_pairing`, `no_pending_reset` | -4 | Invalid state (nothing pending, wrong request nonce, or requested in an earlier USB session) |
| `stale_challenge` | -5 | Challenge missing, used or expired |
| `busy` | -6 | Another pairing or reset is pending |
| `unauthorized` | -9 | MAC or proof failed |
| `too_many_pairings` | -11 | Pairing table full (4 hosts) |

Events: `pair_confirmed`, `pair_expired`, `pair_cancelled`, `pairings_reset`, `reset_expired`.

## Operations

| op | Auth | Effect |
|---|---|---|
| `ping` | none | `{uptime_ms}` |
| `info` | none | Device, firmware, command version, ops, `device_pub`, paired host count, `pairing_persistence:"ram"`, `confirm_mode` (`host` or `face_down`), `radios` (`disabled`, or `ble+wifi` on firmware 0.5.0), `rng`; firmware 0.5.0 adds `board` (the board id), `radio` (the active radio), `radio_mode` and `wifi` (`none`, `configured`, or the connection state) |
| `status` | none | IMU/stream state, rate, sample and command counters, pending flags |
| `challenge` | none | A single-use 16-byte `nonce`, valid for 30 s; each new challenge replaces the previous one |
| `pair_begin` | none (USB only) | Starts pairing. Returns `device_pub`, a 6-digit `code`, `pair_nonce`, and `confirm` (`host` by default, `face_down` in strict mode), `hold_ms`, `timeout_ms` |
| `pair_confirm` | MAC with the derived key, same USB session; in strict mode also the face-down hold | Stores the pairing |
| `pair_cancel` | none | Abandons a pending pairing or reset |
| `set_stream` | paired + challenge + MAC | `enabled` and `rate_hz` (5, 10, 20 or 50). Volatile: reverts at reset |
| `unpair` | paired + challenge + MAC | Revokes the calling host's pairing |
| `reset_pairings` | none (USB only) | Requests a reset. Returns `confirm`, a single-use `reset_nonce`, `hold_ms`, `timeout_ms` |
| `reset_confirm` | `reset_nonce`, same USB session; refused in strict mode | Clears all pairings and rotates the device identity. In strict mode only the 5 s face-down hold completes the reset |
| `set_confirm_mode` | paired + challenge + MAC (USB only) | `mode`: `host` or `face_down`. Stored in the last flash sector; returns `confirm_mode` and `persisted` |
| `cal_get` | none | The board's calibration (see below) with `rev`, `default` and `persisted` (0.4.0) |
| `cal_set` | paired + challenge + MAC | Partial update: any of the calibration members below, plus `persist` (default `true`). Every value is validated (`bad_args` otherwise); unknown members are rejected. Returns the new calibration. A `rate_hz` change also sets the stream rate (0.4.0) |
| `cal_reset` | paired + challenge + MAC | Restores every calibration default (stream rate 20 Hz) and stores that (0.4.0) |
| `wifi_set` | paired; USB (challenge + MAC) or a BLE session; never over Wi-Fi | `ssid` and `psk`. Stores the network. The reply is `{configured, persisted, mode}`; the key is never echoed (0.5.0) |
| `wifi_clear` | as `wifi_set` | Forgets the network (0.5.0) |
| `wifi_status` | paired (challenge + MAC, or a session) | `configured`, `ssid`, `state`, `ip`, `rssi`, `radio`, `radio_mode` (0.5.0) |
| `radio_set` | paired (challenge + MAC, or a session) | `mode`: `auto`, `ble` or `wifi`. Stored in flash (0.5.0) |

### Calibration (firmware 0.4.0)

```json
{"rev":3,"ab":[0.01200,-0.00400,0.03100],"as":[1.00100,0.99800,0.98700],"gb":[0.4200,-0.1500,0.0800],"mount":"+x+y+z",
 "lpf_hz":0.00,"rate_hz":20,"roll0":0.00,"pitch0":0.00,"stride_m":0.000,"height_cm":0,"speed_scale":1.000,"default":false,"persisted":true}
```

| member | range | applied by | meaning |
|---|---|---|---|
| `ab` | each ±0.5 g | board | accelerometer offset, subtracted from the raw reading |
| `as` | each 0.8–1.25 | board | accelerometer scale, multiplied after the offset |
| `gb` | each ±50 °/s | board | gyro bias, subtracted |
| `mount` | signed axis permutation with determinant +1, e.g. `"-y+x+z"` | board | body axis i = sign × board axis; body frame is x forward, y left, z up |
| `lpf_hz` | 0 (off) or up to 25 | board | first-order low-pass cut-off on the 104 Hz sensor data |
| `rate_hz` | 5, 10, 20, 50 | board | stream rate used after boot |
| `roll0`, `pitch0` | ±180, ±90 degrees | hosts | angle reference subtracted from tilt |
| `height_cm` | 0 (unset) or 50–250 | hosts | user height, for the estimated stride (0.414 × height) |
| `stride_m` | 0 (unset) or 0.2–2.5 m | hosts | calibrated stride |
| `speed_scale` | 0.5–2 | hosts | speed correction factor |

The board's pipeline is `board = (raw − ab) × as` (gyro: `raw − gb`), then `mount`, then the low-pass, then the ±4 g / ±2000 °/s clamp. The face-down gesture uses the calibrated board-frame Z. `capabilities` adds `"cal_rev"` (raised on every change since boot, so hosts can re-read) and `"calibrated"` (not all defaults). The record is stored with the confirmation mode in the settings sector (record v2, FNV-1a check; v1 records still load). Studio's Firmware → Clear device settings erases both. `info` lists 15 ops; its reply is up to about 530 bytes, so hosts must accept device lines up to 1024 bytes (Studio and Wearables do). See `docs/CALIBRATION.md` and ADR 0004.

## Radio links (firmware 0.5.0)

Over Bluetooth LE and Wi-Fi the same command lines travel inside the radio session described in `radio-protocol.md`, which authenticates and
encrypts every frame, so commands carry no `challenge` or `mac` there. USB is unchanged. Over the radios an unpaired peer may only use `info`,
`ping`, `pair_begin`, `pair_confirm` and `pair_cancel` (pairing only over BLE after a face-down hold), `reset_pairings`, `reset_confirm` and
`set_confirm_mode` stay USB-only, and `wifi_set` and `wifi_clear` need USB or a BLE session.

## Authentication

- **Identity:** at boot the device generates an X25519 keypair. The entropy comes from the RP2040 ring oscillator (Von Neumann-debiased, with a bounded number of reads) mixed with BLAKE2b. If the entropy health check fails, `info.rng` reports `unavailable` and pairing fails closed. Studio keeps one X25519 host identity per installation.
- **Key agreement:** `K = BLAKE2b-256(key = X25519(shared), "arp2040-pair-v1" ‖ host_pub ‖ device_pub)`. Low-order (all-zero shared) keys are refused.
- **Comparison code:** `BLAKE2b-256("arp2040-pair-code-v1" ‖ host_pub ‖ device_pub)[0..4]` as a big-endian integer mod 10^6, shown with 6 digits. Studio recomputes it and aborts if it doesn't match the device's value. Confirmation (firmware 0.3.0, ADR 0002 revised 2026-12-04): by default (`confirm_mode:"host"`) the user confirms in Studio and Studio sends `pair_confirm`. The board accepts it only over USB and only in the USB session (CDC DTR connection) that sent `pair_begin`; a disconnect cancels pending pairings and resets. In strict mode (`face_down`) the board must also be held face down (accelerometer Z ≤ -0.8 g for 1.5 s; 5 s for a reset). Future radio clients with a display compare the code instead.
- **Command MAC:** the `mac` member must be the final member, written exactly as `,"mac":"<64 lowercase hex>"}`. `mac = BLAKE2b-256(key = K, "arp2040-cmd-v1\n" ‖ prefix)`, where `prefix` is every byte of the line before `,"mac":"`. Verification is byte-exact, so no JSON canonicalization is needed. Comparisons run in constant time.
- **Replay protection:** an authenticated command must carry the current challenge nonce. The nonce is consumed before the MAC is checked (one attempt per challenge) and expires after 30 s. `pair_confirm` instead uses the single-use `pair_nonce`. A bad proof abandons the pending pairing.
- **Persistence:** device pairings are held **in RAM only** in v1, and a power cycle clears them. Only the confirmation mode and the calibration are stored, in a checksummed record in the last 4 KB flash sector (`0x10FFF000`), far above any firmware image. Studio's Firmware → Clear device settings erases that sector from the bootloader, which returns the board to Studio confirmation without the gesture. Studio stores its host identity and pairing keys as JSON in its app data folder; protecting them with OS key storage (DPAPI/Keychain/libsecret) is a follow-up.

## Implementations and tests

| Component | Location | Tests |
|---|---|---|
| Firmware core (portable C++17) | `arp-2040/firmware/src/transport/CommandProtocol.cpp` | `tests/host/test_command_protocol.cpp`, built by `tests/host/run_host_tests.py` (g++ with Monocypher and ArduinoJson) and run from pytest |
| Firmware integration | `arp-2040/firmware/src/main.cpp` | PlatformIO compile in CI |
| Simulator and reference | `arp-2040/host-tools/device-emulator/command_protocol.py` | `tests/unit/test_command_protocol.py` |
| Shared vectors | `arp-2040/tests/vectors/command_protocol_v1.json` | Checked by C++, Python and Rust |
| Studio backend | `arp-2040-studio/src-tauri/src/device_commands.rs`, `protocol.rs`, `serial.rs` | `cargo test` |
| Studio UI | `arp-2040-studio/src/DeviceCommands.tsx` (Devices tab, shown only when `commands:1` is advertised); Settings → Board pairing security (`panels/PairingSecurity.tsx`) | `npm run build`; GUI-checked on hardware 2026-12-06 |
| Studio hardware validation | `arp-2040-studio/src-tauri/src/validation.rs`, Validation tab | `cargo test`; 57 of 57 on the board |
| Studio firmware tools | `arp-2040-studio/src-tauri/src/firmware.rs`, Firmware tab (backup, flash, restore, automatic restore, clear settings) | `cargo test`; GUI-checked on hardware |
| MCP | `arp-2040-studio/tools/mcp-server`: `device_query` (ping, info or status only) | `cargo test` with a fake serial device |

Crypto libraries: Monocypher 4.0.2 (vendored, CC0/BSD-2) in firmware; `x25519-dalek` and `blake2` in Studio; `cryptography` and `hashlib` in Python.

## Hardware validation

**Firmware 0.3.0, 2026-12-06 (about 5:52 PM ET), through Studio's Validation tab:** 57 of 57 checks passed on the Nano RP2040 Connect on COM20, with no physical action. The report is `arp-2040/tests/hardware/results/2026-12-06-studio-validation-0.3.0.json`. Groups:

| Group | Checks |
|---|---|
| Telemetry and read-only commands | 7 (20.0 Hz, 0 gaps; `commands:1`; ping/info/status/challenge; default `confirm_mode:"host"`) |
| Rejections without a pairing | 7 (`not_paired`, `unauthorized`, -4 for nothing pending, stream unchanged) |
| Malformed input | 5 (`bad_version`, `unknown_op` not echoed, `bad_frame`, `bad_args`, `line_too_long`) |
| Pairing request handling | 7 (device code equals Studio's X25519/BLAKE2b result, `busy`, cancel, wrong key abandons) |
| Telemetry under command load | 3 (about 1,400 commands over 2 s: 50 samples at 20.0 Hz, 0 gaps, 0 bad lines) |
| Gesture-free pairing and authenticated commands | 10 (Studio-confirmed pairing, `set_stream` 10 Hz and cadence, replay rejected, invalid rate, off, back to 20 Hz) |
| Strict mode switch | 7 (stored in flash; `pair_begin` asks for the hold; Studio confirmation and `reset_confirm` refused; switched back) |
| Unpair | 2 |
| Reset all pairings (Studio-confirmed) | 6 (wrong nonce refused, identity rotates, old key rejected) |
| Strict mode persists across reboots; Studio can clear it | 3 |

The same day the Firmware tab backed up the board, restored the 0.2.0 backup, flashed 0.3.0 again, and **restored automatically** when a test image that reported the wrong version was flashed (all verified on the board). The Devices tab paired without the gesture, changed the rate to 10 Hz and back, unpaired and reset pairings. Settings turned strict mode on, and Firmware → Clear device settings turned it off without the gesture.

Earlier: firmware 0.2.0 on 2026-12-04, 27 of 27 no-gesture checks with `tests/hardware/validate_command_channel.py` (that script covers 0.2.0 only and refuses other versions).

### Restore the previous firmware

Use Studio → Firmware → Backups → **Restore…**. Studio keeps every backup in `%APPDATA%\com.luci.arp2040.studio\firmware\backups`, takes a fresh backup before every write, and restores it automatically if the new image does not come back. The manual commands below still work without Studio.


The pre-0.2.0 image is `C:\Users\limpi\wai-shots\firmware-before-commands.bin` (117,840 bytes, SHA-256 `9E517A6A2E6A8725B2F1C586829B6AD8C77AE3C84CFB804A7D78D9A4CC917BA7`; it matched the board's flash byte for byte before flashing). A full 16 MB image of the flash is `flash-full-before-0.2.0.bin` in the same folder (SHA-256 `BAFFD763C74B35A77B5EEAA9AE2F3A7767F63F94106771CB438D67A485E959EA`).

```powershell
# 1. Enter the ROM bootloader (or double-tap the reset button)
$p = New-Object System.IO.Ports.SerialPort COM20,1200; $p.Open(); Start-Sleep -m 300; $p.Close()
# 2. Flash and verify, then reboot
& C:\Users\limpi\.platformio\packages\tool-rp2040tools\picotool.exe load -v -x C:\Users\limpi\wai-shots\firmware-before-commands.bin -t bin -o 0x10000000
```

Use `flash-full-before-0.2.0.bin` in step 2 to restore the whole flash (several minutes). Without a working USB port, hold BOOTSEL while plugging the board in; the drive `RPI-RP2` appears.
