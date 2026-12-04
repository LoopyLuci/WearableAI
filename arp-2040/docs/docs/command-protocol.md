# ARP-2040 command channel, version 1

**Status:** Implemented in firmware 0.2.0, Studio, the host MCP server (read-only queries) and the Python simulator. Host-tested, and flashed and validated on a real board on 2026-12-04 **except the physical face-down pairing steps**, which still need a person (see "Hardware validation").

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
| `not_paired`, `confirm_required`, `not_ready`, `rng_unavailable` | -1 | **NOT_READY**: valid request, but the device can't do it yet. The host should not retry blindly. |
| `no_pending_pairing` | -4 | Invalid state |
| `stale_challenge` | -5 | Challenge missing, used or expired |
| `busy` | -6 | Another pairing or reset is pending |
| `unauthorized` | -9 | MAC or proof failed |
| `too_many_pairings` | -11 | Pairing table full (4 hosts) |

Events: `pair_confirmed`, `pair_expired`, `pairings_reset`, `reset_expired`.

## Operations

| op | Auth | Effect |
|---|---|---|
| `ping` | none | `{uptime_ms}` |
| `info` | none | Device, firmware, command version, ops, `device_pub`, paired host count, `pairing_persistence:"ram"`, `radios:"disabled"`, `rng` |
| `status` | none | IMU/stream state, rate, sample and command counters, pending flags |
| `challenge` | none | A single-use 16-byte `nonce`, valid for 30 s; each new challenge replaces the previous one |
| `pair_begin` | none + physical | Starts pairing. Returns `device_pub`, a 6-digit `code`, `pair_nonce`, and `confirm:"face_down"`, `hold_ms`, `timeout_ms` |
| `pair_confirm` | MAC with the derived key + physical gesture | Stores the pairing |
| `pair_cancel` | none | Abandons a pending pairing |
| `set_stream` | paired + challenge + MAC | `enabled` and `rate_hz` (5, 10, 20 or 50). Volatile: reverts at reset |
| `unpair` | paired + challenge + MAC | Revokes the calling host's pairing |
| `reset_pairings` | physical gesture | After a 5 s face-down hold, clears all pairings and rotates the device identity |

## Authentication

- **Identity:** at boot the device generates an X25519 keypair. The entropy comes from the RP2040 ring oscillator (Von Neumann-debiased, with a bounded number of reads) mixed with BLAKE2b. If the entropy health check fails, `info.rng` reports `unavailable` and pairing fails closed. Studio keeps one X25519 host identity per installation.
- **Key agreement:** `K = BLAKE2b-256(key = X25519(shared), "arp2040-pair-v1" ‖ host_pub ‖ device_pub)`. Low-order (all-zero shared) keys are refused.
- **Comparison code:** `BLAKE2b-256("arp2040-pair-code-v1" ‖ host_pub ‖ device_pub)[0..4]` as a big-endian integer mod 10^6, shown with 6 digits. Studio recomputes it and aborts if it doesn't match the device's value. The board has no display, so over USB the out-of-band confirmation is physical: the board must be held face down (accelerometer Z ≤ -0.8 g) for 1.5 s while the request is pending. Future radio clients with a display compare the code instead.
- **Command MAC:** the `mac` member must be the final member, written exactly as `,"mac":"<64 lowercase hex>"}`. `mac = BLAKE2b-256(key = K, "arp2040-cmd-v1\n" ‖ prefix)`, where `prefix` is every byte of the line before `,"mac":"`. Verification is byte-exact, so no JSON canonicalization is needed. Comparisons run in constant time.
- **Replay protection:** an authenticated command must carry the current challenge nonce. The nonce is consumed before the MAC is checked (one attempt per challenge) and expires after 30 s. `pair_confirm` instead uses the single-use `pair_nonce`. A bad proof abandons the pending pairing.
- **Persistence:** device pairings are held **in RAM only** in v1, and a power cycle clears them. Writing flash needs hardware validation of a reserved flash region first. Studio stores its host identity and pairing keys as JSON in its app data folder; protecting them with OS key storage (DPAPI/Keychain/libsecret) is a follow-up.

## Implementations and tests

| Component | Location | Tests |
|---|---|---|
| Firmware core (portable C++17) | `arp-2040/firmware/src/transport/CommandProtocol.cpp` | `tests/host/test_command_protocol.cpp`, built by `tests/host/run_host_tests.py` (g++ with Monocypher and ArduinoJson) and run from pytest |
| Firmware integration | `arp-2040/firmware/src/main.cpp` | PlatformIO compile in CI |
| Simulator and reference | `arp-2040/host-tools/device-emulator/command_protocol.py` | `tests/unit/test_command_protocol.py` |
| Shared vectors | `arp-2040/tests/vectors/command_protocol_v1.json` | Checked by C++, Python and Rust |
| Studio backend | `arp-2040-studio/src-tauri/src/device_commands.rs`, `protocol.rs`, `serial.rs` | `cargo test` |
| Studio UI | `arp-2040-studio/src/DeviceCommands.tsx` (Devices tab, shown only when `commands:1` is advertised) | `npm run build`; needs a GUI check with hardware |
| MCP | `arp-2040-studio/tools/mcp-server`: `device_query` (ping, info or status only) | `cargo test` with a fake serial device |

Crypto libraries: Monocypher 4.0.2 (vendored, CC0/BSD-2) in firmware; `x25519-dalek` and `blake2` in Studio; `cryptography` and `hashlib` in Python.

## Hardware validation

**Done 2026-12-04** (Nano RP2040 Connect on COM20, firmware 0.2.0 built from `4e51cbd`, flashed with `picotool load -v -x`, flash verified): 27 of 27 checks passed in Phase A, which needs no physical action. These cover 20 Hz telemetry with no gaps, `capabilities.commands:1`, ping/info/status/challenge, every unpaired rejection (`not_paired`, `unauthorized`, `no_pending_pairing`, `confirm_required`, `busy`, `bad_version`, `unknown_op`, `bad_frame`, `bad_args`, `line_too_long`), the on-board X25519/BLAKE2b comparison code matching the host's, and 40 interleaved commands with zero telemetry gaps. The report is `arp-2040/tests/hardware/results/2026-12-04-phase-a.json`. Studio's Devices tab was also checked against the board (read-only queries).

**Still needs a person** (Phase B): pairing needs the board held face down (az at or below -0.8 g for 1.5 s). Close any program that has COM20 open (including a connected Studio Devices tab), then run from `arp-2040`:

```powershell
python tests/hardware/validate_command_channel.py --port COM20 --pair            # pairing, set_stream, replay, unpair
python tests/hardware/validate_command_channel.py --port COM20 --pair --reset    # also the 5 s reset hold
```

The script prints the code and says when to flip the board face down (you have 60 s). Alternatively use Studio: Devices, open COM20, **Pair this device**, compare the code, hold the board face down, **Finish pairing**, then change the rate and unpair.

### Restore the previous firmware

The pre-0.2.0 image is `C:\Users\limpi\wai-shots\firmware-before-commands.bin` (117,840 bytes, SHA-256 `9E517A6A2E6A8725B2F1C586829B6AD8C77AE3C84CFB804A7D78D9A4CC917BA7`; it matched the board's flash byte for byte before flashing). A full 16 MB image of the flash is `flash-full-before-0.2.0.bin` in the same folder (SHA-256 `BAFFD763C74B35A77B5EEAA9AE2F3A7767F63F94106771CB438D67A485E959EA`).

```powershell
# 1. Enter the ROM bootloader (or double-tap the reset button)
$p = New-Object System.IO.Ports.SerialPort COM20,1200; $p.Open(); Start-Sleep -m 300; $p.Close()
# 2. Flash and verify, then reboot
& C:\Users\limpi\.platformio\packages\tool-rp2040tools\picotool.exe load -v -x C:\Users\limpi\wai-shots\firmware-before-commands.bin -t bin -o 0x10000000
```

Use `flash-full-before-0.2.0.bin` in step 2 to restore the whole flash (several minutes). Without a working USB port, hold BOOTSEL while plugging the board in; the drive `RPI-RP2` appears.
