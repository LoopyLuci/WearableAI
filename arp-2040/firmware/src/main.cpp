#include <Arduino.h>
#include <mbed.h>
#include <monocypher.h>

#include "hal/RP2040Sensor.h"
#include "transport/CommandProtocol.h"

namespace {

// Device settings record in the last flash sector (far above any firmware image). Only the
// pairing confirmation mode is stored; pairings themselves stay RAM-only.
constexpr uint32_t SETTINGS_MAGIC = 0x43505241u;  // "ARPC"
constexpr uint8_t SETTINGS_VERSION = 1;

struct SettingsRecord {
  uint32_t magic;
  uint8_t version;
  uint8_t confirm_mode;
  uint8_t reserved[2];
  uint32_t check;
};

uint32_t settings_check(const SettingsRecord& record) {
  // FNV-1a over the fields before `check`.
  const uint8_t* bytes = reinterpret_cast<const uint8_t*>(&record);
  uint32_t hash = 2166136261u;
  for (size_t i = 0; i < offsetof(SettingsRecord, check); ++i) {
    hash = (hash ^ bytes[i]) * 16777619u;
  }
  return hash;
}

bool settings_address(mbed::FlashIAP& flash, uint32_t& address, uint32_t& sector) {
  const uint32_t start = flash.get_flash_start();
  const uint32_t size = flash.get_flash_size();
  if (size < 64u * 1024u) return false;
  sector = flash.get_sector_size(start + size - 1);
  if (sector == 0 || sector > size) return false;
  address = start + size - sector;
  return true;
}

arp::cmd::ConfirmMode load_confirm_mode() {
  mbed::FlashIAP flash;
  SettingsRecord record = {};
  uint32_t address = 0;
  uint32_t sector = 0;
  bool ok = flash.init() == 0 && settings_address(flash, address, sector) &&
            flash.read(&record, address, sizeof(record)) == 0;
  flash.deinit();
  ok = ok && record.magic == SETTINGS_MAGIC && record.version == SETTINGS_VERSION &&
       record.check == settings_check(record);
  if (ok && record.confirm_mode == static_cast<uint8_t>(arp::cmd::ConfirmMode::FaceDown)) {
    return arp::cmd::ConfirmMode::FaceDown;
  }
  return arp::cmd::ConfirmMode::Host;
}

bool store_confirm_mode(arp::cmd::ConfirmMode mode) {
  mbed::FlashIAP flash;
  if (flash.init() != 0) return false;
  uint32_t address = 0;
  uint32_t sector = 0;
  bool ok = settings_address(flash, address, sector);
  const uint32_t page = ok ? flash.get_page_size() : 0;
  ok = ok && page >= sizeof(SettingsRecord) && page <= 256;
  if (ok) {
    SettingsRecord record = {};
    record.magic = SETTINGS_MAGIC;
    record.version = SETTINGS_VERSION;
    record.confirm_mode = static_cast<uint8_t>(mode);
    record.check = settings_check(record);
    uint8_t buffer[256];
    memset(buffer, 0xFF, sizeof(buffer));
    memcpy(buffer, &record, sizeof(record));
    ok = flash.erase(address, sector) == 0 && flash.program(buffer, address, page) == 0;
    SettingsRecord verify = {};
    ok = ok && flash.read(&verify, address, sizeof(verify)) == 0 &&
         memcmp(&verify, &record, sizeof(record)) == 0;
  }
  flash.deinit();
  return ok;
}

// RP2040 ring-oscillator random bit register (ROSC base 0x40060000 + RANDOMBIT 0x1c).
volatile uint32_t* const ROSC_RANDOMBIT = reinterpret_cast<volatile uint32_t*>(0x4006001Cu);

class BoardPlatform final : public arp::cmd::Platform {
public:
  uint32_t now_ms() override { return millis(); }

  void random_bytes(uint8_t* out, size_t len) override {
    // Von Neumann-debiased ROSC bits plus timing jitter, compressed with BLAKE2b.
    // Bounded so a stopped oscillator can never hang the main loop.
    uint8_t pool[32] = {};
    size_t bits = 0;
    uint32_t reads = 0;
    while (bits < sizeof(pool) * 8 && reads < 20000) {
      const uint32_t a = *ROSC_RANDOMBIT & 1u;
      const uint32_t b = *ROSC_RANDOMBIT & 1u;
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

  void write_line(const char* line, size_t len) override {
    Serial.write(reinterpret_cast<const uint8_t*>(line), len);
    Serial.write('\n');
  }

  bool save_confirm_mode(arp::cmd::ConfirmMode mode) override { return store_confirm_mode(mode); }

  bool healthy = true;

private:
  uint32_t counter = 0;
};

arp::hal::RP2040Sensor sensor;
arp::ErrorCode sensor_init_result = arp::ErrorCode::NOT_READY;
arp::cmd::DeviceState device_state;
BoardPlatform platform;
arp::cmd::CommandProcessor commands(platform, device_state);
uint32_t sequence = 0;
uint32_t last_sample_ms = 0;
uint32_t last_status_ms = 0;
uint32_t last_session_check_ms = 0;
bool usb_host_connected = false;

void update_host_session() {
  usb_host_connected = static_cast<bool>(Serial);  // DTR; operator bool yields for 1 ms
  commands.on_host_session(usb_host_connected);
}

constexpr uint32_t STATUS_INTERVAL_MS = 1000;
constexpr size_t MAX_RX_BYTES_PER_LOOP = 64;
constexpr uint32_t SESSION_CHECK_INTERVAL_MS = 50;

void print_capabilities(arp::ErrorCode result) {
  Serial.print(F("{\"type\":\"capabilities\",\"protocol\":\"arp2040-jsonl\",\"version\":1,\"device\":\"nano-rp2040-connect\",\"imu\":"));
  Serial.print(device_state.imu_ready ? F("true") : F("false"));
  Serial.print(F(",\"sample_rate_hz\":"));
  Serial.print(device_state.imu_ready && device_state.stream_enabled ? device_state.sample_rate_hz : 0);
  Serial.print(F(",\"sensor_rate_hz\":"));
  Serial.print(device_state.imu_ready ? 104 : 0);
  Serial.print(F(",\"accel_unit\":\"g\",\"gyro_unit\":\"dps\",\"audio\":false,\"init_error\":"));
  if (result == arp::ErrorCode::OK) {
    Serial.print(F("null"));
  } else {
    Serial.print(static_cast<int32_t>(result));
  }
  Serial.print(F(",\"commands\":"));
  Serial.print(arp::cmd::COMMAND_PROTOCOL_VERSION);
  Serial.println(F("}"));
}

void sample_imu(uint32_t now_ms) {
  float ax, ay, az, gx, gy, gz;
  const arp::ErrorCode result = sensor.readIMU(&ax, &ay, &az, &gx, &gy, &gz);
  if (result != arp::ErrorCode::OK) {
    if (device_state.stream_enabled) {
      Serial.print(F("{\"type\":\"error\",\"operation\":\"read_imu\",\"code\":"));
      Serial.print(static_cast<int32_t>(result));
      Serial.println(F("}"));
    }
    return;
  }
  // Physical-presence confirmation for pairing/reset uses the IMU even when streaming is off.
  commands.on_accel_z(az);
  if (!device_state.stream_enabled) return;

  Serial.print(F("{\"type\":\"imu\",\"seq\":"));
  Serial.print(++sequence);
  Serial.print(F(",\"timestamp_ms\":"));
  Serial.print(now_ms);
  Serial.print(F(",\"accel_g\":["));
  Serial.print(ax, 4);
  Serial.print(',');
  Serial.print(ay, 4);
  Serial.print(',');
  Serial.print(az, 4);
  Serial.print(F("],\"gyro_dps\":["));
  Serial.print(gx, 3);
  Serial.print(',');
  Serial.print(gy, 3);
  Serial.print(',');
  Serial.print(gz, 3);
  Serial.println(F("]}"));
  ++device_state.samples_sent;
}

}  // namespace

void setup() {
  Serial.begin(921600);
  sensor_init_result = sensor.init();
  device_state.imu_ready = sensor_init_result == arp::ErrorCode::OK;
  device_state.confirm_mode = load_confirm_mode();
  commands.begin();
  device_state.rng_healthy = platform.healthy;
  print_capabilities(sensor_init_result);
}

void loop() {
  const uint32_t now = millis();

  // USB host session (DTR). A new session cancels pairing/reset confirmations from the old one.
  if (now - last_session_check_ms >= SESSION_CHECK_INTERVAL_MS) {
    last_session_check_ms = now;
    update_host_session();
  }

  // Commands are drained in bounded chunks so telemetry timing stays steady.
  uint8_t rx[MAX_RX_BYTES_PER_LOOP];
  size_t received = 0;
  while (received < sizeof(rx) && Serial.available() > 0) {
    const int value = Serial.read();
    if (value < 0) break;
    rx[received++] = static_cast<uint8_t>(value);
  }
  if (received > 0) {
    // Bytes from a host that just connected belong to its new session.
    if (!usb_host_connected) update_host_session();
    commands.push_bytes(rx, received, arp::cmd::Transport::Usb);
  }
  commands.tick();
  device_state.rng_healthy = device_state.rng_healthy && platform.healthy;

  if (now - last_status_ms >= STATUS_INTERVAL_MS) {
    last_status_ms = now;
    print_capabilities(sensor_init_result);
  }

  const uint32_t interval_ms = 1000u / (device_state.sample_rate_hz ? device_state.sample_rate_hz : 20u);
  if (device_state.imu_ready && now - last_sample_ms >= interval_ms) {
    last_sample_ms = now;
    sample_imu(now);
  }
}
