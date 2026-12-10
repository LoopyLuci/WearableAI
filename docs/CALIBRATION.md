# Calibrating the ARP-2040 wearable

Everything here is done from the GUI: **WearableAI Studio → Calibration** on the PC, or **Wearables → Calibrate** on the tablet. Nothing needs a terminal. The two apps have the same wizards and use the same math (`arp-2040-studio/src-tauri/src/calibration.rs` and `wearables-android/.../calibration/CalibrationMath.kt`, with matching tests), and they share one calibration because it lives on the board.

## What the board has

| Sensor | Part | Used for | Calibrated |
|---|---|---|---|
| 3-axis accelerometer | LSM6DSOX, ±4 g, 104 Hz | gravity, tilt, steps, the face-down gesture | yes: offset and scale per axis (six-position) |
| 3-axis gyroscope | LSM6DSOX, ±2000 °/s, 104 Hz | rotation rate | yes: bias (zero-rate offset) |
| Microphone | MP34DT06J | not used by the firmware | no |
| Barometer | **none** | — | altitude, elevation and floors **can't be measured** |
| Magnetometer | **none** | — | compass heading **can't be measured**; yaw drifts |
| GPS | **none** | — | speed and distance are **estimates** from steps |

So "height" in the apps means **your height** (used to estimate stride), not elevation. The live readout shows elevation as "not measurable" rather than inventing a number.

## What each wizard does

| # | Wizard | You do | Result (on the board) |
|---|---|---|---|
| 1 | Gyro bias | Leave the board still for 3 s | `gb`: the average rate while still is subtracted from every reading |
| 2 | Accelerometer (six-position) | Rest the board on each of its 6 faces; each face is captured automatically after 1.5 s of stillness | `ab`, `as`: per-axis offset `(up+down)/2` and scale `2/(up−down)`; the app shows the gravity error before and after |
| 3 | Mounting | Wear it as usual and stand still (the app detects which face is up), then pick which face points forward | `mount`: a signed axis mapping so telemetry is in the body frame (x forward, y left, z up). Mirror images are rejected |
| 4 | Angle zero | Hold your normal posture | `roll0`, `pitch0`: the apps report roll and pitch relative to this pose |
| 5 | Stride, height and speed | Enter your height, and/or press Start, walk a measured distance (or on a treadmill), press Stop | `height_cm`, `stride_m` (distance ÷ steps, 0.2–2.5 m), `speed_scale` (0.5–2) |
| — | Sample rate and filter | Pick 5/10/20/50 Hz and a low-pass cut-off (0 = off, up to 25 Hz) | `rate_hz` (the stream rate after boot), `lpf_hz` (first-order low-pass on the board) |

Readings are the board's 104 Hz sensor output, so wizards that need stillness check that the accelerometer varies by less than 0.015 g and the gyro by less than 1 °/s; otherwise they wait. Wizards never need a special raw mode: the app reverses the current calibration from the telemetry, then solves for the new one.

### How speed is estimated

Steps are counted from the acceleration magnitude (1 s moving mean removed, peaks above 0.12 g at least 0.3 s apart). Speed = steps × stride ÷ time × speed correction. Stride comes from the walk calibration if set; otherwise it is estimated as 0.414 × height and labelled "estimated from height". Zero-velocity updates (ZUPT) only work with the board on a foot, and are not offered.

### What isn't calibrated

The accelerometer and gyro's temperature drift and cross-axis misalignment aren't modelled. Gyro bias drifts with temperature, so re-run wizard 1 if the board has warmed up a lot. Yaw can't be corrected without a magnetometer.

## Where it is stored

On the board, in the last flash sector (settings record v2, together with the pairing confirmation mode; see ADR 0004). The board applies it before sending telemetry, so every app sees calibrated data:

```
accel_board = (raw − ab) × as      gyro_board = raw − gb
body        = mount(board)         then low-pass (lpf_hz), then clamp to ±4 g / ±2000 °/s
```

Roll/pitch zero, height, stride and speed correction are stored on the board too, but applied by the apps. The apps also keep copies: Studio in its app data folder (`calibration/board-last.json` and `calibration/profiles/`), Wearables in its private files (`files/calibration/`).

- **Save to board** needs a paired app (the apps pair automatically over USB). Every change raises the board's `cal_rev`, which both apps watch.
- **Reset** returns every value to the defaults (and the stream rate to 20 Hz).
- **Profiles:** save the board's calibration under a name, load one back to the board, export to a `.json` file and import one. Studio and Wearables read each other's files (`"format":"arp2040-calibration","version":1`).
- **Firmware → Clear device settings** in Studio also erases the calibration.

## For developers

Commands `cal_get` (no auth), `cal_set` and `cal_reset` (paired + challenge + MAC) are in `arp-2040/docs/docs/command-protocol.md`. Tests: firmware host tests (`arp-2040/tests/host`), the Python simulator (`arp-2040/tests/unit/test_command_protocol.py`), Rust (`cargo test calibration`) and Kotlin (`CalibrationTest`, `CommandClientTest.readsAndWritesCalibration`). The Rust and Kotlin tests check the same `cal_set` argument bytes.
