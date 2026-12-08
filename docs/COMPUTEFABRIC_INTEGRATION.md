# ComputeFabric integration

How the ARP-2040 board and its apps connect to ComputeFabric (CF) and its home layer (HIOTAE). Nothing here
changes the board: it still has no wireless path (ADR 0002 keeps its radios off), so every route goes through a USB
host. Everything below is optional and off by default.

Status: the Wearables phone link, Studio's CF client calls, the toolkit/dashboard/validator fixes and the hardware CI
job are in this repository. The HIOTAE `wearable` platform and its `wearable.report` operation live in ComputeFabric
(`hiotae-devices`); this repository only calls them. Until a node runs a CF version that has them, the phone link
reports "unknown op" and Studio lists no wearable devices.

## The HIOTAE `wearable` platform

A board plugged into any CF node by USB is a device of the `wearable` platform. The node speaks the board's command
protocol 0.4.x (`status`, `set_stream`, `cal_get`, `cal_set`) and the `arp2040-jsonl` telemetry itself, with no
third-party library. Only summarised entities go to the home and the store; raw IMU samples stay on the host.

| Entity | Kind | From |
|---|---|---|
| accelerometer and gyro means, stream rate | `sensor` | the summary window |
| motion (`still`, `moving`, `active`), face-down | `binary_sensor` | the summary window |
| tap or gesture | `event` | board events |
| recalibrate | `button` | `cal_get`/`cal_set` |
| stream rate | `select` | `set_stream` |

Pairing uses the board's X25519 pairing. The node keeps its pairing record in its state folder and never prints it.
Confirmation stays on the host unless the board is in strict mode (face-down). A node that sees USB `2341:005E` lists
the board as a found device, "ARP-2040 wearable", and adopting it runs the pairing.

## Phone report (Wearables app)

A board on the phone's USB port can also be a home device, through the phone. In Settings, **ComputeFabric link**:

1. Paste a ComputeFabric pairing link (`cfpair://v1?...`) from the CF app or a node's pairing screen and press Pair.
   The app pairs as a CF client the way the CF phone app does: it signs the invite with its own Ed25519 key and trusts
   only the node certificate whose SHA-256 key pin is in the link. The token is stored sealed with the Android
   Keystore. Only the link flow is offered; typed codes are not.
2. Turn on **Report to ComputeFabric**. While a board is connected and streaming, the app posts, every 5 seconds,
   op `wearable.report`:

```json
{"device":"arp2040-1a2b3c4d","entities":[
  {"key":"motion","state":"still","attrs":{"window_ms":10000,"samples":200,"board":"nano_rp2040_connect"}},
  {"key":"orientation","state":"faceup","attrs":{}},
  {"key":"accel_mean","state":"1.001","attrs":{"unit":"g","std":"0.004","peak":"1.020"}},
  {"key":"gyro_mean","state":"0.4","attrs":{"unit":"°/s","peak":"1.1"}},
  {"key":"shocks","state":"0","attrs":{"window_ms":10000}},
  {"key":"stream_rate","state":"20.0","attrs":{"unit":"Hz"}}]}
```

The device id comes from the app's public key, so it names no person or place. Nothing is sent when the toggle is
off, no node is paired, or no board is streaming, and no values are invented. Forget this node removes the saved
link; revoke the token on the node to cut it off for good.

## Studio

Studio's ComputeFabric client keeps its confirmation step for every change. New in this release:

- **Wearables read-out** (`compute_fabric_wearables`): `devices.list` filtered to the `wearable` platform, then
  `home.states` for those devices' entities. Read-only.
- **Publish firmware** (`compute_fabric_prepare_publish_firmware`, then confirm): stores the bundled firmware image
  as a CF artifact with `artifacts.put`. Studio checks the image against `firmware/manifest.json` (sha256 and size)
  first and verifies the stored size afterwards. Publishing only stores bytes; **flashing stays in Studio** (picotool),
  never in CF.

These are backend commands for now; a Studio screen for them is a follow-up.

## Tools and CI

- The MCP toolkit's `crypto_status`, `sign_firmware`, `ota_update`, `rollback`, `federated_update`, `mesh_status` and `mesh_add_peer`
  return `{"status":"unsupported", ...}` ("not implemented on this firmware") instead of invented state. CF access
  from agents goes through the CF MCP, not a second client here.
- The dashboard now requires an access token on every `/api` route and on `/ws` (generated on first start, kept in the user data folder, loopback-only as before). Studio seals its X25519 host identity and pairing keys with Windows DPAPI instead of plain JSON (old plaintext files are migrated and deleted).
- The dashboard parses `arp2040-jsonl` v1 (capabilities, imu, resp, event) and sends only unauthenticated command-channel
  ops (`ping`, `info`, `status`, `challenge`, `cal_get`); the old text parser is the fallback.
- `arp-2040/tests/hardware/validate_command_channel.py` accepts firmware 0.2.x to 0.4.x.
- `.github/workflows/hardware.yml` runs the validator on the AutoRunners pool (`self-hosted`, `autorunners`,
  `wearable-hw`), manually or on push to main. The runner needs Python and the board on USB. `arp-2040/scripts/find_board.py`
  looks for USB `2341:005E`; with no board the job reports that and skips the hardware steps.
