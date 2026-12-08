# Wearables (Android)

The wearable's own Android app: it connects to the ARP-2040 board over USB (OTG), shows live IMU data, pairs with the board, controls streaming, exports CSV, and can ask **ModelMistress** or **MobileAgents** (as routers) questions about the data, with an on-device fallback. Design: [`docs/WEARABLES_ANDROID_DESIGN.md`](../docs/WEARABLES_ANDROID_DESIGN.md). Decision: [ADR 0003](../docs/adr/0003-wearables-android-app.md).

- Package `com.luci.wearables`, version 0.1.0, minSdk 26 (Android 8.0), targetSdk 35.
- Kotlin 2.2, Jetpack Compose (Material 3), AGP 8.13, Gradle 8.13 wrapper, JDK 17.

## Build and install without a terminal

WearableAI Studio → **Mobile** tab → **Build the Wearables app**, then **Install and open Wearables…**. Studio finds this folder automatically (or set it in Settings → Wearables app project folder).

## Build from a terminal

```powershell
$env:JAVA_HOME = 'C:\Program Files\Microsoft\jdk-17.0.19.10-hotspot'
.\gradlew.bat :app:testDebugUnitTest :app:lintDebug :app:assembleDebug
adb install -r app\build\outputs\apk\debug\app-debug.apk
```

The unit tests read the shared protocol vectors from `../arp-2040/tests/vectors/command_protocol_v1.json`, so build inside the full WearableAI checkout. `local.properties` (`sdk.dir=…`) is gitignored; Android Studio or `ANDROID_HOME` provide it.

If the tests fail with `Could not find or load main class Files`, a PATH entry contains a stray `"` (this PC had `C:\Program Files\PowerShell\7"` in the machine PATH until 2026-12-06). Fix that entry in Windows' Environment Variables.

## Using it

1. Plug the board into the tablet through an OTG adapter. Android offers Wearables; allow it (tick "Use by default").
2. **Device** shows the board and starts streaming. **Live** has the charts and CSV export.
3. **Board** → **Pair this tablet**: compare the 6-digit code with Studio/the board and confirm. Pairing then unlocks streaming rate, strict mode, unpair and reset.
4. **Assist**: **Pair with ModelMistress Router** (its router app shows an Allow screen) and **Allow in MobileAgents** (MobileAgents shows its own Allow screen; needs a MobileAgents build with the Agent Gateway, [`docs/proposals/mobileagents-agent-gateway.md`](../docs/proposals/mobileagents-agent-gateway.md)). The on-device summary answers when neither is available.
5. **Settings**: performance profile (Auto picks Lite on low-RAM tablets), router order, privacy.

## Privacy

Only a derived motion summary goes to a router. Raw samples are sent only when "Share raw samples" is on. Device and router keys are sealed with the Android Keystore; backups are off.
