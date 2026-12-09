# WearableAI Project Audit and Roadmap

**Baseline audit:** 2026-12-03  
**Implementation status updated:** 2026-12-04  
**Repository head inspected:** `aadef00` (`2026-08-15`, `main`)  
**Purpose:** Record the project’s verified implementation state and a risk-first plan for turning the current collection of prototypes into a dependable, testable wearable-AI product.

## Executive assessment

WearableAI is an ambitious, multi-part prototype repository with useful early assets: hardware references, architecture documents, Python host-side tests, a working TypeScript/Vite build, an MCP toolkit, firmware, and a hardware-verified USB telemetry path. It is **not yet a complete or production-ready wearable assistant**. The Nano RP2040 Connect was flashed on the verified COM20 port; raw capture produced 303 IMU and 16 capabilities JSONL records in 15 seconds, and Studio sustained plotting with 600 retained samples, 240 plotted, and zero sequence gaps. TinyML inference, secure updates, BLE/Wi-Fi interoperability, persistent storage, and production-grade control planes remain absent or unverified.

The immediate risk is no longer the USB telemetry vertical slice; that path is hardware-verified and read-only. Remaining risks include the absence of authenticated device control/radio transports, incomplete Android OTG hardware acceptance, limited ecosystem connector workflows, a stale hosted-CI baseline, and incomplete legacy build paths. Arduino lists the Nano RP2040 Connect as End of Life, so production planning also needs an explicit lifecycle/sourcing decision or a validated replacement target. The dashboard still has no authentication if explicitly exposed beyond loopback. Adding advanced autonomy, self-modifying code, mesh learning, or language/vision features before these foundations are established would increase risk without making the core product more usable.

**Recommended product direction:** begin with a small, privacy-conscious device that acquires IMU data and performs a clearly measured on-device gesture or keyword task, while an explicitly paired host handles storage, configuration, and any compute beyond the board’s demonstrated capacity. Treat other features as gated future work, not current capabilities.

## Scope and evidence

This is a repository and implementation audit, not a penetration test, hardware certification, or claim that all source has been exhaustively line-reviewed. Evidence came from project documentation and manifests, source inspection of key firmware/dashboard/MCP/Studio paths, local test/build runs, working-tree status, and GitHub Actions history visible to `gh`.

The initial Studio session detected COM20 but received no bytes. Subsequent verified work flashed the Nano RP2040 Connect on COM20, captured valid USB JSONL sensor records, and sustained Studio plotting; this supersedes the earlier no-data observation. BLE and Wi-Fi remain unavailable by design until protected pairing and authenticated device services are implemented and device-tested. The baseline audit did not review several then-dirty files; subsequent implementation work changed them, so preserve all unrelated worktree changes:

- `.gitignore`
- `arp-2040/firmware/platformio.ini`
- `arp-2040/firmware/src/main.cpp`
- `arp-2040/models/deployed/kws_cnn_v1_deployed.armodel`
- `arp-2040/models/kws_cnn_v1.tflite`

Keep these changes separate from future baseline fixes until their ownership and intent are confirmed.

## Current state by area

| Area | Verified state | Assessment |
|---|---|---|
| Firmware boot | `firmware/src/main.cpp` initializes the LSM6DSOX and emits USB CDC `arp2040-jsonl` capabilities and 20 Hz IMU/error records. The firmware was flashed on verified COM20; a 15-second raw capture contained 303 IMU and 16 capabilities records with no malformed records. It does not initialize BLE/Wi-Fi, storage, or a model runtime. Arduino lists the Nano RP2040 Connect as End of Life. | USB telemetry is hardware-verified and read-only. Radio, storage, model runtime, authenticated control, long-duration soak acceptance, and production-target lifecycle selection remain incomplete. |
| Hardware abstraction and sensors | `RP2040Sensor::init()` configures the IMU and `readIMU()` reads/scales sensor registers. Generic `configure()`/`read()`, audio, and MLC paths return `NOT_READY`; `HALFactory::create_storage()` returns `MockStorage`. | The IMU driver and telemetry path are implemented in source; generic sensor APIs, audio/MLC, and production storage remain unsupported. |
| Models and inference | Model assets exist, but `TinyMLRuntime` and `TFLiteMicroRuntime` identify themselves as stubs/placeholders. Dashboard TinyML code includes synthetic/dummy training behavior. Studio now offers native-only, plan-gated ModelMistress loading and bounded local text inference; one host-side model generation was verified. | No verified on-device inference or reproducible wearable model-quality result. ModelMistress host inference is not RP2040 inference. |
| Host tools/emulator | Python emulator and compilers exist; emulator source explicitly labels its XOR operation as placeholder crypto. | Useful for functional prototyping only; must not be used as evidence of cryptographic behavior or hardware parity. |
| Arduino MCP toolkit | The host-side Rust MCP server uses standard `tools/call` framing and can enumerate the actual Nano USB device and run the firmware build. Unimplemented flashing, streaming, and GUI actions are not advertised; the Arduino firmware itself does not speak MCP. | Host-side enumeration/build behavior is tested; direct Arduino MCP and device-control interoperability do not exist. |
| Dashboard | FastAPI app and test suite exist. BLE transport reports unsupported browser-context operations; transport/tool code contains stubs. The app and runner default to `127.0.0.1`; wildcard CORS was removed, and Host/origin checks protect HTTP actions and WebSockets. | Safer local-only default, but still unauthenticated; explicit remote binding is not safe for untrusted networks. |
| Desktop Studio | React/TypeScript frontend builds; Tauri/Rust provides serial discovery/open/read/close, strict JSONL decoding, live IMU trend charts, CSV export, a separate host-side MCP server, ModelMistress protocol/catalog views and native-only plan-gated model load/unload/bounded inference controls, and MobileAgents connected-device testing. Studio sustained plotting of the verified COM20 telemetry stream. Its read-only local ComputeFabric overview reports per-peer link/liveness/RTT, node resource capacity/live CPU and memory metrics, owned-job summaries, and Transferd-overlay status; a separate capability catalog shows advertised operations and their mutation classification without invoking them. Local Settings expose persisted serial defaults, bounded telemetry retention, project/integration paths, and pane sizes. | USB telemetry and selected local workflows are verified. ModelMistress native UI flow needs end-to-end validation; ComputeFabric job mutations/pairing/artifacts/settings, Transferd pairing/transfers/settings, device radios, authenticated device control, and full app feature parity remain absent. Browser preview is still UI-only. |
| Ecosystem connectors | ModelMistress offers authenticated local protocol checks, model inventory, explicit plan/load/unload controls, and bounded local text inference. A local `Bonsai-1.7B-Q2_K` plan at 2048 context returned `fits`; a direct hub load and chat completion generated the requested exact marker. External ACP initialize/session and A2A card/version/auth/error checks passed; those wire checks have not yet exercised generation with the loaded model. MobileAgents has a fixed connected-device instrumentation workflow; Studio reads ComputeFabric status/resources/job-list endpoints from loopback and can read direct Transferd node/peer/route status through Transferd's opt-in authenticated loopback bridge. A catalog-only view lists ComputeFabric's advertised operations and mutation classification; Studio does not invoke them. | These are bounded connectors, not full integration: ComputeFabric mutations/pairing/artifacts/settings and standalone Transferd pairing/transfers/debug/settings are not exposed in Studio. The ModelMistress inference verified here is host-side, not on the Arduino. |
| Android and legacy shells | The wearable's Android app is **Wearables** (`wearables-android/`, `com.luci.wearables`, [ADR 0003](adr/0003-wearables-android-app.md)): USB-host CDC, strict JSONL, the v1 command channel and pairing, Keystore-sealed keys, adaptive Compose UI, CSV export, and routers to ModelMistress, MobileAgents (its generic Agent Gateway, MA branch `feat/agent-gateway`) and an on-device fallback; both routers answered on the Kindle on 2026-12-06. 37 JVM tests and lint pass; installed and opened on the Kindle (API 28) on 2026-12-06. MobileAgents is a router only and holds no wearable code (an earlier uncommitted Wearable screen there is superseded). Radio clients are not implemented. `arp-2040/mobile-server` has no `pubspec.yaml`; `arp-2040/desktop-server` has no `package.json`. | Android USB software behavior is tested, but direct OTG sensor data is not hardware-verified; the legacy shells are not independently buildable. |
| Build orchestration | The firmware environment spelling in Makefile, README, CMake, and MCP compiler fallback has been aligned with `[env:nanorp2040connect]`. CMake still references a missing `arp-2040/tests/CMakeLists.txt`, and legacy mobile/desktop targets call Flutter/npm in directories without corresponding manifests. | Firmware compiles using the documented PlatformIO command; the legacy aggregate CMake/app targets remain incomplete. |
| Documentation/product status | Root READMEs describe FreeRTOS and broad working capabilities, while current firmware boot is minimal and the latest commit explicitly removes the FreeRTOS dependency. The 84-week plan and design blueprint are aspirational and not a delivery-status register. | Documentation currently overstates implementation and obscures the next executable milestone. |
| CI and repository hygiene | Root CI covers Python suites, a Windows MCP-toolkit run, Studio frontend/Rust tests, and PlatformIO firmware compilation. Root CI also builds the Wearables Android app (`android-wearables`: JVM tests, lint, debug APK). MobileAgents' own verification lives in its repository and in Studio's instrumentation gate. Nine `.pyc` files are tracked. Latest visible repository CI run (2026-08-15) failed; its logs are no longer available. | Local coverage has improved, but hosted CI needs a fresh result and is not yet a complete release gate. |

## Findings and gaps

### P0 — Establish a trustworthy baseline

1. **Advertised capability is materially ahead of implementation.** “Complete,” “production foundation,” atomic OTA, hot reload, self-repair, mesh, real-time learning, and 100-year modularity are not substantiated by current firmware or end-to-end tests. Label each feature as implemented, experimental, planned, or unsupported; change user-facing claims accordingly.
2. **There is no canonical, demonstrated repository-wide build path.** The firmware's PlatformIO environment spelling has been reconciled across its documented build commands and the MCP compiler fallback, and that target now compiles. Legacy CMake configuration still references a missing tests CMake file and mobile/desktop app manifests that do not exist.
3. **CI still does not provide a complete release gate.** The most recent visible main CI run failed, but the reason cannot be recovered from retained logs. Root CI now includes Windows toolkit tests, Studio frontend/Rust tests, and firmware compilation; Android, packaging, lint/type checks, and hardware-independent C++ validation remain absent. Dependabot runs succeeding do not establish application CI health.
4. **Production hardware acceptance remains incomplete.** A USB telemetry vertical slice is now verified on COM20: firmware initializes the IMU, a 15-second capture produced valid JSONL samples and capabilities, and Studio sustained plotting. The remaining gate is a repeatable, longer soak with documented rate/axis/unit/resource measurements and disconnect/recovery behavior; Kindle OTG and radio paths are not verified.

### P1 — Safety, security, and truthful operation

5. **Dashboard control surface lacks a complete safe deployment boundary.** The backend exposes compile/flash/device-control routes without authentication. The app and runner default to loopback, wildcard CORS is disabled, and untrusted Host/cross-origin HTTP/WebSocket requests are rejected. An explicit host override can still expose the unauthenticated service to non-browser clients; do not use a remote bind until authentication/authorization exists.
6. **Stub operations can look successful.** Sensor configuration and reads, audio, MLC, model runtime, parts of the emulator, and some transport/tool paths are placeholders. Define a consistent unsupported/error result and ensure callers cannot mistake placeholder data for a successful measurement or security operation.
7. **Security and data handling are designs, not validated controls.** Signed OTA, secure boot, key handling, transport protection, data minimization, consent, retention, and deletion are described but not demonstrated. Audio and motion data require an explicit privacy model. Do not enable autonomous flashing, remote control, or self-modifying execution until these controls and recovery paths are tested.
8. **Cryptographic claims need real implementations and test vectors.** The emulator explicitly uses placeholder XOR crypto; it cannot validate ATECC608A/mbedTLS security properties. Confirm secure-element presence on the exact Nano RP2040 Connect board/BOM before relying on it; separate simulation from production interfaces and test actual algorithms, signatures, key boundaries, and failure cases on the target. No BLE or Wi-Fi control is implemented or security-verified.

### P1 — Build quality and integration

9. **Test results are inconsistent across environments.** The initial toolkit run had a `UnicodeEncodeError` when a generated sketch was written using Windows’ cp1252 default encoding. Generated text now uses UTF-8 and a Unicode regression test passes. Dashboard behavior also has regression coverage for its loopback default and absence of wildcard CORS; broader CI coverage is still required.
10. **Studio’s frontend is not an end-to-end application.** `npm run build` succeeds, but device, telemetry, and model panels are placeholders. MCP requires a separately started TCP service; there is no visible managed lifecycle. The hard-coded local firmware path prevents portable use.
11. **Project packaging and dependency definitions are incomplete.** Dashboard dependencies are installed ad hoc in CI rather than from a project requirements/lock file. App directories without manifests are presented as build targets. Align manifests, lockfiles, scripts, docs, and CI around the supported products.
12. **Repository hygiene and artifact provenance need attention.** Nine Python bytecode files are tracked despite the documented claim that generated caches were removed. Model binaries are tracked, but model provenance, licenses, reproducible training/conversion, validation data, size, and runtime fit should be recorded.

### P2 — Product scope and long-term capabilities

13. **The target is too broad for the current hardware evidence.** The Nano RP2040 Connect has no onboard camera and has constrained SRAM/flash; on-device language/vision workloads and unrestricted learning are not credible first milestones. Explicitly allocate compute between the RP2040, NINA, and paired host, and reject features that lack a resource budget and measurable value.
14. **Overlapping control planes create maintenance cost.** Dashboard, MCP toolkit, legacy mobile/desktop directories, and WearableAI Studio overlap in build/flash/monitoring responsibilities. Choose one supported user control plane and one versioned device protocol; treat the others as clients of shared services or deprecate them.
15. **No measurable service/product acceptance criteria exist.** Add budgets for startup, sensor sampling, inference latency/accuracy, peak SRAM/flash, power, reconnect/recovery, update success/rollback, and data retention. Claims should be backed by reproducible measurements on named board/firmware/model versions.

## Recommended execution plan

Order work by dependencies and risk. Estimates are planning ranges, not commitments; each phase exits only when its acceptance evidence is met.

### Phase 0 — Scope and repository truth (1–2 weeks)

- Select the first user scenario and define a minimal vertical slice: IMU gesture **or** keyword spotting, not both initially.
- Decide which computation and storage live on the device versus the paired host. Default to local sensing and bounded inference on-device, with host-managed configuration/storage; do not promise camera vision or an on-device general language model.
- Publish a feature status matrix and correct the root/subproject READMEs. Mark OTA, self-modification, mesh/federated learning, speech, and vision as planned unless demonstrated.
- Select the canonical firmware toolchain and environment name. Remove or repair dead build routes; either add real mobile/desktop manifests or stop exposing those directories as buildable apps.
- Define interface behavior for unsupported capability, timeout, invalid input, and hardware absence; success must mean the requested operation happened.

**Exit gate:** a clean clone can follow one documented path to run host tests and build the selected firmware target, or reports a precise prerequisite failure; every advertised feature has an explicit status.

### Phase 1 — Reproducible CI and release baseline (1–2 weeks)

- Make CI green on pull requests and pushes; diagnose the most recent failed CI using a fresh run rather than relying on expired logs.
- Keep required jobs for Python suites, Studio TypeScript/Vite build, Rust tests, and firmware compile using the canonical toolchain. The toolkit now also runs on Windows to exercise generated-file encoding; add Android, packaging, and remaining static-analysis gates.
- Add managed dependency files/lock strategy for the dashboard; use the package’s declared development extras for toolkit tests. Add lint/type checks incrementally and make them gating once clean.
- Keep generated toolkit files UTF-8 encoded and retain the Unicode regression test.
- Repair CMake/Make/build-runner drift; remove broken targets or supply the missing manifests and tests configuration. Validate every documented command in CI.
- Stop tracking generated `.pyc` files. Document model asset source, license, checksums, conversion command, evaluation data, and board-fit results.

**Exit gate:** clean-clone CI passes all advertised builds/tests; no command is silently ignored; firmware and Studio artifacts are produced reproducibly.

### Phase 2 — Secure local control plane (1–3 weeks, can overlap Phase 1)

- Keep dashboard bound to loopback by default. Add authentication/authorization and a restrictive origin policy before enabling any network-accessible mode; secure secret/config handling.
- Add safeguards for destructive actions (flash/update), structured audit events, request limits/timeouts, and clear dry-run behavior.
- Establish a data policy for sensor/audio records: consent, local-first storage, retention limits, export/deletion, and encryption requirements.
- Threat-model device pairing, MCP TCP, dashboard endpoints, firmware/model updates, logs, and debug interfaces before enabling remote/autonomous operations.

**Exit gate:** unauthenticated network clients cannot operate the board; local operation is explicit and documented; privacy and recovery behavior are testable.

### Phase 3 — First real hardware vertical slice (2–5 weeks; USB telemetry verified, acceptance hardening open)

- The firmware entry point now initializes the LSM6DSOX and emits capability, IMU, and error records; flash only through an explicit, verified workflow and record actual board behavior.
- `readIMU()` acquires/scales sensor registers in source. Keep generic `configure()`/`read()`, microphone, and MLC operations unavailable until their semantics and hardware paths are implemented and tested.
- Keep USB CDC `arp2040-jsonl` v1 as the read-only bring-up profile. The separate binary V1 framing is historical and not implemented; do not add a competing wire format or enable control commands without a reviewed need and security design.
- Add shared Rust/Kotlin/firmware golden fixtures and malformed-input/recovery tests for the active profile; document that it has no command channel or transport security.
- Physical-board verification now confirms the sensor-to-host USB JSONL path: a 15-second COM20 capture produced 303 IMU and 16 capabilities records without malformed records, and Studio sustained plotting with zero sequence gaps. Still add repeatable soak, sensor identity/rate/axis/unit checks, measured memory/power, and disconnect/recovery tests; Kindle OTG and wireless transports remain unverified.
- Replace `MockStorage` in production composition only when a real storage backend has corruption/power-loss tests; keep mocks in test builds.

**Exit gate:** on a named Nano RP2040 Connect, firmware boots, reports capabilities, streams valid IMU samples continuously for a defined test duration, and host tooling receives/plots or stores them with documented measured error, rate, memory, and power.

### Phase 4 — One useful model workflow (3–6 weeks)

- Choose one bounded task (gesture classification or keyword spotting) and an appropriately licensed, reproducible dataset.
- Implement a deterministic train/convert/quantize/evaluate pipeline; remove synthetic training behavior from any path presented as real training.
- Integrate a real supported inference runtime only after its target library, flash size, peak SRAM, latency, and power are measured on hardware.
- Add held-out accuracy/confusion metrics and regression thresholds; report model checksum, preprocessing version, and compatibility.
- Keep inference fallback/status explicit; never return fabricated predictions on runtime failure.

**Exit gate:** a versioned model reproduces a declared quality/latency/memory/power envelope on the board and has a testable update/rollback path.

### Phase 5 — Stable host/MCP/Studio integration (3–6 weeks)

- Make one shared protocol/client contract the source of truth for dashboard, MCP, and Studio.
- Add capability discovery, schema validation, operation IDs, cancellation/timeouts, structured errors, and compatibility tests.
- Have Studio manage or clearly guide the MCP service lifecycle; remove absolute machine-specific paths and replace placeholder panels only as their underlying APIs become real.
- Verify device-backed tool behavior per tool; expose unavailable features as unavailable rather than implied functionality.
- Decide whether the legacy mobile and desktop shells are in scope. If so, add build manifests, CI, and a narrow supported feature set; otherwise archive/remove misleading targets.

**Exit gate:** a clean install can discover a board, query capabilities, monitor the chosen task, and invoke only implemented operations from the selected control plane.

### Phase 6 — Recovery, updates, and broader capability (after Phases 1–5)

- Implement signed, versioned firmware/model packages with authenticated manifests, anti-rollback policy where appropriate, staged update, power-loss-safe state transitions, and tested recovery.
- Verify the exact board's secure-element BOM and firmware integration before relying on ATECC608A; validate any cryptographic implementation against known test vectors and keep keys out of logs and source.
- Add sleep/power measurement and radio reconnect behavior before BLE/Wi-Fi mesh.
- Add audio, BLE/Wi-Fi, or more advanced models one at a time behind feasibility gates. Treat federated learning, unrestricted online learning, general vision, and self-modifying code as separate research projects, not implied extensions of the first release.
- If bytecode/control graphs are ever enabled, require a constrained instruction set, verifier, resource quotas, signature/authorization, rollback, and fuzz/property testing.

**Exit gate:** each added capability has its own threat model, hardware measurements, compatibility tests, and documented rollback path.

## Cross-cutting definition of done

For every feature and release:

1. It is marked implemented only when exercised on the named target, not merely represented by an interface or mock.
2. Failures and unsupported hardware are explicit; no placeholder silence, synthetic data, or success-shaped fallback is surfaced as real behavior.
3. Tests cover normal, boundary, disconnected, timeout, corrupt-input, and recovery cases at the appropriate layer.
4. Resource use is measured on hardware where relevant: flash, peak SRAM, latency, current/power, and sustained sampling/connection stability.
5. Security-sensitive changes include threat-model impact, authorization, logging/privacy review, and recovery/rollback evidence.
6. Documentation matches the actual command, configuration, version, and tested feature status.

## Baseline audit validation record (2026-12-03)

These results describe the original audit snapshot; implementation work and newer verification are recorded below.

- `python -m pytest tests/unit tests/integration -q` in `arp-2040`: **20 passed**.
- `python -m pytest tests/ -q` in `arduino-dashboard`: initially blocked by missing local `pyserial`; after installing the declared dependency, **15 passed** (historical baseline).
- `python -m pytest tests/ -q` in `arduino-mcp-toolkit`: initial baseline **26 passed, 1 failed** (`UnicodeEncodeError` on Windows cp1252 while writing generated sketch); follow-up validation below resolves this failure.
- `npm run build` in `arp-2040-studio`: **passed** (`tsc` and Vite production build).
- Firmware compile: **not run**; PlatformIO CLI is not installed in the audit environment.
- Latest visible repository CI run: **failed** on 2026-08-15; log retrieval returned HTTP 410, so the failure cause was not inferred. Dependabot workflow runs were successful but are not application CI.
- Hardware-in-loop tests, Rust/Tauri compile, dashboard live-device behavior, signed updates, model accuracy, power, privacy, and security controls: **not verified**.

## Implementation follow-up

- `cargo test --manifest-path arp-2040-studio\src-tauri\Cargo.toml`: **passed**; the Rust crate now has five serial JSONL decoder unit tests, including configured sensor-range boundaries.
- `cargo tauri build` in `arp-2040-studio`: **passed**, producing Windows MSI and NSIS bundles.
- `npm run build` in `arp-2040-studio`: **passed** (`tsc` and Vite production build).
- `python -X utf8 arp-2040\tests\unit\test_protocol.py`: **passed**. Reconciled the protocol header-size constant and specification with the 13-byte field sum; decoder fixtures now reject truncated and oversized frames.
- Initial live Studio check: the Arduino was discovered and auto-selected as COM20 (`2341:005e`), opened at 921600 baud, and closed without sending a command. That first session received no serial bytes; subsequent firmware flash/capture/plotting verification supersedes this initial no-data result.
- Hardware telemetry verification: on the explicitly verified COM20 target, a 15-second raw capture received 303 IMU and 16 capabilities JSONL records with no malformed records. After fixing the host serial reader to assert DTR, Studio sustained live plotting with 600 retained samples, 240 plotted, and zero sequence gaps.
- `platformio run -d arp-2040\firmware -e nanorp2040connect`: **passed without flashing**. Build reported 46,540 / 270,336 bytes RAM and 4,998 / 2,097,152 bytes flash; PlatformIO warned that the existing `src_filter` setting is deprecated.
- The firmware entry point initializes the IMU and emits the versioned USB CDC `arp2040-jsonl` capabilities/error/sample profile. This path is now hardware-verified but remains distinct from binary V1 and does not provide BLE/Wi-Fi interoperability.
- Corrected the LSM6DSOX gyro conversion to the configured ±2000 dps full scale (70 mdps/LSB). Rust and Kotlin now reject IMU values beyond the configured ±4 g and ±2000 dps sensor ranges; boundary and rejection cases are covered by decoder tests.
- Firmware generic sensor `configure()`/`read()`, audio capture, and MLC stubs no longer return success-shaped no-op results, silence, or zero gestures. These APIs return `NOT_READY`; audio/MLC capabilities and rates are reported unavailable until their implementations and tests exist.
- Desktop serial read errors now release the Rust port and reset any partial JSONL record, allowing a fresh connection after device removal. The backend also resets the decoder before publishing a newly opened handle.
- Replaced the Studio Build page's misleading `arduino.build_and_flash` action with a user-configured `arduino.compile` action. It persists the PlatformIO project path and clearly states that it does not flash; no implicit port or destructive device write is involved.
- Added a desktop CSV export for the bounded IMU sample history, with sequence, device uptime, and labeled acceleration/gyroscope axes. The UI states the retained sample count so exports are not mistaken for complete device history.
- *Note (2026-12-06, ADR 0003):* the Android entries below describe the superseded Wearable prototype inside MobileAgents. The wearable now has its own app, Wearables (`wearables-android/`); MobileAgents is only a router.
- Added Android CSV generation for the same retained telemetry schema and a user-invoked Android share chooser. The share action does not transmit data until the user selects a destination.
- Aligned the firmware build, lint, and explicit flash commands in the ARP-2040 Makefile, README, CMake target, and legacy build-plan examples with the actual PlatformIO environment `nanorp2040connect`. Corrected the MCP toolkit compiler's fallback environment name as well.
- Updated all toolkit-generated text files to use UTF-8. `python -m pytest tests\test_toolkit.py -q` in `arduino-mcp-toolkit`: **27 passed**, including a regression that generates and reads a sketch containing `°C`.
- Dashboard app and build runner now bind to `127.0.0.1` by default, wildcard CORS was removed, and middleware rejects untrusted Host headers and cross-origin state-changing HTTP/WebSocket requests. README warns against remote exposure while unauthenticated. `python -m pytest tests\ -q` in `arduino-dashboard`: **18 passed**. Remote access is still unsupported pending authentication and authorization.
- Root CI now includes a Windows MCP toolkit test job, Studio frontend and Rust tests, and a PlatformIO firmware compile job. The workflow parsed as YAML; local equivalents `npm run build` (**passed**) and `cargo test --manifest-path src-tauri/Cargo.toml` (**6 passed**) also passed. Hosted CI has not yet run for these workflow changes.
- Studio browser preview confirmed the Build tab disables compilation with an empty project path and enables it after entering the valid `arp-2040\firmware` PlatformIO project path. The handler invokes only `arduino.compile`; the native Tauri action was not clicked in the browser because Tauri IPC is unavailable there. The same firmware target compiled independently without flashing.
- Android release packaging analysis found a 286,173,800-byte Stable Diffusion library carrying unnecessary DWARF data. Release-only `-g0` compilation in `core/inference/src/main/jni/CMakeLists.txt` reduced its packaged library to about 40 MiB without changing debug builds. R8 code shrinking and resource shrinking are now enabled for release, with JNI native method names protected by `app/proguard-rules.pro`. The unsigned APK is 147,734,468 bytes (down from 399,734,739 bytes before native debug-data removal and R8); `:app:assembleRelease` and `:app:bundleRelease` passed, producing a 55,896,402-byte AAB. R8 mapping output confirms JNI bridge class names are retained. AGP still warns that it cannot strip two JNI libraries, and no separate native-symbol archive was verified.
- Temporarily signed the R8-minified APK with the local Android debug key, installed it on KFTRWI, launched `com.mobileagents/.app.MainActivity`, and verified its process remained alive and foregrounded with no fatal exception in the recent log. This validates packaging, installation, and startup only; production signing and runtime inference/device-feature smoke tests remain outstanding. `:app:connectedDebugAndroidTest` passed on the KFTRWI; two model-dependent tests skipped because their model files were not installed.
- The MobileAgents USB receiver now uses the AndroidX compatibility registration API with `RECEIVER_NOT_EXPORTED`; this resolved the blocking `UnspecifiedRegisterReceiverFlag` lint error. Connected tests also exposed a text-only chat bug where the agent loop returned only the first provider chunk. The loop now forwards every text chunk immediately, with JVM tests for chunk preservation and delivery before the provider flow completes.
- `python scripts/verify.py --scope full --offline --device <KFTRWI>`: **passed** on 2026-12-04, including preflight, source validation, Python/AMTP tests, Gradle unit tests, debug assembly, Android lint, and all compatible Kindle instrumentation suites. The R8-minified APK/AAB were rebuilt afterward; the debug-key-signed APK was reinstalled on KFTRWI and `MainActivity` remained foregrounded.
- The Rust desktop and Android clients validate USB JSONL records and render live IMU trend charts from received samples only. Both now reject blank required text fields; Android decodes UTF-8 strictly instead of silently replacing invalid bytes. Rust and Kindle Android tests cover malformed UTF-8, fragmented/concatenated records, invalid profiles, malformed/oversized lines, and recovery.
- `cargo test --manifest-path arp-2040-studio\src-tauri\Cargo.toml`: **8 passed**, including strict JSON type handling, required text, invalid UTF-8, and range-boundary checks. `.\gradlew.bat --init-script .build\local-ci-isolation.gradle :app:connectedDebugAndroidTest --rerun-tasks --no-daemon --console=plain --max-workers=2 --offline`: **passed on KFTRWI/API 28**, 14 tests total, 2 model-dependent tests skipped, 0 failed. The report confirms `rejectsBlankRequiredTextAndRecoversAtNextLine` passed. The isolated build's XML is under `.build\ci\app\outputs\androidTest-results\connected\debug`; do not use stale XML from `app\build`. The actual configured PlatformIO environment build passed after synchronizing documented target names.
- Firmware JSONL remains distinct from the binary V1 protocol. TCP/USB/BLE binary framing, checksum/error recovery, host/device version negotiation, and matching firmware/Rust/Kotlin golden-frame tests are still required before claiming cross-transport parity.
- MobileAgents now includes a Wearable screen with USB-host discovery, Arduino Nano RP2040 VID/PID prioritization, per-device permission, CDC serial configuration, bounded read-only output, and disconnect/error handling. USB host support is optional in the manifest, preserving installation on devices without OTG.
- `.\gradlew.bat :app:compileDebugKotlin --no-daemon`: **passed**. `.\gradlew.bat :app:testDebugUnitTest --no-daemon` with the process `PATH` quote sanitized: **passed**. `.\gradlew.bat :app:assembleDebug --no-daemon`: **passed**.
- Installed the 359,897,141-byte debug APK on the authorized Kindle (KFTRWI, Android 9/API 28) and launched `com.mobileagents/.app.MainActivity`. The Wearable tab and empty-device guidance were visible; the app process remained alive with no current `AndroidRuntime` fatal exception.
- The debug APK remains about 360 MB and is not representative of the optimized release package. Release size, signing, and device-test evidence are recorded below.
- Android USB serial traffic is **not hardware-verified**: the Kindle remained connected to the computer for ADB while the Arduino was enumerated separately as COM20. Connecting the Arduino to Kindle USB host requires a suitable OTG setup and transferring the cable; no USB-host permission/data result is claimed. JSONL parsing and charts pass fixture tests, but BLE/Wi-Fi, physical sensor acceptance, and end-to-end protocol parity remain unverified.
- Studio's ModelMistress bridge exposes the authenticated model catalog and native-only explicit plan/load/unload/inference commands. It selects only catalog-listed text models, requires a positive `fits` plan before loading, does not unload other models automatically, limits context to 512-8192 tokens in 512-token increments, limits prompts to 32,000 bytes and generation to 256 tokens, and caps the inference response at 1 MiB. Credentials remain in the Rust backend; prompts and responses are not persisted by Studio. A local ModelMistress plan for `Bonsai-1.7B-Q2_K` at context 2048 returned `fits`; an authorized direct hub load completed in 10,682 ms and returned `WAI-MODEL-READY` from a 32-token-capped chat request (8 completion tokens). This is host-side inference, not RP2040 inference. Rust tests at that point: **29 passed**; `rustfmt --check --edition 2021 src-tauri\src\integrations.rs src-tauri\src\lib.rs`: **passed**; `cargo build --manifest-path src-tauri\Cargo.toml`: **passed**; `npm run build`: **passed**. A ModelMistress control-operation mock test covers the hub's actual `{"result": ...}` success envelope (which does not include an `ok` field).
- **Models screen validated in-app (2026-12-04, 1:04-1:07 PM ET).** The "Refreshing model catalog…" spinner was not a hang: the hub's authenticated `GET /v1/models` takes about 2.3-4 s on this host (21 entries, about 19 KB) and the paused session observed it mid-request. The page was driven through WebView2 remote debugging against the rebuilt debug app: the first catalog loaded in 2.6 s and a manual refresh took 3.7 s. Plan-gated load of `Bonsai-1.7B-Q2_K` at 2048 context succeeded in the app (hub load 6.6 s), in-app inference returned `WAI-MODEL-READY` (8 tokens, 0.03 s, about 281 tokens/s), and confirmed unload succeeded and refreshed the catalog. Defects found and fixed: (1) the catalog request inherited the 120 s load/inference timeout, so a busy hub could hold the spinner for two minutes. Metadata calls (catalog, protocol status, plan, unload) are now bounded at 20 s with a clear timeout message, and load/inference are bounded at 300 s for slower hosts. (2) Inference duration and tokens/s were never shown because the hub returns llama.cpp `timings.prompt_ms`, `timings.predicted_ms` and `timings.predicted_per_second`; these are now projected. (3) The sidebar copy said loading and inference were not exposed; it has been corrected. (4) The UI now shows the catalog's age and the elapsed refresh time, keeps the last good catalog on a refresh error, ignores stale overlapping responses, and resynchronizes the catalog after a failed action (the hub idle-unloads models, so a shown "loaded" state can go stale). Rust tests: **31 passed**; `npm run build`: **passed**; `rustfmt --check`: **passed**. Known performance cost: each load, unload, or inference request re-fetches the whole catalog as a safety check, which adds about 2-4 s per action on this host; a cheaper single-model state query in ModelMistress would remove it.
- The Rust connector also reads the Transferd bridge's generated control file and verifies the bearer-authenticated loopback request and projected status against a local test server; the Python contract test checks route-field parity and omission of private data. Transferd bridge/service/settings/Qt tests: **69 passed**; targeted `pyflakes`: **passed**. A live Transferd-to-Studio workflow remains unverified.
- `.\tools\protocol-interoperability-smoke.ps1`: **passed** A2A HTTP card/version/auth/error checks and ACP initialize/session creation against the running ModelMistress hub. The original run skipped generation because no model was loaded. On 2026-12-04 at about 1:06 PM ET, with `Bonsai-1.7B-Q2_K` loaded, `-RunChat` **passed**: the ACP prompt ended with `end_turn` (4 text chunks), and A2A `SendMessage` returned a completed task with a text artifact. The Studio connector exposes only read-only ComputeFabric status/resources/job-list data; job mutations, pairing, artifacts, and settings, plus standalone Transferd pairing/transfers, remain unimplemented.

### 2026-12-04 follow-up (command channel, integrations, readiness)

- Phase 2 (secure local control plane), device side: the v1 USB command channel is implemented with USB pairing (X25519, physical confirmation), challenge+MAC-authenticated state changes, and NOT_READY semantics. It is host-tested in C++, Python and Rust; firmware 0.2.0 was flashed and passed 27 of 27 on-board checks that need no physical action (2026-12-04); the face-down pairing steps are still to be validated by a person. See `arp-2040/docs/docs/command-protocol.md` and ADRs 0001/0002. Radios remain off.
- Phase 5 (integration): Studio has confirmed ComputeFabric submit/cancel (validated against the local daemon) and a TransferDaemon control-hub panel (contacts, invites, transfers; mock-tested). Gaps are in `docs/TRANSFERD_INTEGRATION.md`.
- Kindle OTG test prepared (`docs/KINDLE_OTG_TEST.md`). Parity matrix, EOL board risk and the readiness checklist are in `docs/PARITY_AND_PRODUCTION_READINESS.md`.
- Dashboard tests no longer rewrite committed model binaries. The firmware CI build no longer depends on a bogus `lib_deps` entry.
