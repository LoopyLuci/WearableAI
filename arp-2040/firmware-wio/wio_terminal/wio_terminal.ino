/**
 * @file wio_terminal.ino
 * @brief WearableAI firmware for the Seeed Wio Terminal (ATSAMD51 + RTL8720DN).
 *
 * Protocol-identical port of the Nano RP2040 Connect firmware: arp2040-jsonl
 * telemetry plus command channel v1 over USB CDC, reusing the portable core
 * (transport/CommandProtocol, calibration/Calibration, Monocypher) synced
 * from ../firmware by scripts/sync-shared-core.ps1. This file adds only the
 * platform layer: LIS3DHTR accelerometer (Wire1, accel-only IMU), FlashStorage
 * settings record (same v2 layout as the Nano), ADC-noise entropy, and a
 * status display on the onboard LCD. See docs/WIO_TERMINAL_PORT.md.
 */
#include <Arduino.h>
#include <Wire.h>
#include <TFT_eSPI.h>
#include <monocypher.h>

#include "Calibration.h"
#include "CommandProtocol.h"

namespace {

// Device settings record: same v2 layout + FNV-1a check as the Nano firmware
// settings sector, so confirm mode + calibration survive reboots. Pairings
// themselves stay RAM-only (ADR 0002).
constexpr uint32_t SETTINGS_MAGIC = 0x43505241u;  // "ARPC"
constexpr uint8_t SETTINGS_VERSION = 2;

struct SettingsRecord {
  uint32_t magic;
  uint8_t version;
  uint8_t confirm_mode;
  uint8_t reserved[2];
  arp::cal::Calibration calibration;
  uint32_t check;
};
static_assert(sizeof(SettingsRecord) <= 256, "settings record must fit one flash page");

// Settings live in the last 512-byte flash page (same record layout as the Nano).
// The core-bundled FlashStorage 0.5.0 is SAMD21-only, so this is a minimal
// SAMD51 NVMCTRL page store: erase page, clear buffer, load buffer, write page.
constexpr uint32_t SETTINGS_ADDR = 0x0007FE00u;  // last page of the 512 KB flash
static_assert(SETTINGS_ADDR + 512u <= 0x80000u, "settings page outside flash");

void nvm_wait_ready() {
  while (NVMCTRL->STATUS.bit.READY == 0) {
  }
}

bool nvm_write_page(const uint8_t* buffer) {
  nvm_wait_ready();
  NVMCTRL->ADDR.reg = SETTINGS_ADDR >> 2;
  NVMCTRL->CTRLB.reg = NVMCTRL_CTRLB_CMDEX_KEY | NVMCTRL_CTRLB_CMD(NVMCTRL_CTRLB_CMD_EP_Val);
  nvm_wait_ready();
  NVMCTRL->CTRLB.reg = NVMCTRL_CTRLB_CMDEX_KEY | NVMCTRL_CTRLB_CMD(NVMCTRL_CTRLB_CMD_PBC_Val);
  nvm_wait_ready();
  volatile uint64_t* dst = reinterpret_cast<volatile uint64_t*>(SETTINGS_ADDR);
  const uint64_t* src = reinterpret_cast<const uint64_t*>(buffer);
  for (int i = 0; i < 64; ++i) dst[i] = src[i];
  NVMCTRL->ADDR.reg = SETTINGS_ADDR >> 2;
  NVMCTRL->CTRLB.reg = NVMCTRL_CTRLB_CMDEX_KEY | NVMCTRL_CTRLB_CMD(NVMCTRL_CTRLB_CMD_WP_Val);
  nvm_wait_ready();
  return true;
}

template <typename Record>
uint32_t settings_check(const Record& record) {
  const uint8_t* bytes = reinterpret_cast<const uint8_t*>(&record);
  uint32_t hash = 2166136261u;
  for (size_t i = 0; i < offsetof(Record, check); ++i) {
    hash = (hash ^ bytes[i]) * 16777619u;
  }
  return hash;
}

struct LoadedSettings {
  arp::cmd::ConfirmMode confirm_mode = arp::cmd::ConfirmMode::Host;
  arp::cal::Calibration calibration;
  bool calibration_stored = false;
};

LoadedSettings load_settings() {
  LoadedSettings loaded;
  SettingsRecord record = {};
  memcpy(&record, reinterpret_cast<const void*>(SETTINGS_ADDR), sizeof(record));
  if (record.magic != SETTINGS_MAGIC || record.version != SETTINGS_VERSION) return loaded;
  if (record.check != settings_check(record)) return loaded;
  if (record.confirm_mode == static_cast<uint8_t>(arp::cmd::ConfirmMode::FaceDown)) {
    loaded.confirm_mode = arp::cmd::ConfirmMode::FaceDown;
  }
  if (arp::cal::validate(record.calibration)) {
    loaded.calibration = record.calibration;
    loaded.calibration_stored = true;
  }
  return loaded;
}

bool store_settings(arp::cmd::ConfirmMode mode, const arp::cal::Calibration& calibration) {
  SettingsRecord record = {};
  record.magic = SETTINGS_MAGIC;
  record.version = SETTINGS_VERSION;
  record.confirm_mode = static_cast<uint8_t>(mode);
  record.calibration = calibration;
  record.check = settings_check(record);
  alignas(8) uint8_t buffer[512];
  memset(buffer, 0xFF, sizeof(buffer));
  memcpy(buffer, &record, sizeof(record));
  if (!nvm_write_page(buffer)) return false;
  SettingsRecord verify = {};
  memcpy(&verify, reinterpret_cast<const void*>(SETTINGS_ADDR), sizeof(verify));
  return memcmp(&verify, &record, sizeof(record)) == 0;
}

// Minimal LIS3DHTR driver (I2C on Wire1): accel only, +-2 g, 100 Hz ODR.
// Gyro reads as zeros everywhere (the Wio has no gyroscope).
class Lis3dhtr {
public:
  bool init() {
    Wire1.begin(WIO_LIS3DH_SDA, WIO_LIS3DH_SCL);
    Wire1.setClock(400000);
    uint8_t who = 0;
    if (!readRegs(0x0F, &who, 1) || who != 0x33) return false;
    return writeReg(0x20, 0x57) && writeReg(0x23, 0x80);  // CTRL_REG1 100 Hz XYZ on; CTRL_REG4 BDU +-2g
  }

  bool readAccelG(float xyz[3]) {
    uint8_t b[6];
    if (!readRegs(0x28 | 0x80, b, 6)) return false;
    for (int i = 0; i < 3; ++i) {
      const int16_t raw = static_cast<int16_t>(b[2 * i] | (b[2 * i + 1] << 8));
      xyz[i] = (raw >> 4) * 0.00098f;  // 12-bit left-justified, 0.98 mg/digit at +-2 g
    }
    return true;
  }

private:
  static bool writeReg(uint8_t reg, uint8_t value) {
    Wire1.beginTransmission(0x18);
    Wire1.write(reg);
    Wire1.write(value);
    return Wire1.endTransmission() == 0;
  }
  static bool readRegs(uint8_t start, uint8_t* buf, size_t len) {
    Wire1.beginTransmission(0x18);
    Wire1.write(start);
    if (Wire1.endTransmission(false) != 0) return false;
    if (Wire1.requestFrom(static_cast<uint8_t>(0x18), static_cast<uint8_t>(len)) != len) return false;
    for (size_t i = 0; i < len; ++i) buf[i] = static_cast<uint8_t>(Wire1.read());
    return true;
  }
};

class WioPlatform final : public arp::cmd::Platform {
public:
  uint32_t now_ms() override { return millis(); }

  void random_bytes(uint8_t* out, size_t len) override;
  void write_line(const char* line, size_t len) override {
    Serial.write(reinterpret_cast<const uint8_t*>(line), len);
    Serial.write('\n');
  }

  // Both members live in one flash record, so each save writes the other's current value too.
  bool save_confirm_mode(arp::cmd::ConfirmMode mode) override;
  bool save_calibration(const arp::cal::Calibration& calibration) override;

  bool healthy = true;

private:
  uint32_t counter = 0;
};

Lis3dhtr lis3dhtr;
bool imu_init_ok = false;
arp::cmd::DeviceState device_state;
WioPlatform platform;
arp::cmd::CommandProcessor commands(platform, device_state);
arp::cal::Pipeline calibration_pipeline;

void WioPlatform::random_bytes(uint8_t* out, size_t len) {
  // No exposed hardware TRNG in the core: Von Neumann-debiased mic-pin ADC LSBs
  // plus timing jitter, compressed with BLAKE2b (same shape as the Nano ROSC
  // path). Bounded so a silent pin can never hang the main loop; pairing
  // fails closed when the health check fails.
  uint8_t pool[32] = {};
  size_t bits = 0;
  uint32_t reads = 0;
  while (bits < sizeof(pool) * 8 && reads < 20000) {
    const uint32_t a = static_cast<uint32_t>(analogRead(WIO_MIC)) & 1u;
    const uint32_t b = static_cast<uint32_t>(analogRead(WIO_MIC)) & 1u;
    reads += 2;
    if (a != b) {
      pool[bits / 8] = static_cast<uint8_t>(pool[bits / 8] | (a << (bits % 8)));
      ++bits;
    }
  }
  healthy = bits == sizeof(pool) * 8;
  const uint32_t jitter = micros();
  crypto_blake2b_ctx ctx;
  crypto_blake2b_init(&ctx, 64);
  crypto_blake2b_update(&ctx, pool, sizeof(pool));
  crypto_blake2b_update(&ctx, reinterpret_cast<const uint8_t*>(&jitter), sizeof(jitter));
  crypto_blake2b_update(&ctx, reinterpret_cast<const uint8_t*>(&counter), sizeof(counter));
  uint8_t digest[64];
  crypto_blake2b_final(&ctx, digest);
  ++counter;
  for (size_t i = 0; i < len; ++i) out[i] = digest[i % sizeof(digest)];
  crypto_wipe(pool, sizeof(pool));
  crypto_wipe(digest, sizeof(digest));
}

bool WioPlatform::save_confirm_mode(arp::cmd::ConfirmMode mode) {
  return store_settings(mode, device_state.calibration);
}

bool WioPlatform::save_calibration(const arp::cal::Calibration& calibration) {
  return store_settings(device_state.confirm_mode, calibration);
}

uint32_t sequence = 0;
uint32_t last_sample_ms = 0;
uint32_t last_status_ms = 0;
uint32_t last_session_check_ms = 0;
uint32_t last_display_ms = 0;
bool usb_host_connected = false;
float last_accel[3] = {0.0f, 0.0f, 0.0f};
float last_board_z = 0.0f;

TFT_eSPI tft;
bool display_ok = false;

void update_host_session() {
  usb_host_connected = static_cast<bool>(Serial);  // DTR; operator bool yields for 1 ms
  commands.on_host_session(usb_host_connected);
}

constexpr uint32_t STATUS_INTERVAL_MS = 1000;
constexpr size_t MAX_RX_BYTES_PER_LOOP = 64;
constexpr uint32_t SESSION_CHECK_INTERVAL_MS = 50;
constexpr uint32_t DISPLAY_INTERVAL_MS = 200;

void print_capabilities() {
  Serial.print(F("{\"type\":\"capabilities\",\"protocol\":\"arp2040-jsonl\",\"version\":1,\"device\":\"wio-terminal\",\"imu\":"));
  Serial.print(device_state.imu_ready ? F("true") : F("false"));
  Serial.print(F(",\"sample_rate_hz\":"));
  Serial.print(device_state.imu_ready && device_state.stream_enabled ? device_state.sample_rate_hz : 0);
  Serial.print(F(",\"sensor_rate_hz\":"));
  Serial.print(device_state.imu_ready ? 100 : 0);
  Serial.print(F(",\"accel_unit\":\"g\",\"gyro_unit\":\"dps\",\"audio\":false,\"init_error\":"));
  if (imu_init_ok) {
    Serial.print(F("null"));
  } else {
    Serial.print(-1);  // NOT_READY
  }
  Serial.print(F(",\"commands\":"));
  Serial.print(arp::cmd::COMMAND_PROTOCOL_VERSION);
  Serial.print(F(",\"cal_rev\":"));
  Serial.print(device_state.calibration.rev);
  Serial.print(F(",\"calibrated\":"));
  Serial.print(arp::cal::is_default(device_state.calibration) ? F("false") : F("true"));
  Serial.println(F("}"));
}

void sample_imu(uint32_t now_ms) {
  float raw_accel[3];
  float raw_gyro[3] = {0.0f, 0.0f, 0.0f};  // LIS3DHTR is accel-only; gyro reads as zeros
  if (!lis3dhtr.readAccelG(raw_accel)) {
    if (device_state.stream_enabled) {
      Serial.print(F("{\"type\":\"error\",\"operation\":\"read_imu\",\"code\":"));
      Serial.print(-1);  // NOT_READY
      Serial.println(F("}"));
    }
    return;
  }
  float board_accel[3];
  float accel[3];
  float gyro[3];
  calibration_pipeline.apply(device_state.calibration, device_state.sample_rate_hz, raw_accel,
                             raw_gyro, board_accel, accel, gyro);
  last_accel[0] = accel[0];
  last_accel[1] = accel[1];
  last_accel[2] = accel[2];
  last_board_z = board_accel[2];
  // Physical-presence confirmation for pairing/reset uses the IMU even when streaming is off.
  commands.on_accel_z(last_board_z);
  if (!device_state.stream_enabled) return;

  Serial.print(F("{\"type\":\"imu\",\"seq\":"));
  Serial.print(++sequence);
  Serial.print(F(",\"timestamp_ms\":"));
  Serial.print(now_ms);
  Serial.print(F(",\"accel_g\":["));
  Serial.print(accel[0], 4);
  Serial.print(',');
  Serial.print(accel[1], 4);
  Serial.print(',');
  Serial.print(accel[2], 4);
  Serial.print(F("],\"gyro_dps\":["));
  Serial.print(gyro[0], 3);
  Serial.print(',');
  Serial.print(gyro[1], 3);
  Serial.print(',');
  Serial.print(gyro[2], 3);
  Serial.println(F("]}"));
  ++device_state.samples_sent;
}

void lcd_line(int y, const char* text, uint16_t color) {
  tft.fillRect(0, y, 320, 24, TFT_BLACK);
  tft.setTextColor(color, TFT_BLACK);
  tft.setCursor(8, y + 4);
  tft.print(text);
}

void update_display() {
  if (!display_ok) return;
  char buf[64];
  lcd_line(4, "WearableAI Wio", TFT_CYAN);
  snprintf(buf, sizeof(buf), "imu:%s rate:%uHz %s", device_state.imu_ready ? "ok" : "ERR",
           device_state.sample_rate_hz, device_state.stream_enabled ? "ON" : "off");
  lcd_line(32, buf, TFT_WHITE);
  snprintf(buf, sizeof(buf), "ax %.2f ay %.2f az %.2f", last_accel[0], last_accel[1], last_accel[2]);
  lcd_line(60, buf, TFT_WHITE);
  const float mag = sqrtf(last_accel[0] * last_accel[0] + last_accel[1] * last_accel[1] +
                          last_accel[2] * last_accel[2]);
  snprintf(buf, sizeof(buf), "|a| %.2f g  z %.2f", mag, last_board_z);
  lcd_line(88, buf, TFT_WHITE);
  if (commands.pairing_pending()) {
    lcd_line(116, "PAIRING PENDING", TFT_YELLOW);
  } else {
    snprintf(buf, sizeof(buf), "confirm:%s cal r%u",
             arp::cmd::confirm_mode_name(device_state.confirm_mode),
             static_cast<unsigned>(device_state.calibration.rev));
    lcd_line(116, buf, TFT_GREEN);
  }
  snprintf(buf, sizeof(buf), "light %u mic %u", static_cast<unsigned>(analogRead(WIO_LIGHT)),
           static_cast<unsigned>(analogRead(WIO_MIC)));
  lcd_line(144, buf, TFT_WHITE);
  lcd_line(172, usb_host_connected ? "USB host: connected" : "USB host: -", TFT_WHITE);
}

}  // namespace

void setup() {
  Serial.begin(921600);
  imu_init_ok = lis3dhtr.init();
  device_state.imu_ready = imu_init_ok;
  const LoadedSettings settings = load_settings();
  device_state.confirm_mode = settings.confirm_mode;
  device_state.calibration = settings.calibration;
  device_state.calibration_persisted = settings.calibration_stored;
  device_state.sample_rate_hz = settings.calibration.rate_hz;
  commands.begin();
  device_state.rng_healthy = platform.healthy;
  print_capabilities();
  tft.begin();
  tft.setRotation(1);
  tft.fillScreen(TFT_BLACK);
  tft.setTextSize(2);
  display_ok = true;
}

void loop() {
  const uint32_t now = millis();

  if (now - last_session_check_ms >= SESSION_CHECK_INTERVAL_MS) {
    last_session_check_ms = now;
    update_host_session();
  }

  uint8_t rx[MAX_RX_BYTES_PER_LOOP];
  size_t received = 0;
  while (received < sizeof(rx) && Serial.available() > 0) {
    const int value = Serial.read();
    if (value < 0) break;
    rx[received++] = static_cast<uint8_t>(value);
  }
  if (received > 0) {
    if (!usb_host_connected) update_host_session();
    commands.push_bytes(rx, received, arp::cmd::Transport::Usb);
  }
  commands.tick();
  device_state.rng_healthy = device_state.rng_healthy && platform.healthy;

  if (now - last_status_ms >= STATUS_INTERVAL_MS) {
    last_status_ms = now;
    print_capabilities();
  }

  const uint32_t interval_ms = 1000u / (device_state.sample_rate_hz ? device_state.sample_rate_hz : 20u);
  if (device_state.imu_ready && now - last_sample_ms >= interval_ms) {
    last_sample_ms = now;
    sample_imu(now);
  }

  if (now - last_display_ms >= DISPLAY_INTERVAL_MS) {
    last_display_ms = now;
    update_display();
  }
}
