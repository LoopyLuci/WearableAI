# WearableAI Implementation Handoff

**Last updated:** 2026-12-04, about 1:10 PM ET (America/New_York)

## Status

The ModelMistress Models screen in ARP-2040 Studio is now **validated end to end in the native app**. The remaining acceptance work below is unchanged and still open. Nothing here means the broader WearableAI request is finished. The audit roadmap (`docs/PROJECT_AUDIT_AND_ROADMAP.md`) remains the acceptance register.

## Completed in this slice: Models screen validation and fixes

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

## Runtime state at handoff

- The ARP-2040 Studio debug app (`src-tauri\target\debug\app.exe`) is running **without** remote debugging, on the Vite dev URL. The Vite dev server is still listening on `127.0.0.1:5173` (node process started 12:51 PM ET). Re-discover processes and ports before starting another server.
- ModelMistress hub: `http://127.0.0.1:7871`. **No models are loaded.** The validation unloaded Bonsai-1.7B-Q2_K, and the hub had already idle-unloaded the model from the earlier session.
- To repeat in-app automation: launch `app.exe` with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` (loopback only), then drive the page with CDP. Relaunch without the variable afterwards.
- The user-shared browser page at `http://127.0.0.1:4173/` is separate from Studio.

## Commits and worktree caution

This session committed only the `arp-2040-studio/` tree and the docs/CHANGELOG (see `git log`). The Studio commit includes the earlier session's previously uncommitted Studio work (`device_tools.rs`, `integrations.rs`, `protocol.rs`, `serial.rs`, README, and others), because it is one coherent tree that builds and tests together. Nothing has been pushed.

These are still **uncommitted, with ownership and intent unconfirmed**. Preserve them, and do not reset, clean, or reformat them: `.github/workflows/ci.yml`, `.gitignore`, `arduino-dashboard/*`, `arduino-mcp-toolkit/*`, `arp-2040/*` (firmware, protocol spec, CMake/Makefile, model binaries, tests), and `docs/ARP2040_Connect_100Year_Build_Plan.md`. The related `X:\Projects\MobileAgents`, `X:\Projects\Transferd`, and `X:\Projects\ComputeFabric` worktrees also contain unrelated dirty changes. Preserve those too.

## Remaining requested acceptance work (priority order)

1. **Hosted CI baseline.** The last visible CI run (2026-08-15) failed. Get a fresh green run once the remaining uncommitted firmware/dashboard/toolkit changes are reviewed and committed. Pushing needs the user's go-ahead.
2. **Arduino-side MCP is not implemented.** The existing MCP is host-side. Design a bounded, versioned device command protocol that does not corrupt or ambiguously share the USB JSONL telemetry stream, then review and test it before any flashing.
3. **ComputeFabric remains status/catalog-only in Studio.** Build typed, bounded workflows (job submit/cancel first) with explicit authorization and confirmation. Do not call the operation catalog generically.
4. **Transferd remains status-only in Studio.** Invites, peer pairing, transfers, and settings are not integrated.
5. **Secure radio pairing is not implemented.** BLE and Wi-Fi stay fail-closed. Decisions needed: authenticated identity, encrypted bond persistence, provisioning, revocation, recovery, NINA firmware behavior, and UX. WiFiNINA exposes no TLS server.
6. **Kindle OTG is not hardware-verified.** This needs an OTG adapter/hub and a physical cable test (the Kindle KFTRWI is on ADB; the Arduino is on COM20).
7. **Desktop/Android/web parity is incomplete.** Browser preview is UI-only. Android radio clients are unimplemented.
8. **Production readiness.** The Nano RP2040 Connect is End of Life. Lifecycle, production target, on-device runtime, secure updates, storage, release CI, and soak/recovery criteria are still open.

## Needs the user

- Review and commit (or discard) the older uncommitted firmware/dashboard/toolkit/CI changes. Their ownership is unconfirmed.
- Decide whether to push `main` to `origin` and run hosted CI.
- Hardware: an OTG adapter/hub for the Kindle test. Decisions on the radio pairing model.
