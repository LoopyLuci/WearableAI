# ADR 0001: Device command channel on the USB JSONL stream

- **Status:** Accepted (2026-12-04)
- **Context:** Studio and MCP need to query and configure the Nano RP2040 Connect. The only verified link is USB CDC carrying read-only `arp2040-jsonl` v1 telemetry. The legacy binary framing in `protocol-spec.md` was never implemented. The board has no display or user button.

## Decision

1. **Multiplex by record type on the existing line stream.** Commands travel as single JSON lines; replies come back as `resp` records and notifications as `event` records. There's no second USB interface and no binary framing. Every record is written whole from one loop, which makes interleaving inside a record impossible. Telemetry records and the profile version stay unchanged. `capabilities` gains an optional `commands` version.
2. **A separate command protocol version** (`v`) from the telemetry profile version, so each can evolve independently. Unknown `v` returns `bad_version`.
3. **Bounded everything:** 512-byte command lines, 64 bytes drained per loop, one in-flight challenge, 4 pairings, and fixed timeouts.
4. **Read-only operations are unauthenticated; state-changing operations require a pairing** (X25519 key agreement, BLAKE2b-derived key), **a fresh single-use challenge and a byte-exact MAC** over the command line. Pairing and reset require physical presence, shown by holding the board face down (IMU).
5. **NOT_READY semantics:** a well-formed request the device cannot serve yet (`not_paired`, `confirm_required`, `not_ready`, `rng_unavailable`) returns code -1. Hosts surface it and don't retry automatically. Unimplemented hardware features keep returning NOT_READY rather than faking success.
6. **Portable core:** the processor is Arduino-free C++17 with injected time, randomness and output. It is unit-tested on a host compiler against cross-language vectors, and a Python simulator mirrors it for host tests.
7. **MCP stays read-only.** The host MCP server exposes `device_query` (ping, info or status) only. It does not hold pairing keys and cannot change device state.

## Consequences

- Old hosts are unaffected. They never send commands, so they never receive `resp` records.
- On USB, physical access is still a strong capability. The face-down gesture is a deliberate-action check, not protection against an attacker who controls the host.
- Device pairings are volatile until a flash region is validated on hardware (ADR 0002).
- Hardware validation: firmware 0.2.0 passed 27 of 27 on-board checks without physical action (2026-12-04). The face-down pairing steps still need a person (see `arp-2040/docs/docs/command-protocol.md`).
