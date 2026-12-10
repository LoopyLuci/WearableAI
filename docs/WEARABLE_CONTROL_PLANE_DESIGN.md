# Wearable Control Plane: Architecture, Research, and Delivery Plan

**Status:** Proposed implementation baseline  
**Prepared:** 2026-12-03  
**Implementation status updated:** 2026-12-06 (Android host decision reversed by [ADR 0003](adr/0003-wearables-android-app.md))  
**Scope:** Production-quality Android, desktop, and web control surfaces for ARP-2040, with the Wearables Android app, ModelMistress, MobileAgents, Transferd, and ComputeFabric integrated through their existing boundaries.


> **Decision update, 2026-12-06 ([ADR 0003](adr/0003-wearables-android-app.md)):** the wearable has its own Android app, **Wearables** (`wearables-android/`, package `com.luci.wearables`). MobileAgents is **not** the wearable host and gets no wearable code; it and ModelMistress are optional *routers* the Wearables app can send questions to. Earlier text in this document that made MobileAgents the Android host is superseded; it is kept below only where marked. The app design is in [WEARABLES_ANDROID_DESIGN.md](WEARABLES_ANDROID_DESIGN.md).
## 1. Executive decision

Build one wearable-specific product surface, not another model hub or distributed-compute platform:

- **Desktop + web:** evolve `arp-2040-studio/` into a Tauri 2 + Rust device workbench. Keep one React/Vite UI; package it in the desktop app and serve the same built assets from an authenticated, loopback-only Rust service for browser use. The Tauri/Rust backend owns USB serial, process supervision, local API clients, and host-only actions.
- **Android:** a dedicated native Kotlin/Jetpack Compose app, **Wearables** (`wearables-android/`, `com.luci.wearables`), owns Android USB host (CDC), the command channel and pairing, telemetry retention, and permission-aware UI. It routes questions about the wearable data to ModelMistress (loopback HTTP after the owner pairs it) and, once MobileAgents exposes a gateway, to MobileAgents, with an on-device fallback. It does not fork or embed either app (ADR 0003; this replaces the earlier "add a Wearable feature to MobileAgents" decision).
- **Firmware + protocol:** `WearableAI/arp-2040` is the source of truth for a versioned device-control protocol and capability registry. Every client discovers supported operations at runtime; unsupported items are unavailable with a reason, never simulated as real.
- **ModelMistress (MM):** remains the model catalog, model-serving, and inference authority. Clients use its documented authenticated API; they do not read model files or copy its bearer token into device firmware.
- **Transferd:** remains the peer identity, pairing, encrypted transport, and route-failover authority for desktop/mobile pairing and authorized remote access. Use one-time invites and verify the peer fingerprint; do not invent a parallel long-lived pairing secret.
- **ComputeFabric (CF):** remains the optional multi-node job and artifact system. Use its operation catalog to submit explicitly approved workloads; do not stream raw microphone/motion data to peers by default.
- **MobileAgents (MA):** an independent Android agent app and an optional **router** for the Wearables app. It holds no wearable code. Wearables uses it only through MA's generic, owner-approved Agent Gateway `ma-gateway/1` (MA ADR-014, branch `feat/agent-gateway`); summary in [proposals/mobileagents-agent-gateway.md](proposals/mobileagents-agent-gateway.md).

This keeps firmware, device I/O, model inference, peer networking, and distributed scheduling in their current owners. The GUI composes them; it does not absorb or fork them.

### Product parity rule

Android and desktop expose the same **device capabilities, device settings, telemetry, and operation history** whenever the discovered firmware/device advertises them. A capability unavailable on one host is shown disabled with a specific reason. Host-only tasks remain host-only: USB flashing/building, APK installation, native USB serial on the computer, and desktop GPU configuration cannot be represented as equivalent Android actions. “Parity” must not imply bypassing OS permissions or hardware limits.

## 2. What the repositories actually provide

This is the integration baseline observed in the requested workspaces. It is not a claim that every route or feature was exhaustively audited.

| Component | Existing useful foundation | Integration boundary / gap |
|---|---|---|
| WearableAI | RP2040 firmware tree, hardware reference PDFs, HAL/protocol docs, Python host tools, dashboard, MCP toolkit, and an existing Tauri/React Studio. | The Nano RP2040 Connect was flashed on verified COM20; a 15-second capture produced 303 IMU and 16 capabilities JSONL records without malformed records, and Studio sustained plotting with zero sequence gaps. The generic sensor `configure()`/`read()` APIs, audio capture, MLC, model runtime, and storage are not implemented; unsupported HAL operations return `NOT_READY`, and audio/MLC are excluded from reported capabilities. The USB profile is read-only and distinct from binary V1; BLE/Wi-Fi endpoints and authenticated radio transport remain unimplemented and unverified. |
| MobileAgents | Existing Kotlin/Compose multi-module app, local model/provider routing, persistence, projects/tasks, and permission/confirmation infrastructure. Its documentation calls out an uncommitted implementation state and explicit gaps. | Superseded (ADR 0003): MobileAgents is a router, not the host. Original note: this is the best existing Android host for the wearable feature. Several relevant worktree files are already modified; integrate surgically and preserve those changes. Do not fork another whole chat/model app. Its Wearable screen now shares the bounded recent IMU samples as CSV through the explicit Android share chooser; USB-host/device streaming still requires a separate OTG hardware test. |
| ModelMistress | Rust model hub with authenticated HTTP/OpenAI-compatible APIs; a Tauri/Vue desktop UI and browser UI; a separate Android app; a Transferd overlay integration in that Android app. | Use the API and existing peer-pairing contracts. Do not duplicate its GUI/model lifecycle or assume its Android desktop-overlay route has been validated across arbitrary networks. |
| Transferd | Versioned Rust reference implementation, protocol specification, Python/TypeScript implementations, pairing invites, identity, encrypted overlay streams, relay support, and a separate GUI. | Adopt a supported/pinned library or client boundary; do not copy source ad hoc. Its cryptographic protocol is not automatically suitable for a tiny RP2040 implementation; keep the embedded board protocol separate and independently reviewed. |
| ComputeFabric | Rust daemon/API, React console, PySide desktop client, paired-node scheduling, artifact transfer, and a documented MM integration. | Call the daemon's typed API; do not fork its scheduler. Keep it optional and off by default. Some current local changes are uncommitted, so avoid overlapping files. |

### Workspace and device constraints

- The Kindle is model `KFTRWI`, Android API 28 (Android 9), with approximately 4.2 GB available data storage at inspection. Bluetooth scanning on this API generation has different permission/location requirements from Android 12+.
- The Kindle is connected to the computer through ADB. The Arduino Nano RP2040 Connect is separately attached to the computer on COM20.
- Standard Android Wireless Debugging pairing in ADB requires Android 11/API 30 or later. Do not promise `adb pair` for this Kindle; use USB ADB for development installation. An app-level Transferd pairing over Wi-Fi is a different feature and can support older Android versions.
- The Kindle's single USB port cannot be assumed to provide ADB to the computer and USB-host/OTG to the Arduino simultaneously. Test those paths sequentially unless a powered hub and actual host-mode hardware prove otherwise.
- The board's USB telemetry is hardware-verified, but current firmware and protocol do not prove BLE/Wi-Fi operation. App UI or mock tests cannot substitute for board tests.
- Arduino currently marks the Nano RP2040 Connect as End of Life. Keep it as the verified prototype target, but select a supportable production board or document an approved sourcing/lifecycle plan before production commitments.
- ModelMistress, MobileAgents, and ComputeFabric contain pre-existing uncommitted work. Do not clean, reset, stage, or overwrite those changes. WearableAI also has pre-existing local changes; preserve them.

## 3. User experience and information architecture

Use progressive disclosure: a novice can connect and see whether data is real; an expert can open diagnostics, protocol, model, and network details without crowding the home screen.

### Primary navigation

1. **Overview** — selected device, connection health, current mode, latest sensor values, battery/power if supported, model/runtime state, active alerts, and recent operations.
2. **Devices** — discover, pair, connect, disconnect, select the active device, inspect firmware/protocol version, and see capability provenance.
3. **Live telemetry** — sensor panels with timestamps, units, sampling frequency, gaps, stale-data indicators, pause/resume, time range, and export.
4. **Models & inference** — MM/CF connections, model and capability status, inference routing, evaluation results, and resource usage. Never display a model as “available” just because a file name exists.
5. **Build & update** — firmware build, flash, package validation, update progress, rollback state, and logs. This is desktop/host-only unless a real device protocol enables a safe over-the-air action.
6. **Automations** — the current supported, declarative device actions and scheduled tasks. No arbitrary code execution or autonomous firmware mutation.
7. **Network & pairing** — USB/BLE/Wi-Fi routes, Transferd peers, QR/manual pairing, fingerprints, permissions, route quality, and revocation.
8. **Data & exports** — retention, export, delete, local storage location, and explicit sharing/offload choices.
9. **Integrations** — separate connection cards for MM, MA, Transferd, and CF; test, scope, status, last error, and disconnect/revoke.
10. **Settings & diagnostics** — appearance, units, sampling, chart density, transport preferences, storage, developer mode, firmware capabilities, log levels, and privacy.

### Layout behavior

- Desktop/tablet: resizable navigation rail, persistent device/connection status, dense list-detail layouts, keyboard navigation, shortcuts, and multi-panel telemetry.
- Phone/compact window: bottom navigation or compact rail, one primary task per view, large touch targets, readable charts, and operation confirmation in the same context.
- Kindle Fire API 28: test actual screen size, orientation, font scaling, camera/scanner availability, permission prompts, and low-memory lifecycle. Do not rely on features that require a newer API.
- Use semantic labels and accessible colors; always provide a textual or tabular equivalent for charts.

### Telemetry presentation

- Show **source time, receive time, units, data age, rate, dropped samples, and connection route**. A stale or disconnected stream must not look live.
- Preserve raw samples for short local sessions with configured caps. Aggregate for long windows using min/max buckets (retain spikes); downsample charts separately from stored data.
- Present aligned series on shared time axes, allow axis/unit/series selection, mark gaps and reconnects, and keep inference events synchronized to sensor data.
- Export a versioned CSV/JSON format with device, firmware, protocol, units, timebase, model/preprocessing identifiers, and consent metadata.
- Do not infer sensor units or silently convert missing values. Cap histories, disk, sample rates, and export sizes; show when data was dropped.

## 4. System architecture

```text
Nano RP2040 Connect
  ├─ USB CDC ───────────┐
  ├─ BLE GATT ──────────┼── versioned Device Protocol / capability discovery
  └─ Wi-Fi HTTPS/API ───┘
                           │
        ┌──────────────────┴────────────────────┐
        │                                       │
Desktop/Web (Tauri + Rust core)          Android (Wearables app, Compose)  
  USB serial owner                         USB host when directly attached
  local loopback API + SSE                  BLE client / Wi-Fi client
  Tauri IPC                                 Android lifecycle + permissions
        │                                       │
        ├──────── MM API (model/inference) ─────┤
        ├──────── Transferd peer overlay ───────┤
        └──────── CF API (approved jobs/artifacts)┘
```

### Ownership and call direction

- A physical device session has one **command authority** at a time. Multiple transports may carry telemetry concurrently, but command writes are serialized and tagged with an operation ID. The UI shows which route owns control.
- USB serial opened by the desktop is exclusive. A second host gets a clean “in use” error; it does not steal or reset the port.
- Every transport implements the same typed operations and event stream. Transport-specific detail stays behind adapters.
- Device capabilities come from firmware discovery, not from hard-coded screen assumptions. Firmware and client negotiate protocol min/max and feature versions.
- Tauri commands and the browser API call the same Rust application service. The browser does not implement a separate device stack.
- Android domain/use-case interfaces mirror the protocol schema and are contract-tested against the Rust/firmware fixtures.
- MM/CF/Transferd integrations are optional, independently reconnectable, and fail closed. Local device use remains possible without them.

### Proposed protocol contract

The implemented `arp2040-jsonl` v1 profile is currently read-only telemetry over USB CDC. The older binary V1 framing in `arp-2040/docs/docs/protocol-spec.md` is not implemented and is not the contract for any transport. Keep the existing JSONL profile as the initial application schema; before adding BLE/Wi-Fi or device commands, define and test transport adapters, authentication, and authorization against the board's actual resource/security capabilities.

- `hello`/`capabilities`: protocol range, device identity, firmware build, transport features, supported operation IDs, units, maximum frame/sample sizes, and hardware presence.
- `command`: stable operation ID, schema version, request ID, deadline, and validated arguments.
- `ack`/`error`: matching request ID, explicit result code, effective settings, and retryability. Unsupported hardware is an error, never a successful zero/silence response.
- `telemetry`: stream ID, monotonic timestamp, sequence, sample count, units/schema, and bounded payload. Sequence gaps are reported.
- `event`: boot, sensor state, model state, update/recovery, and connection events; never include secrets.
- Records are length-bounded and versioned; decoders reject oversized and malformed input. Any future control channel must add replay-resistant request IDs/sequences and integrity/authentication supplied by a reviewed transport-security implementation, not custom cryptography.
- Commands that may be retried are idempotent or deduplicated by operation ID. Firmware changes require explicit authorization, signatures, staging, and recovery verification.
- USB CDC is the first transport. BLE GATT carries setup/control and notifications sized to negotiated MTU; bulk logs/models are not sent over BLE. Wi-Fi uses a documented HTTPS or authenticated local protocol; no unauthenticated open AP control API.
- USB JSONL is currently read-only and unencrypted. BLE/Wi-Fi remain unavailable until their authentication, secure pairing/identity provisioning, revocation, and real-device tests pass. Verify the exact board BOM before relying on an ATECC608A or other secure element; app-to-app Transferd pairing does not authenticate the device.

### Transport semantics

| Transport | Intended role | Constraints and UX |
|---|---|---|
| Desktop USB CDC | Primary development, build/flash, diagnostics, high-rate telemetry. | Rust owns the port; auto-reconnect is explicit and bounded; no unannounced reset or flash. |
| Android USB host | Direct field setup/diagnostics when the Android device supports OTG and the user grants per-device USB permission. | Must use `UsbManager`, inspect interfaces/endpoints, support CDC ACM or the board's confirmed interface, and release on lifecycle detach. Not simultaneously available with the same Kindle's ADB cable by assumption. |
| BLE | Nearby setup, control, status, and low-rate telemetry. | The declared ArduinoBLE `^1.3.6` dependency includes encrypted GATT characteristics (`BLEEncryption`) and pairing callbacks in the 1.3.6 source reviewed, but bond-key persistence, owner provisioning, expiry/revocation, and app-level pairing UX are not implemented. Verify the resolved library version, installed NINA firmware, and authenticated pairing behavior on the target before exposing the service. Request only needed permissions; API 30 and below need legacy permission/location handling; API 31+ uses `BLUETOOTH_SCAN`/`CONNECT` at runtime. |
| Wi-Fi | Normal high-throughput telemetry and desktop/mobile clients after an authenticated protocol exists. | Current WiFiNINA exposes `WiFiServer` and TLS client classes, but no TLS server class. Do not start a Wi-Fi control server until a reviewed server-side TLS or authenticated protocol implementation, key provisioning, and device tests are selected. Connect only to an owner-selected network/device; Android network changes and captive portals are surfaced, never silently accepted. |
| Transferd overlay | Secure paired desktop/mobile/peer service reachability over changing networks. | Separate peer pairing from board pairing; only expose explicitly allowlisted services. Relay availability and Android integration are separately tested. |
| ADB | Developer APK install, test, log capture, and debug deployment only. | Not a product pairing mechanism. Show target serial and package before an install; require a deliberate install action. Wireless ADB pairing requires supported Android/ADB versions and system Developer Options approval. |

## 5. Integrations

### ModelMistress

- Use the hub's authenticated operation catalog and OpenAI-compatible routes for inference, model list/status, and available telemetry/metrics.
- Use a user-authorized ModelMistress peer/desktop route where available. Prefer Transferd overlay pairing to exposing a hub bearer token or opening an unauthenticated LAN port.
- Keep each API key in OS-backed secure storage. Do not send the MM owner token to the board or write it to logs/QR codes.
- Default: sensor processing stays local. A model request that includes telemetry must show what fields will leave the device and where they will be processed.
- Current Studio progress: native desktop code can load a catalog-listed text model only after an authenticated `model.plan` verdict of `fits`, with a bounded context; it never evicts another model automatically. It also exposes explicit unload and bounded local chat inference while keeping the hub token in the Rust backend. A local `Bonsai-1.7B-Q2_K` host inference was verified at 2048 context. This is host-side capability, not RP2040 inference, and must not be presented as embedded model support. The Models page's catalog refresh, plan-gated load, bounded inference and confirmed unload were validated end to end in the native app on 2026-12-04. Hub metadata calls are bounded at 20 s and load/inference at 300 s, so a busy hub cannot hold the UI indefinitely. Browser preview cannot access these native commands.

### MobileAgents (router only, ADR 0003)

- Superseded: no `:core:wearable`/`:feature:wearable` modules are added to MobileAgents. The Wearables app owns the device. MobileAgents exposes the generic `ma-gateway/1` bound service (MA ADR-014) so any allowed app, Wearables included, can ask it a text question with an owner-approved, signer-pinned caller.
- If MobileAgents ever drives the device, it does so by asking Wearables, never by opening USB itself. Expose a narrow tool catalog (`device.status`, `sensor.start/stop`, `telemetry.snapshot`, etc.) only after firmware support exists. Device mutations require a visible confirmation and operation-bound authorization. No imported skill may execute code.
- Reuse existing local chat/workflow context only when the owner selects it; do not make chat history the telemetry database.
- Relevant current files are locally modified. Any implementation must preserve their diffs and tests; avoid broad formatting or reset operations.

### Transferd

- Use the published protocol/reference implementation and a reviewed, version-pinned client boundary. Do not change protocol cryptography or embed new algorithms in the firmware without a separate security review.
- QR payload: short-lived, single-use Transferd invite + protocol/service scope + expiry. The scanner displays and verifies the peer fingerprint and a short authentication string before accept. QR never contains an owner API key or firmware signing secret. Offer manual code entry for devices without a camera.
- Device pairing and desktop/mobile pairing are distinct trust decisions with separate revocation controls.
- Reuse Transferd only for app-to-app/peer secure transport. The RP2040 USB/BLE/Wi-Fi device protocol is not silently wrapped in Transferd unless the embedded resource budget and implementation are proven.

### ComputeFabric

- Read typed operations from `GET /api/v1/ops`; subscribe to its event stream for job state. Submit model conversion, evaluation, or batch inference only when a configured paired node is available and the user approves data movement.
- Use CF artifacts for large model/test inputs and outputs, with content hashes and size limits. Keep firmware signing and device flash authority out of a generic remote job.
- Default disabled. Never put API tokens or model hub credentials in telemetry, task JSON, or artifacts.

### Web GUI and service boundary

- Desktop app launches a local Rust device service and binds to loopback by default. Tauri IPC and browser fetch use the same typed Rust API; state changes use POST/command calls; telemetry uses SSE or WebSocket with bounded backpressure.
- Browser UI on the same host is supported. Remote access is through an authenticated Transferd pairing/service, not `0.0.0.0` by default.
- If independent remote-LAN hosting is later required, it needs TLS, explicit allowlisted origins, scoped tokens, replay protection, rate limits, and a threat model before release.

## 6. Security, privacy, and recovery requirements

1. Explicit owner consent for sensor/audio collection, model upload, CF job submission, pairing, and destructive actions.
2. Secure storage: Android Keystore for Android tokens; Windows credential protection for desktop tokens; no plaintext owner secrets in config, app logs, QR codes, or firmware.
3. Firmware reports capabilities and version; host validates responses and payload bounds. All updates are signed and staged only after secure boot/update design is implemented.
4. Pairing is expiring, one-use, scoped, fingerprint-verified, revocable, and rate-limited. Never accept a peer solely because it is on the same Wi-Fi.
5. A command audit records operation name, result, timestamp, route, and actor without storing raw audio or full sensitive telemetry by default.
6. Retention has a visible limit, pause, export, and delete action. Clearing the app/device removes data and any corresponding caches under the documented policy.
7. Panic-safe behavior: disconnect stops streaming and queued device actions; app backgrounding follows an explicit policy; firmware watchdog and rollback do not depend on a UI connection.
8. No “self-improving” code modification, generic shell, arbitrary scripts, or remote flash without a separate reviewed threat model and explicit owner approval.

## 7. Phased delivery plan

Effort ranges are **person-weeks** and include implementation, review, tests, and docs; they are not calendar promises. Some Android/desktop work can overlap after protocol contracts stabilize.

### Phase 0 — Baseline and product contract (1–2 person-weeks)

- Record all current dirty-worktree changes and establish clean CI baselines without altering them.
- Decided (ADR 0003): the supported Android app is the dedicated Wearables app (MobileAgents and ModelMistress are routers it can use) and the wearable desktop/web shell is WearableAI Studio. Keep ModelMistress's own UIs and Android app as separate products.
- Inventory all existing MCP/dashboard/firmware operations against what the device truly implements. Mark each supported, stubbed, experimental, or planned.
- Decide initial vertical slice: IMU identity/config/sample stream over USB serial, then a host chart. Do not start with general AI, mesh, OTA, or online learning.
- Publish scope, compatibility, data policy, and “not supported yet” states.

**Exit:** one authoritative product/feature matrix and reproducible host-test commands; all current edits preserved.

### Phase 1 — Device protocol + contract fixtures (2–4 person-weeks)

- Define transport-independent schemas, version negotiation, capability discovery, units, errors, request IDs, timing, frame limits, and compatibility behavior.
- Add golden fixtures and generated/validated Rust, Kotlin, Python, and C++ types or clients; avoid four hand-maintained protocol interpretations.
- Specify USB first. Add BLE/Wi-Fi only to the capability matrix after firmware design and board resource review.
- Ensure all no-op operations return `unsupported`/`not_ready`/real error instead of success-shaped placeholders.
- Add fuzz/property tests for parsers and bounds.

**Exit:** host implementations agree on golden fixtures, malformed/oversized frames are refused, and firmware tests exercise protocol/error behavior.

### Phase 2 — Real USB firmware-to-desktop slice (3–5 person-weeks)

- Implement sensor init/config/read behind HAL; wire firmware startup to the selected HAL and protocol.
- Implement Rust serial discovery/open/read/write/close, exclusive ownership, cancellation, disconnect, reconnect, and raw diagnostic console.
- Add a desktop Overview/Devices/Telemetry flow, live status, pause/stop, empty/error/stale states, and a CSV export.
- Keep firmware build/flash a separate explicit action, with port/board/build artifact confirmation and no automatic flash on connect.
- Run the physical Arduino test: boot, capability report, IMU samples, sample-rate/unit sanity, disconnect/reconnect, malformed command refusal.

**Exit:** on the Nano RP2040 Connect, actual IMU data reaches desktop plots with units and timestamps; no synthesized data; stable bounded run with memory/latency/rate recorded.

### Phase 3 — Polished desktop + web control plane (3–6 person-weeks)

- Replace the current prototype navigation with the information architecture in §3, implement responsive/adaptive layout, shortcuts, accessibility, localization-ready strings, and settings search.
- Add Rust local service, typed API, auth token lifecycle, SSE/WebSocket events with bounded queues, and browser/desktop parity tests.
- Integrate device/build logs, diagnostics, saved profiles, capability registry, settings schema, export, and task/operation history.
- Add visual QA at desktop widths, tablet, high DPI, dark/light/high-contrast, keyboard-only, and screen-reader labels.

**Exit:** same application bundle serves the web UI and Tauri desktop; loopback-only by default; UI tests cover key flows, errors, and telemetry-gap visualization.

### Phase 4 — Android app: Wearables (`wearables-android/`) (4–7 person-weeks)

- Add a Wearable domain + Compose feature with USB host, BLE, Wi-Fi, lifecycle-safe transport ownership, runtime permission flows, and capability-driven operations.
- Add adaptive navigation/layout, device discovery/pairing, telemetry history and downsampled charts, Android export/share, and local storage/retention controls.
- Use Android Keystore for peer/API credentials. Gate device writes through the existing authorization/confirmation system.
- Add JVM tests, parser/contract tests, Compose UI tests, and real-device instrumentation. Build against the repository's supported minimum/target SDK.
- Validate the Kindle specifically at API 28: USB permission/OTG, BLE permission/location flow, Wi-Fi association, camera/manual QR pairing, rotation, activity/process recreation, and memory pressure.

**Exit:** app builds and installs on Kindle; user can connect over at least the actually implemented direct path, see real telemetry, pause, recover from disconnect, and export without data loss.

### Phase 5 — Desktop/mobile pairing and integrations (3–6 person-weeks)

- Implement Transferd QR/manual pairing with expiry, one-use acceptance, peer fingerprint/SAS, explicit service scopes, revocation, and live route status.
- Integrate MM through typed model/status/inference APIs, with model/provenance display and user-selected telemetry disclosure.
- Integrate CF operations/jobs/artifacts with explicit consent and bounded uploads; show job placement/progress/errors.
- Connect MobileAgents tools only to the supported device operation catalog and authorization system.
- Add independent health/status cards and graceful offline behavior for each integration.

**Exit:** two approved endpoints can pair, revoke, reconnect, and exchange only scoped requests; API secrets are never displayed or transmitted to the board; CF/MM remain optional.

### Phase 6 — BLE/Wi-Fi concurrent transport and advanced device capability (3–6 person-weeks)

- Record the board's NINA firmware version and the resolved ArduinoBLE version, then verify pairing/encryption behavior on the target before enabling BLE. Start with encrypted GATT characteristics, pairing disabled by default, a short user-authorized pairing window, and a reviewed bond-key storage/revocation design; never persist LTK/IRK in plaintext or claim durable pairing without a protected store.
- Keep BLE as the first radio milestone. Test passkey/numeric comparison, unpaired access denial, bonding, reconnect, revocation, power loss, replay, and Kindle/API 28 permission behavior before exposing telemetry or commands.
- Do not implement device-hosted Wi-Fi control on the current WiFiNINA `WiFiServer` path: the inspected library provides TLS clients but no TLS server. Compare a reviewed RP2040 TLS-server stack against a device-as-client authenticated host architecture, and require measured memory/CPU budgets and a separate protocol review before choosing.
- After each transport independently passes, add simultaneous-link arbitration, command serialization, sequence deduplication, telemetry fanout, route priorities, failover, duplicate suppression, bounded backpressure, and clear behavior when another client owns control.
- Validate throughput, packet loss, RF coexistence, power, heap/RAM, stack use, thermal behavior, and reconnect under real conditions.
- Add richer sensors/audio only after real capture and privacy gates exist.

**Exit:** USB, BLE, Wi-Fi individually and concurrently pass repeatable tests with documented resource budgets and no duplicate/lost-command ambiguity.

### Phase 7 — Build/update workflows, APK installation, and pairing polish (2–4 person-weeks)

- Desktop wizard checks SDK/ADB/Gradle/device compatibility; builds the signed/unsigned intended variant and shows package/version/hash before installation.
- USB APK installation is an explicit action to a selected ADB serial. Wireless install uses official Android Wireless Debugging pairing where supported (Android 11+); older devices use USB or a clearly documented, user-enabled vendor-supported option.
- QR is used for application peer pairing, not to bypass Android's system ADB authorization dialog.
- Test install, update, uninstall/data-preservation policy, rollback, and failure recovery on Kindle and a modern Android device.

**Exit:** Kindle USB installation works with visible target/package/consent; wireless ADB is explicitly marked unsupported on API 28 unless a separate device-specific test proves otherwise.

### Phase 8 — Production hardening and release (2–5 person-weeks)

- Threat model and security review; dependency/license/SBOM review; signing; reproducible builds; firmware/model provenance; backup/migration; telemetry retention/deletion; accessibility and usability review.
- CI matrix covers Windows desktop, browser, Rust, Kotlin/Android, protocol fixtures, firmware compile, emulators, and offline failure modes. Hardware CI is separately labeled and never substitutes for host CI.
- Establish release channels, version compatibility matrix, support bundle with secret redaction, crash diagnostics with opt-in, and documented rollback.

**Exit:** green release candidate on clean CI, named hardware device matrix, no release claim exceeds actual evidence, and rollback/recovery is demonstrated.

## 8. Acceptance and test matrix

| Area | Automated | Physical acceptance |
|---|---|---|
| Protocol | Golden Rust/Kotlin/Python/C++ fixtures; fuzz invalid frames; schema/property tests; backwards/forward-version cases. | Board accepts current version, rejects unsupported versions, reports actual feature availability. |
| USB | Mock serial, port-in-use, timeout, malformed frame, unplug/replug, cancellation, permission errors. | COM20 desktop path; Kindle direct OTG after unplugging ADB; actual sensor data. |
| BLE | Fake GATT adapter, permission denial/grant, scan cancellation, MTU fragmentation, notification loss. | Android API 28 Kindle and API 31+ device; independent BLE link and concurrent telemetry. |
| Wi-Fi | Mock DNS/connection failure, TLS/pinning errors, network switch, token expiry, reconnection. | Arduino AP/router test; same-LAN and restricted network; verify no unauthenticated control. |
| Telemetry | Sequence gaps, clock skew, stale flag, downsampling preserves extrema, bounded memory/storage, export schema. | Sustained IMU run; confirm plotted values match serial fixture/raw sample, dropped-data visible. |
| Transferd | Pair expiry/replay/revoke/fingerprint mismatch/route loss and backpressure. | Kindle scans or manually enters invite; desktop/mobile route over Wi-Fi and relay as available. |
| MM/CF | Fake authenticated servers, schema mismatch, API timeout, wrong scope, secret redaction, user-decline. | Real owned MM/CF endpoints only after explicit configuration; verify no prompt/telemetry logs contain sensor data. |
| Install | Fake ADB command outcomes, device selection, package/hash confirmation, nonzero exit surfaced. | Kindle API 28 over USB; modern Android wireless-debugging flow. Do not dismiss system/OEM dialogs automatically. |
| UX | Compose/Vite UI tests, keyboard navigation, accessibility checks, responsive and empty/error/loading states. | Kindle portrait/landscape, font scale, touch, low storage/memory; desktop high DPI, keyboard-only. |

### Current device probe

- `adb devices -l`: Kindle `KFTRWI` is authorized over USB.
- `getprop`: Android release `9`, SDK `28`; storage check showed 4.2 GB free and battery at 100%.
- Windows enumerates the Arduino as `COM20`, USB `VID_2341:PID_005E`.
- The initial read-only COM20 open at `921600` succeeded, but no complete line arrived within 1.2 seconds; this was superseded by the later explicit flash and telemetry verification recorded below.
- In the initial Studio UI check, serial discovery selected COM20 and the app opened/closed it at 921600 baud without receiving bytes; this was superseded by the later firmware flash, raw capture, and sustained-plot verification above.
- Firmware builds a non-blocking IMU bring-up loop that emits versioned capability/error/sample JSONL records. The Rust desktop and Android clients parse those records and show bounded IMU trend charts. COM20 hardware capture and Studio plotting are verified; this USB-only profile remains distinct from binary V1 and does not implement BLE/Wi-Fi.
- Superseded 2026-12-06: an uncommitted Wearable tab was prototyped inside MobileAgents (its cleanup waits on the owner). The product is now the Wearables app (`wearables-android/`), which has USB device discovery with the Nano RP2040 VID/PID filter, runtime USB permission, CDC setup at 921600 baud with DTR, strict JSONL decoding, the v1 command channel with X25519/BLAKE2b pairing (shared vectors pass), Keystore-sealed keys, live charts, motion summaries, CSV export, and routers to ModelMistress/MobileAgents/on-device. 36 JVM tests and lint pass; the debug APK was installed and opened on the Kindle (API 28) on 2026-12-06.
- No USB-host connection to the Arduino has been tested on Kindle: ADB still connected the Kindle to the computer while the board remained enumerated as COM20 on that computer. JSONL parsing and chart display are implemented and fixture-tested, but no live sample reached the Android app. BLE/Wi-Fi and device pairing remain unverified. The Android screen is a USB diagnostics milestone, not complete feature parity or production telemetry support.

## 9. Research sources

Official platform references consulted on 2026-12-03 and radio-library sources rechecked on 2026-12-04:

- Android USB host mode and per-device permission: [USB host overview](https://developer.android.com/develop/connectivity/usb/host).
- Android 12+ Bluetooth runtime permissions and legacy-device behavior: [Bluetooth permissions](https://developer.android.com/develop/connectivity/bluetooth/bt-permissions).
- Android Wi-Fi Direct setup and permission requirements: [Wi-Fi Direct](https://developer.android.com/develop/connectivity/wifi/wifi-direct).
- Wireless ADB pairing, QR/code flow, and Android 11+ minimum: [ADB wireless debugging](https://developer.android.com/tools/adb#wireless).
- Adaptive Compose layouts, window size classes, navigation, and multi-pane behavior: [Compose adaptive apps](https://developer.android.com/develop/ui/compose/layouts/adaptive).
- ArduinoBLE 1.3.6 encrypted-characteristic and pairing/bond callbacks: [library source](https://github.com/arduino-libraries/ArduinoBLE/tree/1.3.6), [encrypted battery example](https://github.com/arduino-libraries/ArduinoBLE/blob/1.3.6/examples/Peripheral/EncryptedBatteryMonitor/EncryptedBatteryMonitor.ino). The project currently declares a compatible `^1.3.6` range rather than a lockfile-pinned version.
- WiFiNINA server and TLS-client API surface: [WiFiServer](https://github.com/arduino-libraries/WiFiNINA/blob/master/src/WiFiServer.h), [WiFiSSLClient](https://github.com/arduino-libraries/WiFiNINA/blob/master/src/WiFiSSLClient.h). The inspected library has no `WiFiSSLServer` header; this is a reason to keep device-hosted Wi-Fi control unavailable pending a reviewed design, not proof that no alternate supported stack exists.
- Arduino's current board lifecycle status: [Nano RP2040 Connect](https://docs.arduino.cc/hardware/nano-rp2040-connect/), listed as End of Life.

Repository sources:

- WearableAI baseline and current gaps: [Project audit and roadmap](PROJECT_AUDIT_AND_ROADMAP.md), [design blueprint](ARP2040_Connect_Wearable_AI_Design_Blueprint.md), [firmware source](../arp-2040/firmware/src/main.cpp).
- MobileAgents app contracts and constraints: [README](<X:/Projects/MobileAgents/README.md>), [PLAN](<X:/Projects/MobileAgents/PLAN.md>), [HANDOVER](<X:/Projects/MobileAgents/HANDOVER.md>), [upstream integration plan](<X:/Projects/MobileAgents/docs/UPSTREAM_INTEGRATION.md>).
- ModelMistress desktop/API/Android feature map: [README](<X:/Projects/ModelMistress/README.md>), [desktop guide](<X:/Projects/ModelMistress/docs/desktop.md>), [Android feature map](<X:/Projects/ModelMistress/android/docs/FEATURE_MAP.md>).
- Transferd wire/pairing contract: [README](<X:/Projects/Transferd/README.md>), [protocol](<X:/Projects/Transferd/docs/PROTOCOL.md>), [overlay](<X:/Projects/Transferd/docs/OVERLAY.md>).
- ComputeFabric API/UI and MM integration: [README](<X:/Projects/ComputeFabric/README.md>), [console README](<X:/Projects/ComputeFabric/clients/console/README.md>), [MM integration](<X:/Projects/ComputeFabric/docs/MODELMISTRESS-INTEGRATION.md>).

The cross-repository interfaces and selected dependency pins must be rechecked at implementation time. The plan intentionally does not claim that a design document or an API being present means that its end-to-end integration has been verified.
