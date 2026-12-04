#include <Arduino.h>
#include "hal/RP2040Sensor.h"

namespace {

arp::hal::RP2040Sensor sensor;
bool imu_ready = false;
arp::ErrorCode sensor_init_result = arp::ErrorCode::NOT_READY;
uint32_t sequence = 0;
uint32_t last_sample_ms = 0;
uint32_t last_status_ms = 0;

constexpr uint32_t SAMPLE_INTERVAL_MS = 50;
constexpr uint32_t STATUS_INTERVAL_MS = 1000;

void print_capabilities(arp::ErrorCode result) {
  Serial.print(F("{\"type\":\"capabilities\",\"protocol\":\"arp2040-jsonl\",\"version\":1,\"device\":\"nano-rp2040-connect\",\"imu\":"));
  Serial.print(imu_ready ? F("true") : F("false"));
  Serial.print(F(",\"sample_rate_hz\":"));
  Serial.print(imu_ready ? 20 : 0);
  Serial.print(F(",\"sensor_rate_hz\":"));
  Serial.print(imu_ready ? 104 : 0);
  Serial.print(F(",\"accel_unit\":\"g\",\"gyro_unit\":\"dps\",\"audio\":false,\"init_error\":"));
  if (result == arp::ErrorCode::OK) {
    Serial.print(F("null"));
  } else {
    Serial.print(static_cast<int32_t>(result));
  }
  Serial.println(F("}"));
}

void print_imu_sample(uint32_t now_ms) {
  float ax, ay, az, gx, gy, gz;
  const arp::ErrorCode result = sensor.readIMU(&ax, &ay, &az, &gx, &gy, &gz);
  if (result != arp::ErrorCode::OK) {
    Serial.print(F("{\"type\":\"error\",\"operation\":\"read_imu\",\"code\":"));
    Serial.print(static_cast<int32_t>(result));
    Serial.println(F("}"));
    return;
  }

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
}

}  // namespace

void setup() {
  Serial.begin(921600);
  sensor_init_result = sensor.init();
  imu_ready = sensor_init_result == arp::ErrorCode::OK;
  print_capabilities(sensor_init_result);
}

void loop() {
  uint32_t now = millis();
  if (now - last_status_ms >= STATUS_INTERVAL_MS) {
    last_status_ms = now;
    print_capabilities(sensor_init_result);
  }

  if (imu_ready && now - last_sample_ms >= SAMPLE_INTERVAL_MS) {
    last_sample_ms = now;
    print_imu_sample(now);
  }
}
