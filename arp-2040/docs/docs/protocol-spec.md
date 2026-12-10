# ARP-2040 Connect — Wire Protocol Notes
## Device ↔ Mobile/Desktop Communication
*Legacy binary design; not implemented*

> **Implementation status:** the only implemented device profile is read-only
> `arp2040-jsonl` v1 over USB CDC, documented below. It has been verified on a
> Nano RP2040 Connect over COM20 at 921600 baud: a 15-second capture contained
> 303 valid IMU records and 16 capabilities records, with no malformed JSON;
> Studio sustained live plotting with 600 retained samples, 240 plotted samples,
> and zero sequence gaps. The binary framing and message table in this file are
> historical design material, not a deployed contract. Do not enable BLE,
> Wi-Fi, or device commands based on this document. A transport security profile
> and device-backed tests are release blockers.

---

## Framing

For TCP, a 4-byte little-endian `body_len` prefix gives the number of bytes that follow; the body is the 13-byte header plus payload. For USB CDC and BLE, the 13-byte header's `payload_len` delimits each message (BLE may fragment the message across ATT packets):
```
[4B body_len LE, TCP only]
[1B version_major] [1B version_minor] [1B type] [2B payload_len LE] [4B timestamp_s LE] [4B message_id LE] [N bytes payload]
```

The header is 13 bytes and the maximum payload is 512 bytes. Implementations serialize each field explicitly; do not copy a native C/C++ struct because ABI padding is platform-dependent. The TCP prefix is not included in `body_len`.

BLE uses chunked ATT MTU (negotiated up to 512 bytes). Large payloads (models, scripts) are split into 512-byte chunks with sequence numbers.

## USB CDC JSONL profile, version 1

The Nano USB CDC bring-up path uses a versioned UTF-8 JSON Lines profile named `arp2040-jsonl` (profile version 1). Records are newline terminated; hosts must accept CRLF, fragmented reads, and multiple records per read. Hosts reject invalid UTF-8, lines over 1024 bytes, malformed JSON, unknown record types, unsupported profile versions, invalid units, non-finite samples, and out-of-range values. A malformed record is reported and discarded through the next newline; it must not be interpreted as telemetry.

### `capabilities`

Required fields: `type` (`capabilities`), `protocol` (`arp2040-jsonl`), `version` (`1`), non-empty `device`, `imu`, `sample_rate_hz`, `sensor_rate_hz`, `accel_unit` (`g`), `gyro_unit` (`dps`), `audio`, and `init_error` (integer or `null`). Values describe detected/initialized hardware; unavailable capabilities must not be represented as available.

### `imu`

Required fields: `type` (`imu`), wrapping unsigned 32-bit `seq`, wrapping unsigned 32-bit uptime `timestamp_ms`, three finite `accel_g` values in the inclusive range −4 to +4 g, and three finite `gyro_dps` values in the inclusive range −2000 to +2000 dps. These limits match the configured LSM6DSOX full-scale ranges. The firmware emits no synthetic sample when sensor acquisition fails.

### `error`

Required fields: `type` (`error`), non-blank `operation`, and integer `code`. A host surfaces this as a device error, not as a sample.

The Rust desktop decoder and Android Kotlin decoder validate this profile, retain bounded records, and expose IMU values for UI visualization. Their parser fixtures cover fragmented/multiple lines, invalid schema, oversized records, and recovery. This is a USB-only application protocol; it is **not** the binary V1 framing above, does not include a checksum, and does not establish BLE/Wi-Fi interoperability. Keep those transports unavailable until a common wire profile and matching firmware/host contract tests are implemented.

### Command channel (`resp` and `event` records)

Firmware 0.2.0 adds an optional `"commands":1` member to `capabilities` and accepts newline-delimited JSON commands from the host. Replies arrive as `resp` records and asynchronous notifications as `event` records on the same stream; telemetry records are unchanged. State-changing commands need a USB pairing (X25519), a single-use challenge and a MAC. The full specification is in [command-protocol.md](command-protocol.md), and the decisions are in `docs/adr/0001-device-command-channel.md` and `docs/adr/0002-device-pairing-defaults.md`.

## Version negotiation

Binary version negotiation is not implemented: `VERSION_ANNOUNCE` and `VERSION_ACK` are not currently defined in the message-type table. Until negotiation is added, binary clients must reject unsupported major versions rather than assume compatibility.

## Message types

| Type | Code | Direction | Purpose |
|---|---|---|---|
| `VOICE_EVENT` | 0x01 | Device → Server | KWS result |
| `SENSOR_SNAPSHOT` | 0x02 | Device → Server | Context state |
| `IMU_BUFFER` | 0x03 | Device → Server | IMU window |
| `AUDIO_BLOB` | 0x04 | Device → Server | Compressed audio |
| `ALERT` | 0x05 | Device → Server | Emergency alert |
| `MODEL_DELTA` | 0x06 | Device → Server | Federated delta |
| `HEARTBEAT` | 0x07 | Device → Server | Keep-alive |
| `STATUS_RESPONSE` | 0x08 | Device → Server | Response to status query |
| `COMMAND` | 0x81 | Server → Device | Structured intent |
| `MODEL_PUSH` | 0x82 | Server → Device | Full model OTA |
| `CONFIG_PUSH` | 0x83 | Server → Device | Config update |
| `GRAPH_PUSH` | 0x84 | Server → Device | Control graph |
| `SCRIPT_PUSH` | 0x85 | Server → Device | Bytecode script |
| `TIME_SYNC` | 0x86 | Server → Device | Timestamp correction |
| `STATUS_QUERY` | 0x87 | Server → Device | Request device status |
| `ROLLBACK` | 0x88 | Server → Device | Rollback request |

## Security status and transport gates

- The active USB JSONL profile carries telemetry, device errors and the v1
  command channel. Read-only commands are unauthenticated. State-changing
  commands require a USB pairing confirmed by a physical gesture, a single-use
  challenge and a BLAKE2b MAC (see command-protocol.md). Records are not
  encrypted, so treat access to the USB port as physical access.
- **Radios, firmware 0.5.0:** BLE and Wi-Fi are available, but the stock libraries'
  link security is not relied on. Both carry the application-level radio session
  of `radio-protocol.md`: a mutual BLAKE2b challenge/response with the pairing
  key, then ChaCha20-Poly1305 on every frame with strict counters. Unpaired radio
  peers can only run `info`, `ping` and the pairing ops, pairing over BLE needs a
  face-down hold, and Wi-Fi can neither pair nor be provisioned. The notes in the
  next three bullets describe the library limits that led to this design; they
  are why the application layer does its own authentication and encryption. Not
  yet validated on a board (see `radio-protocol.md`).
- The Nano RP2040 Connect's Wi-Fi/BLE libraries are dependencies, not proof of
  secure transport support. The pinned ArduinoBLE dependency exposes pairing
  and encrypted-attribute APIs, but the current firmware adapter does not create
  a GATT service or apply those protections. Advertising is therefore disabled
  by the adapter until a protected service and device-backed tests exist.
- BLE may be enabled only after the actual NINA firmware/library combination
  proves encrypted pairing with MITM protection, the GATT attributes enforce
  encryption, and the pairing flow authorizes and revokes hosts. Advertising
  or link encryption alone is not application authorization.
- The pinned WiFiNINA dependency exposes a plain `WiFiServer`; it has no
  verified TLS-server implementation. `tcp_server_start` remains unsupported.
  Wi-Fi control requires an authenticated TLS server, verified device identity,
  host authorization, replay-resistant commands, and tested credential
  provisioning/revocation. Plain TCP is not an acceptable substitute.
- Confirm secure-element presence on the exact board/BOM before relying on an
  ATECC608A or any hardware-protected key. No security property should be
  inferred from an interface declaration, emulator, or planned schematic.
- App-to-app pairing through Transferd is separate from pairing to the board.
  QR codes must not carry long-lived credentials; board commissioning needs a
  one-use, expiring flow and a verified device fingerprint before it is
  implemented.
- Do not add custom cryptography. Use a reviewed, supported transport security
  implementation; fail closed if device identity, entropy, pairing, or
  authorization cannot be established. USB remains read-only until a separate
  command-authorization design is implemented.
- Radio release gates: BLE negative tests must show that an unpaired peer,
  a peer without MITM-protected encryption, and an unauthorized paired host
  cannot read protected characteristics or send commands; pairing must be
  one-use, time-bounded, and revocable. Wi-Fi tests must reject plaintext,
  invalid/untrusted server identities, replayed requests, and revoked hosts.
  Then verify the accepted telemetry workflow independently on desktop and
  Kindle, including simultaneous BLE and Wi-Fi connections if the hardware
  supports them. Until those gates pass, report both transports as unavailable.
