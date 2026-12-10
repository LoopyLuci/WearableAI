# ADR 0002: Secure pairing and radio defaults (user-changeable)

- **Status:** Accepted as **defaults**, 2026-12-04; out-of-band confirmation revised 2026-12-04 at the owner's request (firmware 0.3.0). These defaults were chosen without explicit product decisions from the owner, and the owner can change any of them.
- **Context:** BLE and Wi-Fi must not be enabled without authenticated, encrypted pairing. The board has no display or button. The NINA-W102's WiFiNINA/ArduinoBLE stack provides no TLS server and no exposed LE Secure Connections bonding control.

## Defaults chosen

| Topic | Default | How to change |
|---|---|---|
| Identity | Per-device X25519 keypair generated on the board; per-installation X25519 host keypair in Studio | ADR amendment and protocol `v` bump |
| Key agreement | X25519 → BLAKE2b-256 KDF bound to both public keys | Same |
| Out-of-band confirmation | **Studio confirmation over USB** (default): the user confirms in Studio, and the board accepts it only over USB in the same USB session that requested it. **Strict mode** (opt-in, stored on the board) also requires the face-down hold (1.5 s). Studio always verifies the 6-digit comparison code. Radio clients with a screen must also compare the code | Settings → Board pairing security in Studio (`set_confirm_mode`, needs a pairing); Firmware → Clear device settings returns to the default; constants `PAIR_GESTURE_MS` / `FACE_DOWN_Z_G` |
| Pairing channel | **USB only.** Pairing over a radio is not allowed | Requires an encrypted radio transport first |
| Stored pairings | Device: up to 4, RAM only (cleared at power cycle) until a flash region is hardware-validated. Studio: app-data JSON | Enable flash persistence after validation; move Studio keys to OS key storage |
| Revocation | `unpair` (authenticated), Studio "Forget" | n/a |
| Recovery/reset | `reset_pairings` + `reset_confirm` from Studio over USB (strict mode: 5 s face-down hold instead) clears all pairings and rotates the device identity; a power cycle also clears them (volatile store) | Firmware constant `RESET_GESTURE_MS` |
| Radios | **Off by default.** The runtime firmware never initialises the NINA-W102 radio, and no command enables it | Future ADR once an encrypted transport exists |
| Commands over radio (future) | Must use the same pairing key with AEAD (ChaCha20-Poly1305 from Monocypher) per frame, plus the challenge/MAC rules | Future ADR |

## Why radios stay disabled now

App-layer MAC authenticates commands, but telemetry and replies would still be plaintext over the air. The NINA stack offers no TLS server, and its BLE bonding isn't controllable from ArduinoBLE. Enabling radios needs an AEAD-encrypted framing on top of BLE GATT or TCP, a hardware-validated flash store for pairings, and on-device tests. Until then, radios stay off.

## Consequences

- Secure defaults are in place and tested on host (C++, Python, Rust) for the USB channel.
- On the real board the RNG reports healthy and the on-board X25519/BLAKE2b comparison code matches the host's. Studio-confirmed pairing, reset, strict-mode switching and its persistence were validated on the board on 2026-12-06 (57 of 57, see `command-protocol.md`).
- Trade-off of the default: any program on the PC that can open the board's USB serial port can pair while the user is not looking. Strict mode removes that by requiring physical presence. The face-down thresholds themselves have not been exercised by a person yet; strict mode is opt-in.

## Addendum: radios (firmware 0.5.0)

The radios are now on, behind the encrypted framing this ADR required first. The pairing key is the same one; no new key material is introduced.

| Topic | Decision |
|---|---|
| Transport security | An application-layer session on BLE GATT and TCP: mutual BLAKE2b-256 proofs with the pairing key, per-direction keys, ChaCha20-Poly1305 per frame with a strictly increasing counter. Nothing relies on the NINA stack's link security. Detail: `arp-2040/docs/docs/radio-protocol.md` |
| Pairing channel | USB, or BLE after a face-down hold opens a 60 s window (one `pair_begin` per window; `pair_confirm` needs a fresh hold). **Never Wi-Fi.** The board has no display, so a BLE pairing has no comparison step: its protection is physical presence only |
| Unpaired radio peers | `info`, `ping` and the pairing ops only |
| Reset and confirmation mode | USB only, as before |
| Wi-Fi credentials | `wifi_set` and `wifi_clear` over USB (MAC) or a BLE session, never over Wi-Fi. Stored in flash in plain text; cleared by Clear device settings |
| Stored pairings | Still RAM only. After a restart a host is refused (`REJECT` 1) and must pair again |

Open: not yet validated on a board. See "What has not been tried on a board" in `radio-protocol.md`.

