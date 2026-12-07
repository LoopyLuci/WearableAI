/**
 * @file Calibration.cpp
 * @brief Portable calibration profile helpers and the on-board sample pipeline.
 */
#include "calibration/Calibration.h"

#include <cmath>
#include <cstring>

namespace arp::cal {

namespace {

constexpr float PI_F = 3.14159265358979f;

bool finite(float value) { return std::isfinite(value); }

bool in_range(float value, float lo, float hi) { return finite(value) && value >= lo && value <= hi; }

float clamp(float value, float limit) {
  if (value > limit) return limit;
  if (value < -limit) return -limit;
  return value;
}

size_t append(char* out, size_t cap, size_t pos, const char* text) {
  const size_t len = std::strlen(text);
  if (pos == 0 && cap == 0) return 0;
  if (pos + len >= cap) return cap;  // signals overflow
  std::memcpy(out + pos, text, len + 1);
  return pos + len;
}

size_t append_fixed(char* out, size_t cap, size_t pos, float value, int decimals) {
  if (pos >= cap) return cap;
  const size_t written = format_fixed(out + pos, cap - pos, value, decimals);
  if (written == 0) return cap;
  return pos + written;
}

size_t append_uint(char* out, size_t cap, size_t pos, uint32_t value) {
  char digits[11];
  size_t n = 0;
  do {
    digits[n++] = static_cast<char>('0' + value % 10u);
    value /= 10u;
  } while (value != 0 && n < sizeof(digits));
  char text[12];
  for (size_t i = 0; i < n; ++i) text[i] = digits[n - 1 - i];
  text[n] = '\0';
  return append(out, cap, pos, text);
}

size_t append_triple(char* out, size_t cap, size_t pos, const char* key, const float v[3],
                     int decimals) {
  pos = append(out, cap, pos, key);
  for (int i = 0; i < 3; ++i) {
    pos = append(out, cap, pos, i == 0 ? "[" : ",");
    pos = append_fixed(out, cap, pos, v[i], decimals);
  }
  return append(out, cap, pos, "]");
}

}  // namespace

bool valid_rate(uint16_t rate_hz) {
  return rate_hz == 5 || rate_hz == 10 || rate_hz == 20 || rate_hz == 50;
}

bool mount_valid(const int8_t mount[3]) {
  bool seen[3] = {false, false, false};
  int sign_product = 1;
  for (int i = 0; i < 3; ++i) {
    const int value = mount[i];
    const int axis = value < 0 ? -value : value;
    if (axis < 1 || axis > 3 || seen[axis - 1]) return false;
    seen[axis - 1] = true;
    if (value < 0) sign_product = -sign_product;
  }
  // Parity of the permutation (number of inversions).
  int inversions = 0;
  for (int i = 0; i < 3; ++i) {
    for (int j = i + 1; j < 3; ++j) {
      const int a = mount[i] < 0 ? -mount[i] : mount[i];
      const int b = mount[j] < 0 ? -mount[j] : mount[j];
      if (a > b) ++inversions;
    }
  }
  const int parity = (inversions % 2 == 0) ? 1 : -1;
  return parity * sign_product == 1;  // determinant +1: a real rotation, not a mirror image
}

bool parse_mount(const char* text, int8_t out[3]) {
  if (text == nullptr || std::strlen(text) != 6) return false;
  int8_t parsed[3];
  for (int i = 0; i < 3; ++i) {
    const char sign = text[i * 2];
    const char axis = text[i * 2 + 1];
    int value;
    if (axis == 'x' || axis == 'X') {
      value = 1;
    } else if (axis == 'y' || axis == 'Y') {
      value = 2;
    } else if (axis == 'z' || axis == 'Z') {
      value = 3;
    } else {
      return false;
    }
    if (sign == '-') {
      value = -value;
    } else if (sign != '+') {
      return false;
    }
    parsed[i] = static_cast<int8_t>(value);
  }
  if (!mount_valid(parsed)) return false;
  std::memcpy(out, parsed, 3);
  return true;
}

void format_mount(const int8_t mount[3], char out[7]) {
  static const char axes[] = {'?', 'x', 'y', 'z'};
  for (int i = 0; i < 3; ++i) {
    const int value = mount[i];
    const int axis = value < 0 ? -value : value;
    out[i * 2] = value < 0 ? '-' : '+';
    out[i * 2 + 1] = axis >= 1 && axis <= 3 ? axes[axis] : '?';
  }
  out[6] = '\0';
}

bool validate(const Calibration& cal) {
  for (int i = 0; i < 3; ++i) {
    if (!in_range(cal.accel_bias[i], -MAX_ACCEL_BIAS_G, MAX_ACCEL_BIAS_G)) return false;
    if (!in_range(cal.accel_scale[i], MIN_ACCEL_SCALE, MAX_ACCEL_SCALE)) return false;
    if (!in_range(cal.gyro_bias[i], -MAX_GYRO_BIAS_DPS, MAX_GYRO_BIAS_DPS)) return false;
  }
  if (!mount_valid(cal.mount)) return false;
  if (!in_range(cal.lpf_hz, 0.0f, MAX_LPF_HZ)) return false;
  if (!valid_rate(cal.rate_hz)) return false;
  if (cal.height_cm != 0 && (cal.height_cm < 50 || cal.height_cm > 250)) return false;
  if (!in_range(cal.roll0_deg, -180.0f, 180.0f) || !in_range(cal.pitch0_deg, -90.0f, 90.0f)) {
    return false;
  }
  if (!finite(cal.stride_m) || (cal.stride_m != 0.0f && !in_range(cal.stride_m, 0.2f, 2.5f))) {
    return false;
  }
  return in_range(cal.speed_scale, 0.5f, 2.0f);
}

bool is_default(const Calibration& cal) {
  Calibration defaults;
  defaults.rev = cal.rev;
  for (int i = 0; i < 3; ++i) {
    if (cal.accel_bias[i] != defaults.accel_bias[i] || cal.accel_scale[i] != defaults.accel_scale[i] ||
        cal.gyro_bias[i] != defaults.gyro_bias[i] || cal.mount[i] != defaults.mount[i]) {
      return false;
    }
  }
  return cal.lpf_hz == defaults.lpf_hz && cal.rate_hz == defaults.rate_hz &&
         cal.height_cm == defaults.height_cm && cal.roll0_deg == defaults.roll0_deg &&
         cal.pitch0_deg == defaults.pitch0_deg && cal.stride_m == defaults.stride_m &&
         cal.speed_scale == defaults.speed_scale;
}

size_t format_fixed(char* out, size_t cap, float value, int decimals) {
  if (out == nullptr || cap < 2 || decimals < 0 || decimals > 6) return 0;
  if (!finite(value)) value = 0.0f;
  uint32_t scale = 1;
  for (int i = 0; i < decimals; ++i) scale *= 10u;
  const bool negative = value < 0.0f;
  const double magnitude = std::fabs(static_cast<double>(value)) * scale + 0.5;
  if (magnitude >= 4.0e15) return 0;
  const unsigned long long scaled = static_cast<unsigned long long>(magnitude);
  unsigned long long whole = scaled / scale;
  unsigned long long frac = scaled % scale;
  char buffer[40];
  size_t n = 0;
  // Fraction digits (reversed), then the point, then whole digits (reversed).
  for (int i = 0; i < decimals; ++i) {
    buffer[n++] = static_cast<char>('0' + frac % 10u);
    frac /= 10u;
  }
  if (decimals > 0) buffer[n++] = '.';
  do {
    buffer[n++] = static_cast<char>('0' + whole % 10u);
    whole /= 10u;
  } while (whole != 0 && n < sizeof(buffer) - 1);
  const bool all_zero = scaled == 0;
  if (negative && !all_zero) buffer[n++] = '-';
  if (n + 1 > cap) return 0;
  for (size_t i = 0; i < n; ++i) out[i] = buffer[n - 1 - i];
  out[n] = '\0';
  return n;
}

size_t to_json(const Calibration& cal, bool persisted, char* out, size_t cap) {
  if (out == nullptr || cap == 0) return 0;
  out[0] = '\0';
  size_t pos = 0;
  pos = append(out, cap, pos, "{\"rev\":");
  pos = append_uint(out, cap, pos, cal.rev);
  pos = append_triple(out, cap, pos, ",\"ab\":", cal.accel_bias, 5);
  pos = append_triple(out, cap, pos, ",\"as\":", cal.accel_scale, 5);
  pos = append_triple(out, cap, pos, ",\"gb\":", cal.gyro_bias, 4);
  char mount[7];
  format_mount(cal.mount, mount);
  pos = append(out, cap, pos, ",\"mount\":\"");
  pos = append(out, cap, pos, mount);
  pos = append(out, cap, pos, "\",\"lpf_hz\":");
  pos = append_fixed(out, cap, pos, cal.lpf_hz, 2);
  pos = append(out, cap, pos, ",\"rate_hz\":");
  pos = append_uint(out, cap, pos, cal.rate_hz);
  pos = append(out, cap, pos, ",\"roll0\":");
  pos = append_fixed(out, cap, pos, cal.roll0_deg, 2);
  pos = append(out, cap, pos, ",\"pitch0\":");
  pos = append_fixed(out, cap, pos, cal.pitch0_deg, 2);
  pos = append(out, cap, pos, ",\"stride_m\":");
  pos = append_fixed(out, cap, pos, cal.stride_m, 3);
  pos = append(out, cap, pos, ",\"height_cm\":");
  pos = append_uint(out, cap, pos, cal.height_cm);
  pos = append(out, cap, pos, ",\"speed_scale\":");
  pos = append_fixed(out, cap, pos, cal.speed_scale, 3);
  pos = append(out, cap, pos, ",\"default\":");
  pos = append(out, cap, pos, is_default(cal) ? "true" : "false");
  pos = append(out, cap, pos, ",\"persisted\":");
  pos = append(out, cap, pos, persisted ? "true" : "false");
  pos = append(out, cap, pos, "}");
  if (pos >= cap) {
    out[0] = '\0';
    return 0;
  }
  return pos;
}

void Pipeline::apply(const Calibration& cal, uint16_t sample_rate_hz, const float raw_accel[3],
                     const float raw_gyro[3], float board_accel_out[3], float accel_out[3],
                     float gyro_out[3]) {
  float board_gyro[3];
  for (int i = 0; i < 3; ++i) {
    board_accel_out[i] = (raw_accel[i] - cal.accel_bias[i]) * cal.accel_scale[i];
    board_gyro[i] = raw_gyro[i] - cal.gyro_bias[i];
  }
  float body_accel[3];
  float body_gyro[3];
  for (int i = 0; i < 3; ++i) {
    const int value = cal.mount[i];
    const int axis = (value < 0 ? -value : value) - 1;
    const float sign = value < 0 ? -1.0f : 1.0f;
    const int safe = axis >= 0 && axis < 3 ? axis : i;
    body_accel[i] = sign * board_accel_out[safe];
    body_gyro[i] = sign * board_gyro[safe];
  }
  if (!_primed || _rev != cal.rev || _rate != sample_rate_hz || cal.lpf_hz <= 0.0f) {
    std::memcpy(_accel, body_accel, sizeof(_accel));
    std::memcpy(_gyro, body_gyro, sizeof(_gyro));
    _primed = true;
    _rev = cal.rev;
    _rate = sample_rate_hz;
  } else {
    const float dt = 1.0f / static_cast<float>(sample_rate_hz ? sample_rate_hz : 20);
    const float rc = 1.0f / (2.0f * PI_F * cal.lpf_hz);
    const float alpha = dt / (rc + dt);
    for (int i = 0; i < 3; ++i) {
      _accel[i] += alpha * (body_accel[i] - _accel[i]);
      _gyro[i] += alpha * (body_gyro[i] - _gyro[i]);
    }
  }
  for (int i = 0; i < 3; ++i) {
    accel_out[i] = clamp(_accel[i], ACCEL_LIMIT_G);
    gyro_out[i] = clamp(_gyro[i], GYRO_LIMIT_DPS);
  }
}

}  // namespace arp::cal
