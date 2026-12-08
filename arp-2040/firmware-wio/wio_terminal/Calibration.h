/**
 * @file Calibration.h
 * @brief IMU calibration profile stored on the board and applied to telemetry (firmware 0.4.0).
 *
 * Portable C++17 (no Arduino dependencies) so it is unit-tested on a host compiler.
 * See docs/CALIBRATION.md and docs/adr/0004-calibration-storage.md.
 *
 * Pipeline applied to every LSM6DSOX sample before it is streamed:
 *   accel_board = (raw_accel - accel_bias) * accel_scale        (per axis, board frame, g)
 *   gyro_board  =  raw_gyro  - gyro_bias                        (per axis, board frame, dps)
 *   body        =  mount(board)                                 (signed axis permutation)
 *   out         =  low_pass(body, lpf_hz, sample rate)          (first-order, off when 0)
 * The host-applied members (angle zero, stride, user height, speed scale) are stored here so
 * every host shares one profile, but the board does not use them itself.
 */
#ifndef CALIBRATION_CALIBRATION_H
#define CALIBRATION_CALIBRATION_H

#include <cstddef>
#include <cstdint>

namespace arp::cal {

static constexpr float MAX_ACCEL_BIAS_G = 0.5f;
static constexpr float MIN_ACCEL_SCALE = 0.8f;
static constexpr float MAX_ACCEL_SCALE = 1.25f;
static constexpr float MAX_GYRO_BIAS_DPS = 50.0f;
static constexpr float MAX_LPF_HZ = 25.0f;
static constexpr float ACCEL_LIMIT_G = 4.0f;      // LSM6DSOX range configured by the firmware
static constexpr float GYRO_LIMIT_DPS = 2000.0f;  // LSM6DSOX range configured by the firmware

/// Plain data: stored byte-for-byte in the settings flash record, so keep it trivially copyable.
struct Calibration {
  float accel_bias[3] = {0.0f, 0.0f, 0.0f};
  float accel_scale[3] = {1.0f, 1.0f, 1.0f};
  float gyro_bias[3] = {0.0f, 0.0f, 0.0f};
  /// body axis i = sign(mount[i]) * board axis (|mount[i]| - 1). Default identity {1,2,3}.
  int8_t mount[3] = {1, 2, 3};
  uint8_t reserved = 0;
  float lpf_hz = 0.0f;          // 0 = filter off
  uint16_t rate_hz = 20;        // stream rate used at boot
  uint16_t height_cm = 0;       // user height (host-applied), 0 = not set
  float roll0_deg = 0.0f;       // angle zero (host-applied)
  float pitch0_deg = 0.0f;
  float stride_m = 0.0f;        // 0 = derive from height (host-applied)
  float speed_scale = 1.0f;     // host-applied correction factor
  uint32_t rev = 0;             // increments on every change
};

bool valid_rate(uint16_t rate_hz);
/// True for a signed permutation of the three axes that keeps a right-handed frame.
bool mount_valid(const int8_t mount[3]);
/// Parses "+x+y+z"-style text (sign then axis, three times, case-insensitive).
bool parse_mount(const char* text, int8_t out[3]);
/// Writes "+x+y+z"-style text; `out` needs 7 bytes.
void format_mount(const int8_t mount[3], char out[7]);
bool validate(const Calibration& cal);
/// True when every sensor and host member is at its default (rev is ignored).
bool is_default(const Calibration& cal);
/// Fixed-point decimal formatter (no printf float support needed). Returns chars written.
size_t format_fixed(char* out, size_t cap, float value, int decimals);
/// Compact JSON object with every member plus `persisted`. Returns length or 0 if it doesn't fit.
size_t to_json(const Calibration& cal, bool persisted, char* out, size_t cap);

/// Applies a calibration to raw samples, keeping the low-pass filter state between calls.
class Pipeline {
public:
  /// `board_accel_out` is the calibrated accelerometer in the board frame (used for the
  /// face-down gesture); `accel_out`/`gyro_out` are mounted, filtered and clamped.
  void apply(const Calibration& cal, uint16_t sample_rate_hz, const float raw_accel[3],
             const float raw_gyro[3], float board_accel_out[3], float accel_out[3],
             float gyro_out[3]);
  void reset() { _primed = false; }

private:
  bool _primed = false;
  uint32_t _rev = 0;
  uint16_t _rate = 0;
  float _accel[3] = {};
  float _gyro[3] = {};
};

}  // namespace arp::cal

#endif  // CALIBRATION_CALIBRATION_H
