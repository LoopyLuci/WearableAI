# Wearables Android app: design

**Status:** Implemented as 0.1.0, 2026-12-06. Decision record: [ADR 0003](adr/0003-wearables-android-app.md).
**Code:** `wearables-android/` (package `com.luci.wearables`, minSdk 26, targetSdk 35, compileSdk 36).

## 1. Goals

- The wearable (Arduino Nano RP2040 Connect running ARP-2040 firmware) has its own Android app, independent of MobileAgents and ModelMistress.
- Everything is done from the app's UI: connect, pair, stream, export, choose routers. No terminal, no config files.
- Smooth on a 2019 Kindle Fire HD 10 (API 28, 2-3 GB RAM) and scales down further; better on stronger devices.
- The device keys never leave the app; routers get only what the owner allows.

## 2. Architecture

```
            ┌───────────────────── Wearables (com.luci.wearables) ─────────────────────┐
 USB OTG    │ usb/UsbCdcPort ─► protocol/JsonlDecoder ─► data/SampleRing, StreamStats    │
 board  ◄──►│        ▲                 │                    │                            │
 2341:005E  │        │ protocol/CommandClient (v1 lines, MAC) ◄─ security/DevicePairingStore│
            │        │                 │                    ▼                            │
            │ service/WearableSession (state flows) ◄─ WearableSessionService (FGS)      │
            │                          │                                                 │
            │ ui/ (Compose: Device · Live · Board · Assist · Settings)                   │
            │                          │                                                 │
            │ router/AssistController ─► RouterRegistry ─┬─► ModelMistressRouter ──HTTP──┼─► 127.0.0.1 (MM server)
            │                                            ├─► MobileAgentsRouter ─Messenger┼─► com.mobileagents (ma-gateway/1)
            │                                            └─► OnDeviceRouter              │
            └────────────────────────────────────────────────────────────────────────────┘
```

| Package | Responsibility |
|---|---|
| `usb` | Find the board (VID 0x2341 / PID 0x005E, plus any CDC-ACM device), request permission, claim the CDC comm + data interfaces, `SET_LINE_CODING` 921600 8N1, `SET_CONTROL_LINE_STATE` DTR+RTS (the firmware only streams and only accepts pairing within a DTR session), chunked bulk writes. |
| `protocol` | `arp2040-jsonl` v1 records (`capabilities`, `imu`, `error`, `resp`, events) with strict validation and the 1024-byte line limit; v1 command lines (≤ 512 bytes, byte-exact so MACs match the firmware); X25519 + BLAKE2b pairing crypto; `CommandClient` with a 3 s per-request timeout and friendly error text. |
| `data` | Bounded sample ring, sequence-gap and rate statistics (uint32 wrap-safe), motion features (still/moving/active, orientation, shocks ≥ 2.5 g), CSV export. |
| `security` | Keystore AES-GCM `SecretBox`, sealed host identity and per-device keys, package signer digests for router pinning. |
| `router` | The router abstraction, the three routers, the registry and the Assist controller. |
| `service` | `WearableSession` owns the link, reader thread, throttled UI ticker and commands; `WearableSessionService` is a `connectedDevice` foreground service so streaming survives the screen turning off, with a Disconnect action in its notification. |
| `settings` | Performance profile, theme, router order and toggles, privacy switches, summary window. |
| `ui` | Material 3 Compose. Navigation rail at ≥ 600 dp (the Kindle in either orientation), bottom bar on phones. |

Dependency injection is hand-wired in `WearablesApp`/`AppContainer` (no Hilt), which keeps the APK and start-up small.

## 3. Router abstraction

```kotlin
interface WearableRouter {
    val id: RouterId                         // ModelMistress, MobileAgents, OnDevice
    suspend fun probe(): RouterStatus        // availability + capabilities + version
    suspend fun handle(request: RouterRequest): RouterResult   // Answer | Failure(retryable)
}
```

- **Discovery:** package visibility through `<queries>` (MM router and app packages, the MM PAIR action, `com.mobileagents`, and MA's gateway bind and access-request actions). Probing is lazy (when Assist opens, on refresh, and before a request) and never on the UI thread.
- **Availability:** `NotInstalled`, `NoApi` (installed but no callable contract), `NeedsPairing`, `SignerMismatch`, `Unreachable`, `Ready`. Each maps to one plain sentence and, where possible, one button (Pair, Open ModelMistress, Open MobileAgents).
- **Capability negotiation:** `Insight` (answer a question from a summary) and `AgentTask` (hand to an agent). MM offers `Insight` once `/v1/health` reports at least one model and `/mm/v1/capabilities` accepts the key; MA advertises its capabilities in the HELLO reply. The on-device router offers `Insight` only.
- **Selection and fallback:** `RouterRegistry` walks the owner's order (default ModelMistress → MobileAgents, then On this tablet), skips disabled or incapable routers, and falls through on a non-ready status or a retryable failure. The answer shows which router answered and the trail of attempts. On this tablet is always last and always answers, so Assist never dead-ends.
- **Security:**
  - ModelMistress: pairing only through MM's own owner-approved PAIR activity, launched with `setPackage("com.modelmistress.router")`. The result is accepted only if the base URL is a loopback origin (`127.0.0.1`/`localhost`, http) and the key matches `[A-Za-z0-9_-]{16,256}`. The key is sealed with the Keystore. The router package's signing certificate digest is pinned on first pairing; a different signer later blocks use until the owner re-pairs. Cleartext is allowed only to loopback (network security config). A 401 sets `NeedsPairing`.
  - MobileAgents: explicit `setPackage` bind; MA identifies the caller by Binder UID and signing certificate and requires the owner's Allow on its own screen (opened from Wearables' **Allow in MobileAgents** button); Wearables pins MA's signer on the first `allowed` HELLO. Only generic fields are sent (`client`, `kind: ask`, `prompt`, `system`).
  - Routers never get device keys, never send commands to the board, and receive only the motion summary unless "Share raw samples" is on (then the last 100 samples as CSV, capped at 6 KB).
- **Contracts:** MM's is existing; MA's is implemented on MA's `feat/agent-gateway` branch (ADR-014), summarized in [proposals/mobileagents-agent-gateway.md](proposals/mobileagents-agent-gateway.md); optional MM improvements in [proposals/modelmistress-router-additions.md](proposals/modelmistress-router-additions.md).

## 4. Data flow

1. Attach: Android matches `usb_device_filter` (2341:005E) and offers Wearables; the attach intent starts an auto-connect. Otherwise the Device screen lists devices and asks for permission.
2. Connect: claim interfaces, line coding, DTR/RTS. The reader thread splits lines, decodes strictly, and pushes samples into the ring and stats; responses and events go to `CommandClient`. Malformed lines are counted, not fatal.
3. UI: a ticker at the profile's frame rate (5/10/20 fps) publishes an immutable snapshot (latest sample, rate, gaps, downsampled chart series). Charts never read the ring directly.
4. Commands (when `capabilities.commands == 1`): `info` and `status` on connect; pairing (`pair_begin` → comparison code shown on both sides → `pair_confirm` MAC'd with the derived key); authenticated `set_stream`, `set_confirm_mode`, `unpair`, `reset_pairings`/`reset_confirm`, each MAC'd with a fresh nonce.
5. Assist: the controller builds a `RouterRequest` (question, motion summary over the chosen window, device/firmware, optional raw CSV) and asks the registry. Optional: a shock ≥ 2.5 g auto-forwards at most once per 30 s.
6. Export: the last N samples as CSV through a `FileProvider` share sheet; nothing is sent until the owner picks a destination.
7. Disconnect/detach: the session releases the interfaces, the reader stops, the service drops out of the foreground.

## 5. UX screens

| Screen | Contents |
|---|---|
| Device | Link status pill with one primary action (Allow USB access, Connect, Check again, Disconnect), board identity (firmware, IMU, rates, command support), pairing summary, recent events, "Ask about this". |
| Live | Rate, gaps and sample tiles; accelerometer and gyroscope line charts (Canvas, downsampled to the profile's point budget); current values; Export recent samples (CSV). |
| Board | Pairing with the 6-digit comparison code and Confirm/Cancel, Unpair, Forget on this tablet; streaming on/off and rate chips (5/10/20/50 Hz); strict mode; Clear all pairings (with the strict-mode face-down note). Disabled with a reason until paired or if the firmware lacks commands. |
| Assist | Router cards with status and one action each; a question box; Ask and "Hand to an agent"; answers with the router that answered and the attempt trail. |
| Settings | Connection (connect automatically, keep the screen on), performance profile (Auto, Lite, Balanced, Smooth), routers (order and switches), privacy (share raw samples, forward impacts automatically), appearance (System/Dark/Light), this tablet's identity (rotate), About. |

## 6. Performance on weak hardware

| Profile | Ring | Chart points | UI fps | Chosen automatically when |
|---|---|---|---|---|
| Lite | 600 samples | 150 | 5 | low-RAM device or < 3 GB (the Kindle KFTRWI) |
| Balanced | 1,500 | 300 | 10 | 3-6 GB |
| Smooth | 3,000 | 500 | 20 | ≥ 6 GB |

Parsing runs on the reader thread with no per-sample allocation beyond the record; the UI receives at most one snapshot per frame. Measured on the Kindle: about 105 MB PSS idle in the app, empty crash buffer.

## 7. Testing

- JVM unit tests (36): pairing crypto and command MACs against `arp-2040/tests/vectors/command_protocol_v1.json`; byte-exact command lines; strict decoder cases; a firmware model (`FakeBoard`) for pairing, authenticated commands, replay and unauthorized cases; motion features and stream statistics; router registry ordering, fallback, MM pairing validation, MA gateway states.
- `lintDebug` with `abortOnError`.
- CI: `android-wearables` job (unit tests, lint, debug APK).
- On device: installed and launched on the Kindle (API 28). Not yet run against the board over OTG; see `docs/KINDLE_OTG_TEST.md`.
