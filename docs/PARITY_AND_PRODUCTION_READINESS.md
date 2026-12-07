# Parity audit and production-readiness plan

Written 2026-12-04, after the command channel, ComputeFabric jobs and TransferDaemon slices. Updated 2026-12-06: the Android column is now the dedicated **Wearables** app (`wearables-android/`, [ADR 0003](adr/0003-wearables-android-app.md)); MobileAgents is a router it can use, not the wearable host. This document records the current state; it does not claim anything beyond it.

## 1. Feature parity across surfaces

Key: ✅ implemented and tested · 🟡 partial · ❌ not implemented · — not applicable

| Capability | Studio desktop (Tauri) | Studio browser preview | Wearables app (Android/Kindle) | Studio MCP server (Rust) | arduino-mcp-toolkit (Python) | arduino-dashboard |
|---|---|---|---|---|---|---|
| USB JSONL telemetry (read) | ✅ (hardware-verified on COM20) | ❌ UI only | 🟡 decoder and CDC setup unit-tested; installed on the Kindle; OTG not hardware-verified | ❌ | 🟡 serial tools, not JSONL-aware | 🟡 not re-audited this pass |
| Command channel v1: read (`ping`/`info`/`status`) | ✅ host-tested | ❌ | ✅ JVM-tested against a firmware model; OTG not hardware-verified | ✅ `device_query` (read-only) | ❌ | ❌ |
| Command channel v1: pairing and authenticated commands | ✅ host-tested | ❌ | 🟡 X25519/BLAKE2b pairing matches the shared vectors; Keystore-sealed keys; not yet run on the board | ❌ by design (no keys in MCP) | ❌ | ❌ |
| Firmware build | ✅ (`compile_firmware`) | ❌ | — | ✅ `firmware_build` | ✅ | — |
| ModelMistress models (plan/load/infer) | ✅ | ❌ | 🟡 router: pairs with the ModelMistress router app, asks over loopback chat completions (no plan/load) | ❌ | ❌ | ❌ |
| ComputeFabric status | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| ComputeFabric submit/cancel | ✅ confirmed, echo/sleep only; validated against the local `cfd` | ❌ | ❌ | ❌ | ❌ | ❌ |
| Transferd status bridge | ✅ (needs the uncommitted Transferd bridge) | ❌ | ❌ | ❌ | ❌ | ❌ |
| TransferDaemon contacts/invites/transfers | 🟡 implemented with mock-hub tests; no live daemon run yet | ❌ | ❌ | ❌ | ❌ | ❌ |
| BLE / Wi-Fi device transport | ❌ off by design (ADR 0002) | ❌ | ❌ | ❌ | ❌ | ❌ |

Parity gaps worth closing first, in order of value:

1. **Wearables app on real OTG:** the command channel and pairing are implemented and vector-tested in `wearables-android/`; run them on the board through the Kindle's OTG adapter (`docs/KINDLE_OTG_TEST.md`). MobileAgents gets no device code; it acts as a router through its generic `ma-gateway/1` Agent Gateway (MA branch `feat/agent-gateway`, verified on the Kindle 2026-12-06; `docs/proposals/mobileagents-agent-gateway.md`). ModelMistress is installed and paired on the Kindle (locally rebuilt ARMv8.0 engine).
2. **Live TransferDaemon validation:** see `docs/TRANSFERD_INTEGRATION.md`.
3. **Browser preview:** remains UI-only by design. Every integration depends on native secrets and serial access.

## 2. Production readiness

### End-of-life board risk (high)

Arduino's documentation marks the **Nano RP2040 Connect as End of Life** (https://docs.arduino.cc/hardware/nano-rp2040-connect), and SparkFun has retired it from its catalog. Treat the current board as a **prototype target only**.

Mitigations already in place:

- The command protocol core (`CommandProtocol.cpp`) is portable C++17 with an injected platform (time, RNG, output). It is host-tested with g++ and depends only on Monocypher and ArduinoJson.
- Telemetry and commands are specified as wire contracts (`protocol-spec.md`, `command-protocol.md`, and the shared vectors), not as board-specific code.

Decision needed from the owner: choose a production target. Candidates to evaluate (check current lifecycle status with each vendor before committing):

| Candidate | Why | Cost to port |
|---|---|---|
| Raspberry Pi Pico 2 W (RP2350) + LSM6DSOX breakout | Same vendor family, secure boot/OTP, radio, cheap and in production | Low for the core; new IMU wiring and radio stack (CYW43439) |
| Arduino Nano ESP32 (ESP32-S3) + IMU | Same Nano footprint and Arduino toolchain, Wi-Fi and BLE in one chip | Medium; new RNG/flash HAL |
| Seeed XIAO nRF52840 Sense | Onboard IMU and mic, BLE LE Secure Connections, very small | Medium; BLE only, no Wi-Fi |

The board's ATECC608A secure element could hold device keys on the current board, but its presence must be confirmed on the exact BOM before relying on it (see `protocol-spec.md`).

### Readiness checklist

| Area | State | Next step |
|---|---|---|
| CI | ✅ green, with firmware compile, host C++ tests, Python, and the Studio build and tests. Actions moved to Node 24 majors | Android gate added for the Wearables app (`android-wearables`). Add a Rust `clippy`/`fmt --check` gate for new modules, and a release build |
| Device authentication | ✅ USB pairing, MAC-authenticated commands, gesture-gated reset (host-tested; hardware-validated except the physical gesture) | 0.2.0 is flashed and 27/27 no-gesture checks passed on hardware; **finish the face-down pairing validation** (user step), then persist pairings in a reserved flash sector |
| Studio key storage | 🟡 plaintext JSON in app data | Wrap with DPAPI (Windows), Keychain (macOS) or libsecret |
| Firmware updates | ❌ manual `picotool` only | Signed images (Ed25519 via Monocypher) and an A/B or ROM-bootloader recovery path, after the board decision |
| Radios | ❌ off by design | AEAD framing over BLE GATT/TCP (ADR 0002), after flash persistence |
| Soak and recovery | 🟡 15 s capture verified | A 1 h soak at 20 and 50 Hz measuring sequence gaps, heap and USB unplug/replug. Measure the command channel's latency impact |
| On-device model | ❌ | Measure flash, SRAM and latency for a real TFLM model on the chosen target |
| Kindle OTG | 🟡 prepared | User runs `docs/KINDLE_OTG_TEST.md` |

### Implemented in this pass (clear wins only)

- Removed the bogus `arduino-pico` entry from `platformio.ini` `lib_deps`. A clean CI install was resolving it to an incompatible Keyboard library and breaking the firmware build.
- Explicit CI step for the command-protocol host tests (g++).
- CI actions upgraded from the deprecated Node 20 majors (`checkout@v5`, `setup-python@v6`, `setup-node@v5`).
- Dashboard tests no longer rewrite the committed model binaries.
