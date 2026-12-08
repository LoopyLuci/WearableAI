# ADR 0004: Calibration is stored and applied on the board

**Status:** Accepted, 2026-12-06

## Context

The owner wants to calibrate speed, height, angle and acceleration from both WearableAI Studio and the Wearables Android app, with no manual steps. The board (Nano RP2040 Connect) has an LSM6DSOX accelerometer and gyroscope and no barometer, magnetometer or GPS. Two apps, and later radio clients, read the same board.

Options considered:

1. **Each app keeps its own calibration** and corrects telemetry itself. Simple, no firmware change, but the apps can disagree, a board moved between the PC and the tablet loses its calibration, and the face-down gesture on the board stays uncalibrated.
2. **On the board, applied by the board** (chosen). One source of truth that travels with the hardware.
3. **On the board, applied by the apps.** Shared, but every client has to implement the correction identically.

## Decision

- Firmware 0.4.0 stores a `Calibration` record in the existing settings sector (the last 4 KB of flash, record v2 with an FNV-1a check; v1 records still load). Writes go through the same flash routine as the confirmation mode.
- The board applies the sensor corrections (accelerometer offset and scale, gyro bias, mounting rotation, low-pass) before telemetry, so `arp2040-jsonl` v1 stays unchanged and every client gets calibrated values. `capabilities` adds `cal_rev` and `calibrated`.
- Values that only matter for interpretation (roll/pitch zero, user height, stride, speed correction) are stored on the board too, so both apps share them, but the apps apply them.
- `cal_get` is unauthenticated (read only). `cal_set` and `cal_reset` need a paired host, a challenge and a MAC, like `set_stream`. The board validates every value and rejects out-of-range ones.
- Apps keep a host copy and named profiles, which can be exported and imported between Studio and Wearables.

## Consequences

- A firmware update was needed (0.3.0 → 0.4.0). Studio bundles and flashes it with its usual backup and automatic restore.
- Telemetry is no longer "raw". Wizards reverse the current calibration to recover raw readings, so no raw mode is needed.
- Clearing device settings also clears the calibration; the host copies can restore it.
- Pairings are still RAM-only, so the apps re-pair automatically before saving.
