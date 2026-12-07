/**
 * @file CommandProtocol.h
 * @brief Host -> device command channel multiplexed onto the arp2040-jsonl USB stream.
 *
 * Portable C++17 with no Arduino dependencies so it can be unit-tested on a host
 * compiler. See arp-2040/docs/docs/command-protocol.md and docs/adr/0001.
 *
 * Framing: one JSON object per newline-terminated line in each direction. Device
 * output lines are written whole from the single main loop, so a response or event
 * record can never split a telemetry record. Hosts route records by "type".
 */
#ifndef TRANSPORT_COMMANDPROTOCOL_H
#define TRANSPORT_COMMANDPROTOCOL_H

#include <cstddef>
#include <cstdint>

#include "calibration/Calibration.h"

namespace arp::cmd {

static constexpr uint8_t COMMAND_PROTOCOL_VERSION = 1;
static constexpr size_t MAX_COMMAND_LINE = 512;
static constexpr size_t MAX_RESPONSE_LINE = 512;
static constexpr size_t MAX_PAIRINGS = 4;
static constexpr uint32_t CHALLENGE_TTL_MS = 30000;
static constexpr uint32_t PAIRING_TIMEOUT_MS = 60000;
static constexpr uint32_t PAIR_GESTURE_MS = 1500;
static constexpr uint32_t RESET_GESTURE_MS = 5000;
static constexpr float FACE_DOWN_Z_G = -0.8f;

/// How a pairing or a pairing reset is confirmed (ADR 0002, revised 2026-12-04).
/// Host: the USB-connected host confirms (the user clicks Confirm in Studio); the default.
/// FaceDown: the stricter opt-in mode; only the physical face-down hold confirms.
enum class ConfirmMode : uint8_t { Host = 0, FaceDown = 1 };

/// Where a command line arrived from. Pairing and confirmation operations are USB-only.
enum class Transport : uint8_t { Usb = 0, Radio = 1 };

const char* confirm_mode_name(ConfirmMode mode);

/// Services the processor needs from the board. Injected so tests can be deterministic.
class Platform {
public:
  virtual ~Platform() = default;
  virtual uint32_t now_ms() = 0;
  /// Must return cryptographically unpredictable bytes on hardware.
  virtual void random_bytes(uint8_t* out, size_t len) = 0;
  /// Writes one complete record; the implementation appends the newline.
  virtual void write_line(const char* line, size_t len) = 0;
  /// Persists the confirmation mode across power cycles. Returns false when not persisted.
  virtual bool save_confirm_mode(ConfirmMode mode) {
    (void)mode;
    return false;
  }
  /// Persists the calibration profile (firmware 0.4.0). Returns false when not persisted.
  virtual bool save_calibration(const cal::Calibration& calibration) {
    (void)calibration;
    return false;
  }
};

/// Volatile device state that commands may read or (when authorized) change.
struct DeviceState {
  bool imu_ready = false;
  bool stream_enabled = true;
  uint16_t sample_rate_hz = 20;
  uint32_t samples_sent = 0;
  /// False when the hardware entropy source failed its health check; pairing then fails closed.
  bool rng_healthy = true;
  /// Pairing/reset confirmation mode. Loaded from flash at boot; Host when nothing is stored.
  ConfirmMode confirm_mode = ConfirmMode::Host;
  /// Calibration applied to telemetry. Loaded from flash at boot; defaults when nothing is stored.
  cal::Calibration calibration;
  /// True when `calibration` matches what is stored in flash.
  bool calibration_persisted = false;
};

struct Pairing {
  bool used = false;
  uint8_t host_pub[32] = {};
  uint8_t key[32] = {};
};

class CommandProcessor {
public:
  CommandProcessor(Platform& platform, DeviceState& state);

  /// Generates the device identity keypair. Call once at boot (and after reset).
  void begin();
  /// Feeds raw bytes received from the host. Complete lines are processed immediately.
  /// A partial line is dropped if the next bytes come from a different transport.
  void push_bytes(const uint8_t* data, size_t len, Transport transport = Transport::Usb);
  /// Reports the USB host session (CDC DTR). A disconnect cancels pending pairings and resets,
  /// so a confirmation can only complete in the USB session that requested it.
  void on_host_session(bool connected);
  /// Feeds the latest accelerometer Z reading (g) for physical confirmation gestures.
  void on_accel_z(float az_g);
  /// Expires pending challenges, pairings and resets.
  void tick();

  size_t pairing_count() const;
  bool pairing_pending() const { return _pending.active; }
  bool reset_pending() const { return _reset.active; }
  uint32_t commands_received() const { return _rx; }
  uint32_t commands_rejected() const { return _rejected; }
  const uint8_t* device_public_key() const { return _device_pub; }

  /// Derives the shared pairing key exactly as both sides must (exposed for tests).
  static void derive_key(const uint8_t shared[32], const uint8_t host_pub[32],
                         const uint8_t device_pub[32], uint8_t out_key[32]);
  /// Six-digit comparison code for out-of-band confirmation (exposed for tests).
  static uint32_t comparison_code(const uint8_t host_pub[32], const uint8_t device_pub[32]);
  /// MAC over the authenticated prefix of a command line (exposed for tests).
  static void command_mac(const uint8_t key[32], const char* prefix, size_t len, uint8_t out[32]);

private:
  struct PendingPairing {
    bool active = false;
    bool confirmed = false;
    uint32_t started_ms = 0;
    uint32_t face_down_since = 0;
    bool face_down = false;
    uint32_t session = 0;
    uint8_t host_pub[32] = {};
    uint8_t key[32] = {};
    uint8_t nonce[16] = {};
  };
  struct PendingReset {
    bool active = false;
    uint32_t started_ms = 0;
    uint32_t face_down_since = 0;
    bool face_down = false;
    uint32_t session = 0;
    uint8_t nonce[16] = {};
  };
  struct Challenge {
    bool active = false;
    uint32_t issued_ms = 0;
    uint8_t nonce[16] = {};
  };

  void handle_line(char* line, size_t len);
  void respond_ok(uint32_t id, const char* op, const char* result_json);
  void respond_error(uint32_t id, const char* op, const char* error, int code);
  void emit_event(const char* event);
  bool verify_mac(const char* line, size_t len, const uint8_t key[32]) const;
  int find_pairing(const uint8_t host_pub[32]) const;
  void generate_identity();
  void reset_all_pairings();

  Platform& _platform;
  DeviceState& _state;
  char _line[MAX_COMMAND_LINE + 1] = {};
  size_t _line_len = 0;
  bool _discarding = false;
  Transport _line_transport = Transport::Usb;
  bool _host_connected = false;
  uint32_t _session = 1;
  uint8_t _device_priv[32] = {};
  uint8_t _device_pub[32] = {};
  Pairing _pairings[MAX_PAIRINGS];
  PendingPairing _pending;
  PendingReset _reset;
  Challenge _challenge;
  uint32_t _rx = 0;
  uint32_t _rejected = 0;
};

/// Lowercase hex helpers (exposed for tests).
void to_hex(const uint8_t* data, size_t len, char* out);
bool from_hex(const char* hex, size_t hex_len, uint8_t* out, size_t out_len);

}  // namespace arp::cmd

#endif  // TRANSPORT_COMMANDPROTOCOL_H
