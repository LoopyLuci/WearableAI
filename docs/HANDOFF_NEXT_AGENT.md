# WearableAI Implementation Handoff

**Last updated:** 2026-12-04, about 6:00 PM ET (America/New_York)

## Status

The requested backlog (items 0-7) was worked through in order, in small slices. Each slice was tested, committed, and pushed to `origin/main` with a normal push. What remains is mostly **user steps**: flashing and validating on hardware, running the Kindle OTG test, running TransferDaemon live, and deciding on a production board. `docs/PROJECT_AUDIT_AND_ROADMAP.md` remains the acceptance register, and `docs/PARITY_AND_PRODUCTION_READINESS.md` holds the current parity matrix and readiness plan.

## Outcome by item

| # | Item | Outcome |
|---|---|---|
| 0a | Branch protection | Classic protection on `main`: 4 required contexts (test-dashboard, test-mcp-toolkit, test-arp2040-unit, test-arp2040-integration), strict, 1 approving review, admins not enforced. All 4 jobs still exist, so **nothing was changed**. Making build-studio, build-firmware or test-mcp-toolkit-windows required is the owner's choice. |
| 0b | Model binaries rewritten | **Fixed** (`f275453`). The dashboard TinyML tests wrote to `arp-2040/models`. `ARP2040_MODELS_DIR` plus `arduino-dashboard/tests/conftest.py` now redirect them to a temp dir, and a regression test guards this. The committed binaries were restored. |
| 1 | Device command channel | **Implemented, host-tested, flashed and hardware-validated except the face-down pairing steps (see "Hardware validation").** Spec: `arp-2040/docs/docs/command-protocol.md`. Decisions: ADR `docs/adr/0001`. Firmware 0.2.0, Studio Devices panel, MCP `device_query` (read-only), Python simulator, and shared vectors checked in C++, Python and Rust. |
| 2 | ComputeFabric | **Implemented.** Typed echo/sleep single-task submit, plus cancel. Both prepare natively and need a single-use, 2-minute confirmation. Validated against the local `cfd` on `127.0.0.1:7878` (submit, then cancel of a running job `job-a242d011839bd6e9ab0c1c1cab`). |
| 3 | Transferd | **Implemented against TransferDaemon's control hub, with mock-hub tests.** Contacts and safety numbers, `tdov2:` invites, removal, and send/cancel. Not run live: the daemon was not running (stale `control.json`). Transferd's GUI-node control remains a documented gap. See `docs/TRANSFERD_INTEGRATION.md`. |
| 4 | Secure pairing defaults | ADR `docs/adr/0002` sets **user-changeable defaults**: per-device X25519 keys, physical-gesture out-of-band confirmation plus a verified 6-digit code, up to 4 RAM-only pairings, unpair, gesture-gated reset that rotates identity, and **radios off**. |
| 5 | Kindle OTG | Kindle on ADB (KFTRWI, API 28, USB host = true, dual-role port). Nothing is on OTG, and MobileAgents is not installed. **Prepared** `docs/KINDLE_OTG_TEST.md` and `arp-2040-studio/tools/kindle-otg-check.ps1` (read-only preflight/collect). |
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

- Studio (release build, normal mode) is running and not connected to COM20. No Vite server is running.
- The board runs firmware 0.2.0 at 20 Hz with no pairings (RAM only; a power cycle also clears them).
- ModelMistress hub ``127.0.0.1:7871``: no models loaded. ComputeFabric ``cfd`` on ``127.0.0.1:7878``. TransferDaemon is not running.
- Scratch, backups and flash images: ``C:\Users\limpi\wai-shots\``.

## Worktree caution

`X:\Projects\MobileAgents`, `X:\Projects\Transferd` (including the uncommitted Studio status bridge) and `X:\Projects\ComputeFabric` contain unrelated dirty changes. Preserve them; nothing was written there in this session. `X:\Projects\TransferDaemon` refuses git commands ("dubious ownership"). The global `safe.directory` was not changed.

## Needs the user

1. **Finish hardware validation (face-down pairing):** see "Hardware validation" above. Firmware 0.2.0 is already flashed.
2. **Kindle OTG:** install MobileAgents on the Kindle, get a USB-C OTG adapter, and follow `docs/KINDLE_OTG_TEST.md`.
3. **TransferDaemon live run:** start the daemon, then use Studio → Integrations → TransferDaemon (pairing between two machines).
4. **Decisions:**
   - The production board (EOL risk; candidates are in the parity doc).
   - Whether to accept or adjust the ADR 0002 defaults.
   - Whether to add the newer CI jobs as required checks.
   - Whether to extend the Transferd GUI bridge (another repo).

## Next engineering steps

- Studio key storage with DPAPI/Keychain. Then device flash persistence for pairings, after hardware validation.
- Read-only command channel in MobileAgents, using the shared vectors.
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


