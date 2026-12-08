# WearableAI

Personal wearable AI assistant for IoT-type devices. The ARP-2040 (Arduino Nano RP2040 Connect) is one supported board; others, such as the Seeed Wio Terminal, are supported too.

## What this is

A complete firmware + host-tools + mobile-server + desktop-server codebase for a modular, self-healing, self-improving wearable AI assistant. Every layer — from HAL interfaces to wire protocol to model format — is designed to outlive any single component.

## Repository layout

- `arp-2040/` — RP2040 firmware (FreeRTOS, C++17), host tools, emulators, model compilers
- `arduino-mcp-toolkit/` — MCP server with 37 tools for Arduino control, TinyML, mesh, OTA
- `arduino-dashboard/` — FastAPI + WebSocket dashboard with serial/BLE/Wi-Fi transports
- `arp-2040-studio/` — WearableAI Studio, the Tauri desktop workbench (flash, validate, pair, Mobile tab for phones, tablets and e-readers)
- `wearables-android/` — **Wearables**, the wearable's own Android app (Kotlin, Jetpack Compose, `com.luci.wearables`). It can use ModelMistress and MobileAgents as routers; see `docs/WEARABLES_ANDROID_DESIGN.md`
- `docs/` — Design blueprint, HAL spec, protocol spec, build plans

## Hardware targets

WearableAI targets IoT-type devices in general. The boards below are the ones supported today (the `arp-2040/` firmware directory and the `arp2040-*` protocol identifiers keep their names).

- **ARP-2040: Arduino Nano RP2040 Connect** — RP2040 dual-core 133 MHz + NINA-W102 Wi-Fi/Bluetooth
- Onboard: LSM6DSOX IMU, MP34DT06J MEMS mic, ATECC608A crypto, 16 MB QSPI flash

## Key features

- Atomic firmware upgrades with rollback
- Hot model reload without downtime
- Self-modifying code via control graphs and bytecode interpreter
- TinyML training and on-device inference
- BLE + Wi-Fi hybrid mesh networking
- ATECC608A hardware security

## Getting started

See subproject READMEs for detailed setup:

- `arp-2040/README.md` — firmware, emulator, build steps
- `arduino-mcp-toolkit/README.md` — MCP tools and Hermes integration
- `arduino-dashboard/README.md` — dashboard setup and transports
- `wearables-android/README.md` — Android app build, install and router setup

## Documentation

- `docs/ARP2040_Connect_Wearable_AI_Design_Blueprint.md` — Hardware-grounded design reference
- `docs/ARP2040_Connect_100Year_Build_Plan.md` — 84-week execution plan
- `docs/WEARABLES_ANDROID_DESIGN.md` and `docs/adr/0003-wearables-android-app.md` — the Android app and its routers
- `docs/COMPUTEFABRIC_INTEGRATION.md` � optional ComputeFabric/HIOTAE link: the `wearable` platform, phone report, Studio, hardware CI pool

## License

GPL-3.0 with explicit patent grant. See `LICENSE`.
