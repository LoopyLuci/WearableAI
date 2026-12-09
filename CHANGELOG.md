# Changelog

All notable changes to this repository will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed
- The desktop app is now **WearableAI Studio** (was ARP-2040 Studio): product name, window title, installer names, docs and user-facing text. The bundle identifier `com.luci.arp2040.studio` is unchanged so stored settings and keys keep working.
- Studio's **Kindle** tab is now **Mobile** (phones, tablets and e-readers; Kindle is one device kind). `wearableai://open/kindle` still opens it. Tauri command names (`kindle_*`) are unchanged.
- Docs and text no longer imply the ARP-2040 is the only target: it is one supported board (others: Wio Terminal).

### Added
- **Radios** (firmware 0.5.0): Bluetooth LE and Wi-Fi (station mode, TCP 47200, mDNS `_wearableai._tcp`) next to USB, behind an authenticated, encrypted radio session (mutual BLAKE2b proofs with the pairing key, ChaCha20-Poly1305 per frame, strict counters). No unauthenticated over-the-air control: unpaired radio peers can only use `info`, `ping` and pairing; pairing over BLE needs a face-down hold, never over Wi-Fi; `wifi_set` and `wifi_clear` need USB or a BLE session. New ops `wifi_set`, `wifi_clear`, `wifi_status`, `radio_set`, settings record v3 (the Wi-Fi key is stored in flash in plain text), a time-sharing scheduler for the NINA's single radio. The Wearables app connects over Bluetooth as well as USB OTG, with the same pairing and session; ComputeFabric gets Wi-Fi and Bluetooth transports. Host tests, shared vectors and builds pass; nothing has been run on a board yet. See `arp-2040/docs/docs/radio-protocol.md`.
- **Calibration** (firmware 0.4.0, Studio and Wearables): accelerometer six-position offset and scale, gyro bias, mounting orientation, angle zero, user height, stride from a measured walk or treadmill, speed correction, stream rate and low-pass filter. Stored and applied on the board (settings record v2, new ops `cal_get`, `cal_set`, `cal_reset`, `capabilities.cal_rev`/`calibrated`), so both apps share it. Studio's new Calibration tab and the Wearables Calibrate screen have the same guided wizards, live readouts (stillness, face, tilt, steps, estimated speed; elevation shown as not measurable because the board has no barometer), and profiles (save, load, export, import, delete) with host copies. Rust and Kotlin tests cover the shared math and the `cal_set` encoding. See `docs/CALIBRATION.md` and ADR 0004.
- **Wearables Android app** (`wearables-android/`, `com.luci.wearables` 0.1.0, minSdk 26): the wearable's own Kotlin/Compose app. USB-host CDC at 921600 with DTR, strict `arp2040-jsonl` decoding, the v1 command channel with X25519/BLAKE2b pairing (shared vectors), Android Keystore-sealed keys, a foreground session service, Device/Live/Board/Assist/Settings screens with a navigation rail on tablets, performance profiles that scale down on low-RAM devices, CSV export, and a router layer: ModelMistress (owner-approved PAIR, loopback chat completions, signer pin), MobileAgents (its generic, owner-approved Agent Gateway `ma-gateway/1`, MobileAgents ADR-014; older MobileAgents builds show "No API yet") and an on-device fallback. 37 JVM tests. Installed and opened on the Kindle (API 28).
- Design doc `docs/WEARABLES_ANDROID_DESIGN.md`, ADR 0003 (separate Wearables app; MobileAgents and ModelMistress are routers), and proposals for the contracts MobileAgents and ModelMistress would need (`docs/proposals/`).
- Assist: **Allow in MobileAgents** opens MobileAgents' own approval screen; Wearables then shows MobileAgents as Ready. The MobileAgents probe waits up to 10 s so a cold start of MobileAgents on a Fire tablet is not reported as "didn't answer".
- Proposal item for ModelMistress: build its llama engine for an ARMv8.0 baseline (the shipped `armv8.2-a+dotprod` build crashes with SIGILL on the Kindle's MT8183).
- CI job `android-wearables`: unit tests, lint and the debug APK.
- Studio Mobile tab: **Build the Wearables app** (Gradle `assembleDebug`, with a cleaned PATH), install then open Wearables and check it stays running, and a Wearables project folder in Settings.
- Studio Mobile tab: proven with a real Kindle Fire (KFTRWI, Android 9): detection, preflight, MobileAgents install over ADB and baseline report collection. The Install card shows a searching state instead of a momentary "No MobileAgents debug APK was found", and the OTG steps now mark ADB over Wi-Fi as optional.
- Studio Services tab: "Use newer build" / "Choose a binary…" / "Revert to previous" for the TransferDaemon scheduled task. Studio exports the current task XML first, asks Windows for administrator approval, points the task at the chosen transferd.exe (the recommended one is %LOCALAPPDATA%\transferdaemon\bin), and leaves the previous binary and data in place. Revert restores the backed-up task definition.
- Firmware 0.3.0: pairing and "reset all pairings" are confirmed in Studio over USB by default (no gesture), only in the USB session that made the request; strict mode (`set_confirm_mode`, stored in the last flash sector) also requires the face-down hold. New ops `reset_confirm` and `set_confirm_mode`; pairing ops are refused over non-USB transports.
- Studio Firmware tab: back up, flash (bundled 0.3.0, local build or imported image), restore, clear device settings. Every write is backed up first, verified, and restored automatically if the board does not come back with the expected firmware. Verified on the board, including an automatic restore.
- Studio Validation tab: the full 57-check command-channel suite on the board, including Studio-confirmed pairing, authenticated commands, replay, strict mode, unpair, reset and persistence across reboots. 57 of 57 passed on 2026-12-06 (`arp-2040/tests/hardware/results/2026-12-06-studio-validation-0.3.0.json`).
- Studio Services tab (start/stop/restart ComputeFabric node and relay, and TransferDaemon), Mobile tab (ADB checks, MobileAgents install, ADB over Wi-Fi, report collection) and Doctor tab (checks and repairs). Settings → Board pairing security switches strict mode.
- ARP-2040 Studio: native ModelMistress Models screen with an authenticated catalog, plan-gated load, confirmed unload, and bounded local text inference (host-side only, not on-device inference).
- Studio: catalog age and elapsed refresh time on the Models screen.
- Firmware 0.2.0: v1 device command channel on the USB JSONL stream (`resp`/`event` records, `capabilities.commands`). It has read-only `ping`/`info`/`status`; USB pairing via X25519 confirmed by holding the board face down; challenge+MAC-authenticated `set_stream` and `unpair`; and a physical-gesture `reset_pairings`. Pairings are RAM-only and radios stay off. See `arp-2040/docs/docs/command-protocol.md` and ADRs 0001/0002.
- Hardware validation of firmware 0.2.0 on a real Nano RP2040 Connect: `arp-2040/tests/hardware/validate_command_channel.py` (27 of 27 no-gesture checks passed; `--pair` runs the face-down pairing phase).
- Host tests and simulator for the command channel: a portable C++ core compiled with g++, a Python reference/simulator, and shared cross-language vectors.
- Studio: Devices-tab command panel (ping/info/status, pairing with comparison code, confirmed stream changes, unpair, forget, reset) backed by the native `device_*` commands.
- Studio MCP server: read-only `device_query` tool (ping/info/status on a detected Nano RP2040 Connect).
- Studio: ComputeFabric job submit and cancel. Jobs are typed single-task built-in `echo`/`sleep` jobs only (no `exec`/`wasm`), with bounded arguments. Each action is prepared natively and runs only after an explicit, single-use confirmation that expires after 2 minutes. Validated against the local `cfd` daemon (submit, then cancel of a running job).
- Studio: TransferDaemon panel (Integrations) using the daemon's local control hub. It shows identity, contacts and transfers; supports contact pairing by public key with safety numbers, `tdov2:` overlay invites (create and accept), contact removal, and file send and cancel. Every change needs a single-use confirmation, and the hub token stays native. Gaps are recorded in `docs/TRANSFERD_INTEGRATION.md`.

### Changed
- The wearable's Android host is now the Wearables app, not MobileAgents (ADR 0003). Studio's Mobile tab, `tools/kindle-otg-check.ps1` and the Kindle OTG docs target `com.luci.wearables`; the MobileAgents instrumentation gate stays in Studio's CLI tab without wearable wording.
- The TransferDaemon_Daemon scheduled task on this machine now runs the newer build in %LOCALAPPDATA%\transferdaemon\bin (control hub on :50060). The previous executable at Z:\Projects\TransferDaemon\bin\transferd.exe was not deleted. Task XML backups: %APPDATA%\com.luci.arp2040.studio\services\task-backups and C:\Users\limpi\wai-shots\transferdaemon-task\TransferDaemon_Daemon.before.xml.
- Studio starts and stops highest-privilege scheduled tasks (TransferDaemon) without elevation when Task Scheduler allows it, and asks for administrator approval only when Windows refuses.
- `tests/hardware/validate_command_channel.py` covers firmware 0.2.0 only and refuses other versions; use Studio's Validation tab for 0.3.0.
- CI: explicit command-protocol host test step (g++). `actions/checkout@v5`, `actions/setup-python@v6` and `actions/setup-node@v5` replace the deprecated Node 20 majors.
- Firmware: replaced the minimal boot sketch with the read-only `arp2040-jsonl` v1 USB telemetry stream (hardware-verified on COM20); unimplemented audio/MLC/BLE paths now return NOT_READY instead of faking success; BLE advertising is disabled until pairing exists; wire header size corrected to 13 bytes.
- Dashboard: binds to 127.0.0.1 by default, removed wildcard CORS, allows only loopback Host headers, and rejects cross-origin state-changing HTTP and WebSocket requests.
- Build files and docs use the `nanorp2040connect` PlatformIO environment.
- CI: added Windows toolkit tests, Studio build and Rust tests, and a firmware compile job; the workflow token is read-only; dashboard dependencies come from `arduino-dashboard/requirements.txt` (with `opentelemetry-api<1.46` for a FastAPI incompatibility); removed the root Dependabot pip entry; untracked committed `.pyc` files.

### Fixed
- Firmware: removed the `arduino-pico` repository from `lib_deps`. A clean install resolved it to an incompatible Keyboard library and broke the CI firmware build.
- Dashboard tests no longer rewrite the committed TinyML model binaries; `ARP2040_MODELS_DIR` redirects artifacts to a temporary folder.
- MCP toolkit: default PlatformIO environment detection and UTF-8 output for generated files.
- Studio: ModelMistress metadata requests (catalog, protocol status, plan, unload) are now bounded at 20 s instead of inheriting the 120 s inference timeout, and a timeout gives a clear message. Load and inference are bounded at 300 s for slower hosts.
- Studio: inference duration and tokens/s are read from the hub's llama.cpp `timings` fields, so they now display.
- Studio: corrected the Models sidebar text, which still said loading and inference were not exposed. Stale overlapping catalog responses are ignored, the last good catalog is kept on error, and the catalog is resynchronized after a failed action.

## [0.1.0] - 2026-08-12

### Added
- Initial repository structure with three integrated subprojects:
  - `arp-2040` — RP2040 firmware, host tools, emulators, model compilers, and tests
  - `arduino-mcp-toolkit` — MCP server exposing 35 tools and 14 resources for Arduino control
  - `arduino-dashboard` — FastAPI + WebSocket dashboard with serial/BLE/Wi-Fi transports
- Top-level `README.md` describing repo layout, hardware target, and getting-started pointers
- `LICENSE` — GNU General Public License v3.0
- `CONTRIBUTING.md` and `SECURITY.md`
- `CHANGELOG.md`
- `.gitignore` with patterns for Python, PlatformIO, caches, and model binaries
- `.gitattributes` for LF normalization and binary safety for model artifacts
- GitHub Actions CI workflow (`.github/workflows/ci.yml`) covering:
  - `arduino-dashboard` tests
  - `arduino-mcp-toolkit` tests
  - `arp-2040` unit tests
  - `arp-2040` integration tests
- Issue templates: bug report and feature request
- Pull request template
- Dependabot configuration for Python dependencies
- `v0.1.0` GitHub release with auto-generated notes

### Changed
- Repository topics: `arduino`, `freertos`, `mcp`, `tinyml`, `wearable`, `wearable-ai`
- Enabled GitHub Issues and Discussions
- Phase 1 firmware scaffolding:
  - Added `HALFactory.h` for HAL construction
  - Added `RP2040Sensor.h` for LSM6DSOX IMU + MP34DT06J microphone
  - Filled `RP2040Sensor.cpp` with I2C register-level IMU read/write, self-test, MLC stubs
  - Fixed PlatformIO include path for `common/common_types.h`

### Fixed
- Dashboard tests no longer rewrite the committed TinyML model binaries; `ARP2040_MODELS_DIR` redirects artifacts to a temporary folder.
- Removed committed caches, build artifacts, `.bak` files, `.egg-info`, `.pio`, and `.pytest_cache` from history
- Resolved spurious binary diffs on model artifacts caused by line-ending normalization
- Fixed LSP diagnostics for `common_types.h` include resolution in HAL headers

### Verified
- Local pytest is green across all subprojects:
  - `arduino-mcp-toolkit`: 27 passed
  - `arduino-dashboard`: 15 passed
  - `arp-2040` unit + integration: 20 passed
- `main` branch protection enabled:
  - Require CI status checks before merge
  - Require 1 approving review before merge
