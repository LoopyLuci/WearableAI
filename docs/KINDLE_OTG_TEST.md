# Kindle OTG hardware test (user step)

**Status:** prepared and the Kindle side is ready (2026-12-06); the OTG run itself waits on the cable move. See "Run record" at the end. On 2026-12-04 the Kindle (KFTRWI, Android 9 / API 28) was attached to the PC over ADB and the Arduino was on the PC as COM20. Nothing was connected through OTG. The Kindle reports `android.hardware.usb.host = true` and a dual-role port (`supported_modes=dual`, currently `ufp`/device). MobileAgents (`com.mobileagents`) was **not installed** on 2026-12-04; it was installed on 2026-12-06 (see "Run record").

## What you need

- A USB OTG adapter for the Kindle's port (USB-C OTG adapter for the KFTRWI). Optionally use a powered OTG hub, so the Arduino doesn't draw from the Kindle's battery.
- The Arduino's USB cable.
- MobileAgents debug build installed on the Kindle. Run `.\gradlew :app:installDebug` in `X:\Projects\MobileAgents` while the Kindle is on ADB.

## Steps

1. With the Kindle connected to the PC, run the preflight from `arp-2040-studio\tools`. It's read-only and should report `ready : True`.
   ```powershell
   .\kindle-otg-check.ps1 -Phase preflight
   ```
2. Unplug the Kindle from the PC. Its only port is needed for OTG, so ADB over USB drops here, as expected.
3. Unplug the Arduino from the PC. Connect it to the Kindle: Arduino → USB cable → OTG adapter (or hub) → Kindle.
4. On the Kindle, open MobileAgents → **Wearable**. Select the Nano RP2040 Connect (VID 2341 / PID 005E) and grant USB permission when Android asks.
5. Check:
   - capabilities appear;
   - IMU samples stream and the charts update for at least 60 s;
   - the sequence numbers show no gaps.
   
   Then unplug and replug the Arduino, and check that the screen reports the disconnect and recovers after permission is granted again. Export the CSV from the Wearable screen.
6. Move the Arduino back to the PC, reconnect the Kindle to the PC, and run:
   ```powershell
   .\kindle-otg-check.ps1 -Phase collect
   ```
   This saves `otg-reports\kindle-otg-<time>.json`, with the USB state, the USB devices the Kindle saw, and the MobileAgents/USB log lines. The folder is gitignored.
7. Record the result (pass/fail, sample count, any errors) in `docs/HANDOFF_NEXT_AGENT.md`, or send the report to the next agent.

## Notes

- Firmware 0.2.0 (command channel) is not required for this test. Telemetry is the same `arp2040-jsonl` v1 stream, and MobileAgents ignores the optional `commands` capability field.
- If you'd rather watch logs live while on OTG, you can enable ADB over Wi-Fi yourself (`adb tcpip 5555` while on USB, then `adb connect <kindle-ip>:5555`). Then pass `-Serial <kindle-ip>:5555` to the script. The script never turns this on, because it changes a device setting and exposes ADB on the network.

## Run record

### 2026-12-06, about 6:30-6:38 PM ET: preparation through Studio's Kindle tab

| Check | Result |
|---|---|
| Device | Kindle Fire KFTRWI (`trona`), serial `G8S1KT06151202JN`, Android 9 / API 28, Fire OS build PS7329.3851N |
| ADB | Authorized (`device`), no Allow prompt needed |
| USB host / port | `android.hardware.usb.host` true; `supported_modes=dual`, `current_mode=ufp`, `data_role=device` |
| Wi-Fi | `192.168.69.248` (ADB over Wi-Fi was **not** enabled) |
| Preflight | `ready : True` |
| MobileAgents | Installed `.build\ci\app\outputs\apk\debug\app-debug.apk` (342 MB, 2026-12-04 11:30 AM ET) with `adb install -r`: `Success`, `com.mobileagents` 0.1.0 |
| Baseline collect | Saved `kindle-otg-1796600191475.json`: no Arduino in the USB history, 0 MobileAgents/USB log lines |

Still to do (physical): steps 2-5 above (move the board to the OTG adapter, grant USB permission in MobileAgents -> Wearable, 60 s of samples with no gaps, replug, export CSV), then step 6 (**Collect report**) and record the result here.
