# ARP-2040 radio session, version 1

Firmware 0.5.0 adds Bluetooth LE and Wi-Fi (station mode) next to USB. Nothing over the air is trusted until it has proven the pairing key,
and nothing is sent in the clear after that. The command channel itself is the one in `command-protocol.md`; this page is the layer under it.

## What is allowed on each link

| | USB | BLE | Wi-Fi (TCP) |
|---|---|---|---|
| `info`, `ping` | yes | yes, plain or in a session | yes, plain or in a session |
| Start pairing (`pair_begin`, `pair_confirm`, `pair_cancel`) | yes | only after a face-down hold opened the pairing window | **never** |
| `wifi_set`, `wifi_clear` | yes (MAC) | yes, in a session only | **never** (a network session may not change the network) |
| `reset_pairings`, `reset_confirm`, `set_confirm_mode` | yes | **never** | **never** |
| Everything else (stream, calibration, `unpair`, `wifi_status`, `radio_set`) | challenge and MAC | session | session |

An unpaired radio peer can only run `info`, `ping` and the pairing ops. There is no unauthenticated over-the-air control.

## Pairing over BLE

The board has no display, so the only out-of-band proof is physical: hold the board face down for 1.5 s. That opens a 60 s pairing window.
`pair_begin` uses up the window, and `pair_confirm` needs a fresh hold. Without a window the board answers `pair_window_closed`.
The 6-digit comparison code is still computed and shown by the app, but with no display on the board there is nothing to compare it with, so
BLE pairing is only as strong as "nobody malicious is within radio range while the owner holds the board face down". Pair over USB when that
matters. After a pairing on a plain BLE link the app reconnects and opens a session.

## Frames

A link is a byte stream of frames: `len:u16le | type:u8 | payload`, where `len` counts the type byte and the payload (1 to 900).
Over BLE the stream is cut into 20-byte writes (RX) and notifications (TX); over TCP it is sent as is.

| type | name | payload |
|---|---|---|
| 0x01 | PLAIN | one JSON command line (unpaired peers; `info` and pairing only) |
| 0x10 | HELLO | host public key (32) and client nonce (16) |
| 0x11 | CHALLENGE | device nonce (16) and device proof (32) |
| 0x12 | AUTH | host proof (32) |
| 0x13 | REJECT | reason: 1 not paired, 2 bad proof, 3 bad frame |
| 0x20 | DATA | counter `u32le`, ChaCha20-Poly1305 ciphertext, 16-byte tag |

## Handshake

1. The host sends HELLO. If the board holds no pairing for that host key it answers REJECT 1 (for example after a restart, because pairings are in RAM).
2. The board answers CHALLENGE: its nonce and `device_proof = BLAKE2b-256(key = K, "arp2040-radio-dev-v1\n" ‖ host_pub ‖ device_pub ‖ client_nonce ‖ device_nonce)`.
   The host checks it first, so a board that does not hold the key is refused before the host reveals anything.
3. The host sends AUTH with `host_proof`, the same construction with the label `"arp2040-radio-host-v1\n"`. A wrong proof is REJECT 2 and the link is closed.
4. Both sides derive one key per direction: `BLAKE2b-256(key = K, "arp2040-radio-c2d-v1\n" or "arp2040-radio-d2c-v1\n" ‖ client_nonce ‖ device_nonce)`.
5. The board's first DATA frame is the event `{"type":"event","event":"session_open"}`. Hosts treat it as the confirmation.

`K` is the 32-byte pairing key from `command-protocol.md`. The handshake must finish within 10 s.

## DATA frames

The nonce is the counter as 4 little-endian bytes followed by 8 zero bytes. The additional data is the type byte and the 4 counter bytes.
Each direction has its own key and its own counter, which must advance by exactly one. A bad tag, a repeated or skipped counter, or a
plaintext frame on a secure link ends the link. A session that is quiet for too long is dropped by the board. Commands carry no challenge or
MAC inside a session, because the session already authenticates every byte; over USB nothing changes.

The wire format is pinned by `arp-2040/tests/vectors/radio_session_v1.json`, checked by the firmware host tests, ComputeFabric (Rust) and the Wearables app (Kotlin).

## Fixed identifiers

| What | Value |
|---|---|
| BLE service | `e8560fd5-873b-40ef-964d-f29db32adaf9` |
| RX characteristic (write, with response) | `3a4f6e42-1be9-4c58-ac5a-53020a7b252f` |
| TX characteristic (notify) | `816ad432-1f57-4a6c-be31-cc30780eb0e3` |
| BLE local name | `WAI-` and the last 8 characters of the board id |
| TCP port | 47200 |
| mDNS | `_wearableai._tcp.local`, TXT `id=<board id>`, `v=1`, `proto=arp-radio1` |
| Board id | the USB serial number: 16 uppercase hex characters |

## Wi-Fi

`wifi_set {ssid, psk}` stores one station network (SSID 1 to 32 bytes; the key is 8 to 63 printable ASCII characters or 64 hex digits; open networks are refused).
`wifi_clear` forgets it. `wifi_status` reports `configured`, `ssid`, `state`, `ip`, `rssi`. The key is never echoed, logged or counted.
**The key is stored in flash in plain text** (the settings sector, record v3): anyone with physical access and a debug probe can read it, and
`Firmware → Clear device settings` erases it. `radio_set {mode}` picks `auto`, `ble` or `wifi`.

## One radio, two stacks

The NINA-W102 cannot run BLE and Wi-Fi at the same time: the stock libraries reset the module into one mode or the other. The firmware time-shares
it (`radio` in `info` says which is active). With no Wi-Fi settings it stays on BLE. In `auto` with settings, Wi-Fi gets 45 s (20 s while it is
not associated) and BLE 20 s; a connected peer is never cut off when a slice ends, and `auto` does not rotate while a USB host is connected
because every switch resets the module for about a second. Expect a BLE connect to wait for a BLE slice.

## What has not been tried on a board

Host tests and a PlatformIO build cover the protocol and the firmware logic. Not yet exercised on hardware: BLE advertising and GATT bring-up on
the NINA, Wi-Fi association and the TCP server, mDNS on the NINA's multicast, mode switching under load, real BLE MTU and throughput, persistence
of settings v3 across power cycles, and every ComputeFabric and Android radio path against a real board.
