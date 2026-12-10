# WearableAI Studio

WearableAI Studio is the Tauri desktop client for USB diagnostics, telemetry, firmware builds, and connected-device test
workflows for the ARP-2040 and other supported IoT boards (for example the Wio Terminal). Browser preview is UI-only; serial, ADB, and local integration commands require the native desktop app.

## Naming

The app is **WearableAI Studio** (product name, window title, installer names). Its bundle identifier stays
`com.luci.arp2040.studio` on purpose: changing it would orphan the stored settings, DPAPI-sealed keys and
localStorage of existing installs. The deep-link scheme is `wearableai://open/<screen>`.

The **Mobile** screen manages phones, tablets and e-readers over ADB (a Kindle Fire is one device kind). Its old name
was Kindle; `wearableai://open/kindle` is still accepted and opens Mobile.

## Run and build

Install Node.js, Rust, the Tauri system prerequisites, and the Tauri CLI (`cargo install tauri-cli`). From this folder:

```powershell
npm ci
npm run tauri:dev
npm run tauri:build
```

The Tauri development URL is pinned to Vite's port `5173`.

## Protocol integrations

The **Protocols** screen discovers the local ModelMistress hub through `MODELMISTRESS_URL` and `MODELMISTRESS_TOKEN`, or
through `%LOCALAPPDATA%\ModelMistress\control.json` (or `MM_HOME\control.json`). The native backend rejects non-loopback
URLs and redirects, and keeps the hub token out of the webview. Its status and smoke-check actions use ModelMistress's
authenticated `/v1/protocols` API, which exercises the hub's MCP, CLI, HTTP API, ACP, and A2A handlers. These are local
integration checks, not a claim of remote-agent interoperability certification.

The **Models** screen reads the authenticated `GET /v1/models` catalog and displays each model's id, source, reported
loaded state, and input modalities. For reported text models, it can request a memory plan and explicitly load only
when the hub reports an unconditional fit; it never unloads another model automatically. Unload requires confirmation.
Inference uses the authenticated local chat endpoint, limits prompts to 32,000 bytes and generated output to 256 tokens,
and keeps prompt/response data in the current UI session only. Catalog, plan, and unload requests time out after 20 s;
load and inference time out after 300 s so slower hosts can finish. The screen shows the catalog's age because the hub
may unload idle models, and it resynchronizes the catalog after a failed action. Model files and the hub token are not exposed to the
webview. These model controls require the native desktop app; browser preview remains UI-only.

To probe the public A2A HTTP and external ACP stdio wire protocols against the running hub, run
`.\tools\protocol-interoperability-smoke.ps1` from this folder. It reads the local control token without printing it,
requires loopback, and does not generate model output. Add `-RunChat` only after a model is loaded to exercise streamed
ACP prompts and A2A `SendMessage` end to end.

## ComputeFabric jobs

The ComputeFabric screen can submit and cancel jobs. Submissions are typed, single-task jobs using the built-in `echo` or `sleep` operation only, with bounded text, duration, priority, timeout and attempts. Program (`exec`) and WebAssembly tasks are never sent. The native backend prepares each submit or cancel and returns a summary with the exact request. The action is sent only when you confirm it, using a single-use confirmation id that expires after two minutes and is bound to the endpoint and request. `CF_TOKEN` is used when set, and the endpoint must be loopback or local.

## TransferDaemon

The Integrations screen's TransferDaemon panel talks to the daemon's local control hub (`127.0.0.1:50060`). It finds the hub through `control.json` in the TransferDaemon data folder, or through `TRANSFERD_CONTROL_URL` and `TRANSFERD_CONTROL_TOKEN`, and refuses non-loopback hubs. The panel shows this identity's public key, contacts and transfers. It can add a contact by public key and show safety numbers, create or accept `tdov2:` overlay invites, remove contacts, and send or cancel files. Each change runs only after you confirm it. See `../docs/TRANSFERD_INTEGRATION.md` for what is not covered yet.

## Device commands

When connected firmware advertises `"commands":1` (firmware 0.2.0 and later), the **Devices** tab shows a command panel. Ping, Device info and Device status are read-only. Pairing exchanges X25519 keys over USB. Studio checks the device's 6-digit comparison code, and the board must be held face down for 1.5 s to confirm. Once paired, stream changes and unpairing are authenticated with a single-use challenge and a MAC. Every state-changing action asks for confirmation first. The host identity and pairing keys are stored in the app data folder as `device-host-identity.json` and `device-pairings.json` (not yet protected by OS key storage). The specification is in `../arp-2040/docs/docs/command-protocol.md`.

## Ecosystem integrations

The **Integrations** screen includes a read-only ComputeFabric overview. It calls `POST /api/v1/status`,
`POST /api/v1/resources.get`, and `POST /api/v1/jobs.list` on the configured loopback HTTP endpoint (default
`http://127.0.0.1:7878`), refuses remote URLs and redirects, and projects node/peer state, resource capacity and
live CPU/memory metrics, owned-job summaries, and the Transferd overlay summary. The native backend returns only
the fields needed by the UI. If the local daemon requires a token, it can read `CF_TOKEN`; credentials are never
returned to the webview. Studio does not yet expose ComputeFabric job mutations, pairing, artifacts, or settings.

The same screen can load `GET /api/v1/ops` as a capability catalog. It displays operation names, descriptions, and
the server's read-only/state-changing classification; it does not execute catalog entries or treat advertised
mutations as implemented Studio controls.

The standalone Transferd GUI can optionally expose an authenticated, read-only status bridge from **System → Settings**.
Studio reads its per-run control file in the native backend and displays node, peer, and route telemetry; the bridge is
disabled by default and exposes no pairing, transfer, debug, or settings controls. ComputeFabric-reported Transferd
overlay status remains a separate source of information. The ModelMistress protocol workflow and MobileAgents
device-test workflow are documented above and under Device and test workflows respectively.

## Device and test workflows

- **Devices** lists supported USB serial ports and opens the `arp2040-jsonl` telemetry profile read-only.
- **CLI** runs fixed `arduino-cli board list` and `adb devices -l` diagnostics and reports connected Android device
  model/version information. It does not expose arbitrary shell commands.
- **CLI** can run the MobileAgents connected instrumentation suite against an explicitly selected ADB device. Select
  the MobileAgents folder containing `gradlew.bat` and `.build/local-ci-isolation.gradle`; the invocation is fixed,
  offline, and does not flash the Arduino.
- **Build** compiles the configured PlatformIO project for `nanorp2040connect`; it does not upload firmware.
- **Settings** persists the preferred serial port, baud rate, bounded IMU sample retention, project folders, local
  ComputeFabric endpoint, optional Transferd control-file path, and pane sizes in the app profile. API tokens are not
  stored in Studio settings.

Bluetooth LE and Wi-Fi remain unavailable until secure device services and pairing are implemented and verified.

The standalone `arp-2040-mcp` process is a host-side MCP server, not an MCP server running on the Arduino. It currently
exposes only real USB device enumeration and firmware builds; flashing, telemetry streaming, and GUI actions are not
advertised until they have working implementations and safe device-backed tests.
