# ADR 0003: The wearable gets its own Android app, "Wearables"; MobileAgents and ModelMistress are routers

**Status:** Accepted, 2026-12-06
**Supersedes:** the Android-host decision in `docs/WEARABLE_CONTROL_PLANE_DESIGN.md` §1 and §3 ("add a Wearable feature to MobileAgents; do not fork").

## Context

The control-plane design (2026-12-03) made MobileAgents (MA) the Android host for the wearable. A Wearable screen was prototyped in MA's working tree (uncommitted). The owner has since said that MA has nothing to do with the wearable except that the wearable may *use* it, and that the wearable needs its own custom Android Kotlin app, "Wearables", that can use MA and ModelMistress (MM) as routers.

Facts that shape the decision (read from the MA and MM sources on 2026-12-06; neither repository was changed):

- **MM** ships a separate router app, `com.modelmistress.router`, with an exported `PairActivity` (action `com.modelmistress.router.action.PAIR`). After the owner taps Allow it returns `extra.BASE_URL` (a loopback origin, default port 8080) and `extra.API_KEY`; on deny, `RESULT_CANCELED`. The server speaks an OpenAI-style HTTP API (`/v1/health` without auth, `/v1/models`, `/v1/chat/completions` with a bearer key, plus `/mm/v1/*`). The serving component is not exported, there is no AIDL, and no other app can start the server.
- **MA** (`com.mobileagents`) exports only its launcher activity. It has no service, provider, AIDL or local server that another app could call. It already *consumes* MM's PAIR flow.

## Decision

1. **A separate app.** `wearables-android/` in this repository, package `com.luci.wearables`, Kotlin + Jetpack Compose. It alone owns the USB-host link to the board, the `arp2040-jsonl` decoder, the v1 command channel and pairing, the device keys, telemetry retention and export.
2. **MA gets no wearable code.** The prototype files in MA's working tree are superseded; removing them is the owner's call.
3. **Routers, not hosts.** Wearables sends *questions about the wearable data* to a router and shows the answer. A router is selected by a registry: owner-chosen priority order, per-router on/off, capability match, automatic fallthrough, and an on-device fallback that always answers. Routers never receive device keys and never talk to the board.
   - **ModelMistress:** uses MM's existing, owner-approved PAIR activity and `POST /v1/chat/completions` on loopback only. The router package's signer is pinned on first use.
   - **MobileAgents:** uses a *proposed* contract, `ma-gateway/1` (`docs/proposals/mobileagents-agent-gateway.md`). Until MA ships it, Wearables shows MA as "No API yet" and falls through. The client side is implemented and unit-tested, so no Wearables release is needed when MA adds it.
   - **On this tablet:** a deterministic summary of the motion features; no network, always available.
4. **Privacy default:** only a derived motion summary leaves Wearables. Raw samples (the last 100) are sent only if the owner turns on "Share raw samples".
5. **minSdk 26** (Kindle Fire HD 10 2019+ is API 28): adaptive icons, notification channels, and `java.time` without desugaring. Android Keystore AES-GCM (API 23+) seals keys; BouncyCastle provides X25519 and BLAKE2b identically on every API level.

## Consequences

- One more app to build and install; Studio's Kindle tab builds, installs and opens it, and CI builds it (`android-wearables`).
- The board protocol has three clients (Studio, Wearables, the firmware tests), all held to `arp-2040/tests/vectors/command_protocol_v1.json`.
- MA and MM evolve independently. Wearables depends only on MM's documented PAIR + HTTP contract and on MA's future gateway; both are probed at runtime and degrade to a clear status ("Not installed", "No API yet", "Allow Wearables in …", "Signed by a different key").
- MM has no exported way for another app to start its server and no key-rotation signal; Wearables handles both by showing "Open ModelMistress" and re-pairing on 401. A small proposal for MM is in `docs/proposals/modelmistress-router-additions.md`.
