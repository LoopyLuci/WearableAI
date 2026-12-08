# WearableAI Implementation Handoff

**Last updated:** 2026-12-06, about 9:10 PM ET (America/New_York)

## Status

The requested backlog (items 0-7) was worked through in order, in small slices. Each slice was tested, committed, and pushed to `origin/main` with a normal push. Flashing and hardware validation are now done from Studio (see "GUI-only slice"). The Kindle is now prepared (see "Kindle OTG prep run"); what remains is moving the board onto the Kindle's OTG adapter, and choosing a production board. `docs/PROJECT_AUDIT_AND_ROADMAP.md` remains the acceptance register, and `docs/PARITY_AND_PRODUCTION_READINESS.md` holds the current parity matrix and readiness plan.

## Calibration (2026-12-06, about 8:00-9:10 PM ET)

The owner asked for calibration tools for speed, height, angle and acceleration in both GUIs. Guide: [CALIBRATION.md](CALIBRATION.md); decision: [ADR 0004](adr/0004-calibration-storage.md) (stored and applied on the board).

- **Sensors:** the board has only the LSM6DSOX accelerometer (±4 g) and gyroscope (±2000 °/s), plus an unused microphone. No barometer, magnetometer or GPS, so elevation and heading are shown as not measurable, and speed is an estimate (steps × stride). ZUPT isn't offered (it needs foot mounting).
- **Firmware 0.4.0:** new ops `cal_get`, `cal_set`, `cal_reset`; settings record v2 (v1 still loads); the board applies accel offset/scale, gyro bias, mounting rotation and a low-pass, and stores the angle zero, height, stride, speed correction and boot stream rate. `capabilities` adds `cal_rev` and `calibrated`.
- **Studio:** Calibration tab with five wizards (gyro bias, six-position accelerometer with auto-capture, mounting, angle zero, stride/height/speed), live readouts, rate and filter settings, manual editing, and profiles (save, load, export, import, delete). Host copy in `%APPDATA%\com.luci.arp2040.studio\calibration`.
- **Wearables:** a Calibrate screen with the same wizards and profiles (SAF export and import), sharing the board's calibration.
- **Verified on the board through Studio's GUI only (CDP harness):** flashed 0.4.0 from the Firmware tab (automatic backup first); gyro bias wizard (rotation at rest went from about 0.5 °/s to under 0.1 °/s), angle zero, height, 5 Hz filter, profile save, reset and profile load; Validation 54 of 54 on 0.4.0 (`arp-2040/tests/hardware/results/2026-12-06-studio-validation-0.4.0.json`); calibration survived a reflash and restart. The six-position and walk wizards need the board moved by hand, so only their first capture was exercised. Wearables built, 51 JVM tests passed (after rebasing onto main), installed on the Kindle and the Calibrate screen rendered (no board on the Kindle, so no live data there).

## Wio Terminal port (2026-12-07)

Research, plan, firmware and app integration for a second hardware target: the Seeed Wio Terminal (ATSAMD51P19 + RTL8720DN, attached on COM21 during bring-up). Full research/plan: `docs/WIO_TERMINAL_PORT.md`.

- **Firmware** (`arp-2040/firmware-wio/`): protocol-identical port reusing the portable core (CommandProtocol + Calibration + Monocypher, synced flat into the sketch by `scripts/sync-shared-core.ps1`), plus a new platform layer in `wio_terminal.ino`: minimal LIS3DHTR I2C driver (Wire1 @ 0x18, 100 Hz, ±2 g, gyro zeros), raw SAMD51 NVM last-page settings store (the core-bundled FlashStorage 0.5.0 is SAMD21-only and does not compile — discovered at first build), ADC-noise entropy with the same fail-closed health check, and an LCD status display. `CommandProtocol.cpp` gained an `ARP_FIRMWARE_VERSION` override (Nano builds unchanged at 0.4.0; Wio stamps 0.1.0). Compile-verified with arduino-cli + Seeeduino:samd 1.8.6: 103,088 bytes (20% of flash). Host C++ protocol tests still pass after the guard edit.
- **Flash pending physical replug:** the first upload attempt's bootloader touch left the board non-enumerating on USB (no COM port, no VID_2886 PnP device). Replug/repower the board (or double-slide the power switch into bootloader), then `./scripts/build.ps1 -Flash` from `arp-2040/firmware-wio/` and `python arp-2040/tests/hardware/validate_wio.py --port COMxx` (new validator: telemetry + resting-|a| sanity, read-only ops, malformed input, host-confirm pairing, set_stream, calibration round-trip, unpair).
- **Apps:** Wearables USB filter + KnownDevices label the Wio (2886:802D); Studio `board.rs` and the Studio MCP server treat it as a runtime device; toolkit hardware table extended. Android unit tests green (`BUILD SUCCESSFUL`), Studio MCP server tests 5 passed, Studio `cargo check` clean. BLE/WiFi transports are phase 2 in the port plan (RTL8720 rpc libraries + wireless-core firmware update).

## Wearables Android app (2026-12-06, evening ET)

The owner's direction: the wearable needs its **own** Android app, "Wearables", that can use MobileAgents and ModelMistress as routers. MobileAgents must not carry wearable code. Decision record: [ADR 0003](adr/0003-wearables-android-app.md); design: [WEARABLES_ANDROID_DESIGN.md](WEARABLES_ANDROID_DESIGN.md).

- **App:** `wearables-android/` (Gradle 8.13, AGP 8.13.2, Kotlin 2.2.21, Compose), package `com.luci.wearables` 0.1.0, minSdk 26, targetSdk 35. USB-host CDC (921600 8N1, DTR/RTS raised), strict JSONL, command channel v1 with pairing (BouncyCastle X25519 + BLAKE2b; shared vectors pass), Keystore AES-GCM sealed keys, foreground `connectedDevice` session service, five screens (Device, Live, Board, Assist, Settings), Lite/Balanced/Smooth performance profiles (auto by RAM), CSV share through a FileProvider.
- **Routers:** ModelMistress via its exported `PairActivity` (`com.modelmistress.router.action.PAIR`, owner taps Allow, returns loopback base URL + key) and `POST /v1/chat/completions`; MobileAgents via its generic, owner-approved Agent Gateway `ma-gateway/1` (MobileAgents ADR-014, branch `feat/agent-gateway`, [summary](proposals/mobileagents-agent-gateway.md)); an on-device summary as the last fallback. Only derived motion summaries leave the app unless the owner turns on raw-sample sharing.
- **Verified:** `:app:testDebugUnitTest` (36 tests), `:app:lintDebug` (abortOnError) and `:app:assembleDebug` on the PC; installed on the Kindle with `adb install -r` (`Success`, nothing uninstalled), `am start -W` `Status: ok`, process alive, empty crash buffer, about 105 MB PSS. Assist answered through the on-device fallback. CI job `android-wearables`.
- **Not verified:** live board telemetry and pairing over OTG (the board and the Kindle are both on the PC).
- **Studio:** the Mobile tab now builds (`kindle_build_wearables`), installs and opens Wearables, and its report reads Wearables logs. The MobileAgents instrumentation gate stays in the CLI tab.
- **PATH fix (done, about 7:58 PM ET):** the stray quote in `C:\Program Files\PowerShell\7"` was in the **machine** PATH (not the user PATH). Only that entry was changed (elevated, UAC); both originals are backed up in `C:\Users\limpi\wai-shots\path-backup.txt`. A Gradle test run now passes with the plain PATH. Apps started before the fix keep the old PATH until restarted. Studio's cleaned-PATH workaround is harmless and stays.
- **MobileAgents leftovers:** `X:\Projects\MobileAgents` still has uncommitted Wearable files (WearableScreen.kt, WearableProtocol.kt, JsonlWearableDecoderTest.kt) and the `usb.host` manifest line from the superseded approach. They were not touched; removing them waits on the owner's approval.

## Routers on the Kindle (2026-12-06, 8:00-8:30 PM ET)

- **ModelMistress router** (`com.modelmistress.router`) is installed on the Kindle. The stock debug build's llama engine is compiled for `armv8.2-a+dotprod` and crashes with SIGILL on the MT8183 (ARMv8.0). The engine alone was rebuilt for `armv8-a` in a scratch folder (`X:\Dev\mm-kindle-build`, nothing in `X:\Projects\ModelMistress` was edited), repacked and signed with the same debug key, so updates and the signer pin still match. Model: Qwen2.5-0.5B-Instruct Q4_K_M, copied into the app's `files/models` with `run-as`. The router server is started from its own screen.
- **Paired:** Wearables -> **Pair with ModelMistress Router** -> Allow. Assist answered through ModelMistress (`ModelMistress · qwen2.5-0.5b-instruct-q4_k_m · 9765 ms · 8:11:13 PM`), no fallback.
- **MobileAgents Agent Gateway:** MobileAgents branch `feat/agent-gateway` (commit `f11d814`, ADR-014) adds a generic `ma-gateway/1` service any app can use after the user allows it; it has no wearable code. Installed on the Kindle over the earlier MobileAgents build (`install -r`, data kept). Wearables -> **Allow in MobileAgents** -> MobileAgents' approval screen -> Allow -> MobileAgents "Ready". With MobileAgents moved first, Assist answered `MobileAgents · demo · 76 ms · 8:26:20 PM` (MobileAgents has no model selected, so it answers in demo mode). Router order was restored afterwards (ModelMistress first). MobileAgents' **Connected apps** screen lists Wearables with a Remove button.
- **MobileAgents CI:** MobileAgents has no hosted CI; its local pipeline `python scripts\verify.py --scope full` passed (environment, source validation, Python, AMTP, Gradle unit tests, assemble, lint). `feat/agent-gateway` is pushed but not merged.
- **Upstream ModelMistress follow-up:** an ARMv8.0 engine baseline (or runtime CPU dispatch), see `proposals/modelmistress-router-additions.md` item 5. Until then the Kindle runs the locally repacked router.

## Kindle OTG prep run (2026-12-06, about 6:30-6:38 PM ET)

Driven entirely through Studio's Mobile tab (CDP harness), then Studio was restarted normally.

- **Device:** Kindle Fire **KFTRWI** (product `trona`), serial `G8S1KT06151202JN`, **Android 9 (API 28)**, Fire OS build `PS7329.3851N`. Already ADB-authorized (state `device`), so no wait for Allow was needed. USB host (OTG) supported, port dual-role (`supported_modes=dual`, currently `ufp`/device), Wi-Fi `192.168.69.248`.
- **Preflight (Studio panel and `kindle-otg-check.ps1 -Phase preflight`):** `ready : True`.
- **MobileAgents:** was not installed. Installed `X:\Projects\MobileAgents\.build\ci\app\outputs\apk\debug\app-debug.apk` (342 MB, built 2026-12-04 11:30 AM ET, the only local build that contains the Wearable screen and the `usb.host` feature) with `adb install -r` through **Install MobileAgents...**. Result: `Success`, package `com.mobileagents` version `0.1.0`. Nothing was uninstalled, no data wiped, and no device setting changed. The two older 15-17 MB builds (Nov 15) lack the Wearable screen and were not used.
- **Collect report (baseline, before OTG):** worked through the GUI: "no Arduino in the USB history", 0 matching MobileAgents log lines, saved to `%APPDATA%\com.luci.arp2040.studio\kindle-reports\kindle-otg-1796600191475.json`.
- **Not done on purpose:** "Switch ADB to Wi-Fi" (`adb tcpip 5555`). It changes a device setting and opens ADB on the network, and the test does not need it: the report is collected over USB after the cable moves back.
- **GUI fix:** the Install card said "No MobileAgents debug APK was found" for a moment while it was still searching; it now says "Looking for a local MobileAgents build..." first. The OTG steps now say the Wi-Fi switch is optional and when ADB drops. Verified in the GUI (the false message is never shown). The frontend has no unit-test runner, so this was proven through the GUI harness.
- **Physical steps left:** see `docs/KINDLE_OTG_TEST.md` ("Run record"). Studio is running normally (no debug port).

## TransferDaemon task switch (2026-12-06, about 6:16 PM ET)

The user approved pointing the `TransferDaemon_Daemon` scheduled task at the newer build in `%LOCALAPPDATA%\transferdaemon\bin\transferd.exe`.

- **Backup (before the change):** `C:\Users\limpi\wai-shots\transferdaemon-task\TransferDaemon_Daemon.before.xml`, and Studio's copy at `%APPDATA%\com.luci.arp2040.studio\services\task-backups\TransferDaemon_Daemon.1796598993324.xml`. Both record the previous action: `Z:\Projects\TransferDaemon\bin\transferd.exe` with that working directory.
- **Compatibility:** the newer binary (SHA-256 `B14CEDFC…194B06E`, 10,469,376 bytes, 21 Oct 2026) contains the control hub and uses the existing `%LOCALAPPDATA%\transferdaemon` data directory. The previous binary (SHA-256 `F4D7F418…828944`, 3,764,224 bytes, 16 May 2026) was left in place and its hash is unchanged. `user_data.enc` was not written (still 12,402 bytes, 9 Nov 2026).
- **How:** Studio → Services → TransferDaemon → **Use newer build**, confirmed in the dialog, then the Windows UAC prompt (approved). The job's result file was not captured, so the UI first said the switch failed; the task had already been updated and both :50051 and :50060 were listening. That reporting hole is fixed (the job now also treats "task already on the target and the hub is listening" as success).
- **After:** TransferDaemon is `running` (both ports). Integrations → TransferDaemon connected (identity, 1 contact "Server", existing transfers listed; no files were sent, and the real contact was not removed). Doctor: **11 ok**, the previous TransferDaemon warning is gone.
- **Revert:** Services → TransferDaemon → **Revert to previous** (UAC again), or `Register-ScheduledTask -TaskName TransferDaemon_Daemon -Xml (Get-Content -Raw <backup.xml>) -Force` then start the task. Do not delete the new binary when reverting.
- **Note:** inspecting the new binary with `--help` actually starts it (there is no help flag). A brief launch while the old daemon still held :50051 rewrote `control.json`, `daemon_token` and `user_data.phrase` (298 → 300 bytes) at 6:10 PM ET; `user_data.enc` was untouched and the old process kept running until the approved switch replaced it.

## GUI-only slice (2026-12-06)

Goal: everything is done from Studio, with nothing manual except plugging in hardware. Firmware 0.3.0 and the Studio panels were written on 2026-12-04 (left uncommitted) and finished, proven on the board through the GUI, and committed on 2026-12-06: `dfb1e62` (firmware 0.3.0) and `2d2900b` (Studio panels) and `7091de5` (docs). CI for `7091de5` is green on all 7 jobs: https://github.com/LoopyLuci/WearableAI/actions/runs/47713162379.

Every flow below was driven in the release build through a temporary loopback WebView2 debugging session (CDP), then Studio was restarted normally.

| Flow | Result on the real board (COM20) |
|---|---|
| Firmware → Back up now | 1 MB program-region backup saved (picotool cannot size the mbed image, so Studio saves the first 1 MB) |
| Firmware → Restore (0.2.0 backup) | Backup taken, written and verified, board came back running 0.2.0 |
| Firmware → Flash bundled 0.3.0 | Backup, write, verify, board came back on 0.3.0 |
| Automatic restore | A test image reporting `0.3.0-restoretest` was flashed as "0.3.0": Studio detected the mismatch and restored the backup automatically; the board came back on 0.3.0. The test image is not kept. |
| Validation tab, all options | **57 of 57 passed** (`arp-2040/tests/hardware/results/2026-12-06-studio-validation-0.3.0.json`). The first run found a test bug (the load check required more than 40 samples in about 1 s); it now loads the link for 2 s and checks the rate. |
| Devices → Pair this board | Paired with Studio confirmation only (no gesture); 10 Hz applied and seen (100 ms cadence), back to 20 Hz; Unpair; Reset all board pairings (identity rotated) |
| Settings → Board pairing security | Strict mode turned on and saved on the board; Firmware → Clear device settings returned it to Studio confirmation without the gesture |
| Services | ComputeFabric node stopped and started (port 7878 closed, then listening; peers relinked). TransferDaemon stopped and started **without a UAC prompt** after the fix in this slice |
| Integrations | ComputeFabric overview: node `shivati`, 4 peers linked |
| Kindle | Panel loads (no device at that time); later proven with the Kindle attached, see "Kindle OTG prep run" |
| Doctor → Check | 10 ok, 1 warning (TransferDaemon is an older build without the control hub) |

Tests: Studio `cargo test` 71 passed, `npm run build` ok; `arp-2040` unit tests 24 passed and the host C++ tests pass; firmware builds and its image matches the bundled one (SHA-256 `7E1C9C85...45DD84E`).

## Outcome by item

| # | Item | Outcome |
|---|---|---|
| 0a | Branch protection | Classic protection on `main`: 4 required contexts (test-dashboard, test-mcp-toolkit, test-arp2040-unit, test-arp2040-integration), strict, 1 approving review, admins not enforced. All 4 jobs still exist, so **nothing was changed**. Making build-studio, build-firmware or test-mcp-toolkit-windows required is the owner's choice. |
| 0b | Model binaries rewritten | **Fixed** (`f275453`). The dashboard TinyML tests wrote to `arp-2040/models`. `ARP2040_MODELS_DIR` plus `arduino-dashboard/tests/conftest.py` now redirect them to a temp dir, and a regression test guards this. The committed binaries were restored. |
| 1 | Device command channel | **Implemented and validated end to end on the board through Studio (firmware 0.3.0, 57 of 57; see "GUI-only slice").** Spec: `arp-2040/docs/docs/command-protocol.md`. Decisions: ADR `docs/adr/0001`. Firmware 0.3.0, Studio Devices panel, MCP `device_query` (read-only), Python simulator, and shared vectors checked in C++, Python and Rust. |
| 2 | ComputeFabric | **Implemented.** Typed echo/sleep single-task submit, plus cancel. Both prepare natively and need a single-use, 2-minute confirmation. Validated against the local `cfd` on `127.0.0.1:7878` (submit, then cancel of a running job `job-a242d011839bd6e9ab0c1c1cab`). |
| 3 | Transferd | **Implemented against TransferDaemon's control hub, with mock-hub tests.** Contacts and safety numbers, `tdov2:` invites, removal, and send/cancel. Not run live: the daemon was not running (stale `control.json`). Transferd's GUI-node control remains a documented gap. See `docs/TRANSFERD_INTEGRATION.md`. |
| 4 | Secure pairing defaults | ADR `docs/adr/0002` sets **user-changeable defaults**: per-device X25519 keys, Studio confirmation over USB plus a verified 6-digit code (strict mode adds the face-down hold; revised for 0.3.0), up to 4 RAM-only pairings, unpair, Studio-confirmed reset that rotates identity, and **radios off**. |
| 5 | Kindle OTG | Kindle on ADB (KFTRWI, API 28, USB host = true, dual-role port). The Wearables app is installed and opens (2026-12-06; MobileAgents is no longer the test app) and preflight is ready; the board is not yet on OTG. **Prepared** `docs/KINDLE_OTG_TEST.md` and `arp-2040-studio/tools/kindle-otg-check.ps1` (read-only preflight/collect). |
| 6-7 | Parity and production | `docs/PARITY_AND_PRODUCTION_READINESS.md`. Clear wins shipped: a firmware `lib_deps` fix (clean CI builds were broken by a bogus arduino-pico entry), an explicit host C++ test step in CI, and CI actions on Node 24 majors. The EOL board decision is open. |

## Hardware validation (2026-12-04, about 5:45 PM ET)

The user approved flashing. Firmware 0.2.0 was built from the committed `main` (`4e51cbd`, clean tree) and flashed to the Nano RP2040 Connect on COM20.

**Backup:**
- `firmware-before-commands.bin` (117,840 bytes, SHA-256 `9E517A6A...C917BA7`) is valid: after a 1200-bps touch put the board in the ROM bootloader, a `picotool save` of the flash matched the file **byte for byte**.
- A full 16 MB flash image was also saved: `C:\Users\limpi\wai-shots\flash-full-before-0.2.0.bin` (SHA-256 `BAFFD763...E959EA`).
- The flash holds leftover data from an older, larger image after the backup region, up to `0x2E000`. It is not part of the running image and is harmless.
- The exact restore commands are in `arp-2040/docs/docs/command-protocol.md` under "Restore the previous firmware".

**Flash:** `picotool load -v -x firmware.bin -t bin -o 0x10000000` (the method `pio run -t upload` uses). Verify passed, the board rebooted onto COM20 as 2341:005E, and no restore was needed. Before flashing, the old firmware was confirmed streaming (no `commands` field).

**Results** from `arp-2040/tests/hardware/validate_command_channel.py --port COM20`: **27 of 27 passed**, no physical action needed. The report is in `arp-2040/tests/hardware/results/`.

| Check | Result |
|---|---|
| Telemetry | 20.0 Hz, 0 sequence gaps over 5 s. `capabilities` keeps the v1 fields plus `commands:1`. |
| Read-only | `ping`, `info` (firmware 0.2.0, rng ok, radios disabled, RAM-only pairings, 0 paired), `status` and `challenge` all work. |
| NOT_READY / rejections without a pairing | `set_stream` and `unpair` from an unpaired host give `not_paired` (-1). `set_stream` with no auth fields gives `unauthorized` (-9). `pair_confirm` with nothing pending gives -4. `pair_confirm` with a valid MAC but no gesture gives `confirm_required` (-1). A second `pair_begin` gives `busy` (-6). A wrong key gives `unauthorized` and abandons the pairing. The stream is unchanged by all rejections. |
| Malformed input | `bad_version` (-12), `unknown_op` (not echoed), `bad_frame`, `bad_args`, and `line_too_long` for a 600-byte line, after which the next command works. |
| Crypto on the real board | `pair_begin` returns the device key from `info`. Its 6-digit code equals the host-side X25519/BLAKE2b result (201335 = 201335). |
| Multiplexing | 40 interleaved commands: 0 telemetry gaps, 0 unparseable lines. Device identity unchanged, 0 pairings. |
| Not tested (needs a person) | Pairing confirmation by the face-down gesture. Then, over a real pairing: `set_stream` rate and on/off effects, challenge replay rejection, `unpair`, and the `reset_pairings` 5 s hold. |

**What the user must do physically:** close anything holding COM20, then run `python tests/hardware/validate_command_channel.py --port COM20 --pair` (add `--reset` to also test the 5 s reset) from `arp-2040`. When the script prints the code, hold the board flat and face down for about 2 s (and 6 s for reset). Or use Studio: Devices, open COM20, **Pair this device**, **Finish pairing**.

**Studio rebuilt** with `cargo tauri build --no-bundle` (release, frontend embedded; `cargo test` and `npm run build` were already green) and restarted normally: `src-tauri\target\release\app.exe`, no debug port, no Vite server (the old debug app and dev server were stopped). Checked in that build through a temporary loopback WebView2 session:
- The Devices tab lists COM20 (2341:005e) and connects. Capabilities show `commands:1`, and Ping, Device info and Device status work against the board. Apply is disabled while unpaired.
- ComputeFabric loads (node `shivati`, 3 peers linked). The job-action dialog opens and Discard closes it without sending anything. The API catalog loads (122 operations).
- TransferDaemon reports "not running" (expected). The Transferd status panel waits for its Settings toggle.
- The Studio window is not connected to COM20 now, so the port is free.

## Tests at handoff

- `arp-2040`: pytest unit and integration **29 passed**. The host C++ command tests passed (`python tests/host/run_host_tests.py`).
- Firmware `pio run -e nanorp2040connect`: success, including a clean libdeps install.
- Studio `cargo test` (src-tauri): **50 passed**. `npm run build`: passed. `tools/mcp-server` `cargo test`: 4 + 5 passed.
- Dashboard: 19 passed (at `f275453`).
- CI: see "Commits, push and CI".

## Commits, push and CI

This session's commits, all pushed:
- `f275453`: dashboard model-artifact fix.
- `74f44c3`: firmware command channel.
- `7363932`: Studio device panel.
- `1ee5783`: MCP `device_query`.
- `08646d0`: protocol docs and ADRs.
- `a310df0`: ComputeFabric submit/cancel.
- `790e718`: firmware `lib_deps` fix.
- `82fe7e3`: TransferDaemon.
- `e6dd95c`: Kindle OTG prep.
- `09e50c1`: CI actions bump.
- This handoff.

The CI run for `08646d0` failed only in build-firmware: a clean install of the arduino-pico `lib_dep` resolved to its Keyboard library. `790e718` fixed it, and its run is green on all 7 jobs: https://github.com/LoopyLuci/WearableAI/actions/runs/47423089751. Check later runs with `gh run list`.

## Runtime state at handoff

- Studio (release build, normal mode, no debug port) is running and connected to the board on COM20; it reconnects automatically.
- The board runs firmware 0.3.0 at 20 Hz, Studio confirmation mode (default), no pairings (RAM only). Studio keeps one stale stored pairing from an earlier board identity; it is harmless.
- Studio's firmware backups: `%APPDATA%\com.luci.arp2040.studio\firmware\backups` (0.3.0, 0.2.0 and pre-0.2.0 images, plus the 16 MB pre-0.2.0 full flash). Job logs: `...\logs`. Validation reports: `...\validation`.
- ModelMistress hub `127.0.0.1:7871`. ComputeFabric `cfd` on `127.0.0.1:7878` and its relay are running. TransferDaemon runs `%LOCALAPPDATA%\transferdaemon\bin\transferd.exe` (gRPC :50051 and control hub :50060).
- Scratch: `C:\Users\limpi\wai-shots\`.

## Worktree caution

`X:\Projects\MobileAgents`, `X:\Projects\Transferd` (including the uncommitted Studio status bridge) and `X:\Projects\ComputeFabric` contain unrelated dirty changes. Preserve them; nothing was written there in this session. `X:\Projects\TransferDaemon` refuses git commands ("dubious ownership"). The global `safe.directory` was not changed.

## Needs the user

1. **Physical only (Kindle OTG test):** the Kindle is connected, authorized and has Wearables installed. Unplug the Kindle from the PC and the board from the PC; plug board -> USB cable -> OTG adapter -> Kindle; allow Wearables to use the Nano RP2040 Connect (2341:005E) when Android asks; watch 60 s of IMU samples with no sequence gaps; unplug/replug once; export the CSV. Then plug the Kindle (and the board) back into the PC and press **Collect report** in Studio's Mobile tab.
2. **TransferDaemon** now uses the newer build (control hub listening). A live invite/accept with a second machine, and sending a test file, are still optional. Revert is in Services → TransferDaemon → Revert to previous.
3. **Decisions:** the production board (EOL risk), the ADR 0002 defaults (now Studio confirmation by default, strict mode opt-in), whether to add the newer CI jobs as required checks, and whether to extend the Transferd GUI bridge.
4. Optional: a person can try strict mode's face-down hold once (Settings → strict mode, then pair); the thresholds have not been exercised by hand.

## Next engineering steps

- Studio key storage with DPAPI/Keychain. Then device flash persistence for pairings, after hardware validation.
- Run the Wearables command channel and pairing on the board over OTG. Merge MobileAgents `feat/agent-gateway` when the owner approves; select a model in MobileAgents so its gateway answers with a real model instead of demo mode.
- TransferDaemon pause/resume and polling. A Transferd bridge with authenticated invite and send endpoints.
- Soak test (1 h, 20/50 Hz) with the command channel active.

### Earlier slice: Models screen validation and fixes

**Root cause of the "Refreshing model catalog…" spinner:** it was not a hang. The hub's authenticated `GET /v1/models` takes about 2.3-4 s on this host (21 entries, about 19 KB), and the paused session saw it mid-request. Investigating it turned up real defects, which are now fixed:

1. Catalog requests inherited the 120 s load/inference client timeout, so a busy hub could keep the spinner up for two minutes. Metadata calls (catalog, protocol status, `model.plan`, `model.unload`) are now bounded at **20 s** with a clear timeout message. `model.load` and chat inference are bounded at **300 s**, which leaves room for slower hosts. A mock-server test covers the bounded timeout and confirms the token is not leaked.
2. Inference duration and tokens/s were never displayed, because the hub returns llama.cpp `timings` (`prompt_ms`, `predicted_ms`, `predicted_per_second`) rather than `ms` or `tokens_per_s`. These fields are now projected and covered by a test.
3. The sidebar copy said loading and inference were not exposed. It has been corrected and states that this is host-side, not on-device Arduino inference.
4. UI robustness: the screen shows the catalog's age and the elapsed refresh time, keeps the last good catalog on a refresh error, ignores stale overlapping responses, and resynchronizes the catalog after any failed action. The hub idle-unloads models, so a "loaded" state shown on screen can go stale; the backend re-checks state before every action anyway.

**In-app validation (native debug app driven through WebView2 remote debugging, 1:04-1:07 PM ET):**

| Step | Result |
|---|---|
| Open Models tab, first catalog | Loaded in 2.6 s; manual refresh 3.7 s; no alerts |
| Plan + load `Bonsai-1.7B-Q2_K` @ 2048 ctx | Passed; hub load 6.6 s; catalog shows 1 loaded |
| Inference "Reply with exactly … WAI-MODEL-READY" | Returned `WAI-MODEL-READY`; 8 tokens, 0.03 s, about 281 tokens/s |
| Confirmed unload | Passed; catalog resynced to 0 loaded |
| `tools\protocol-interoperability-smoke.ps1 -RunChat` (model loaded) | Passed: A2A card/version/auth/error, ACP initialize/session, ACP prompt (`end_turn`, 4 chunks), A2A `SendMessage` completed with text artifact |

**Build/test results:** `cargo test` (Studio, `src-tauri`): **31 passed**. `cargo test` (`tools\mcp-server`): **7 passed**. `rustfmt --check --edition 2021`: passed. `npm run build`: passed. `cargo build`: passed.

**Known performance cost:** every load, unload, or inference action re-fetches the full catalog as a safety gate, which adds about 2-4 s per action on this host and would add more on weaker hosts. The best fix is a cheap single-model state query on the ModelMistress side. Do not remove the gate.


