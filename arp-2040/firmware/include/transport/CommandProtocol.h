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
#include "transport/RadioTypes.h"

namespace arp::cmd {

static constexpr uint8_t COMMAND_PROTOCOL_VERSION = 1;
static constexpr size_t MAX_COMMAND_LINE = 512;
static constexpr size_t MAX_RESPONSE_LINE = 768;
static constexpr size_t MAX_PAIRINGS = 4;
static constexpr uint32_t CHALLENGE_TTL_MS = 30000;
static constexpr uint32_t PAIRING_TIMEOUT_MS = 60000;
static constexpr uint32_t PAIR_GESTURE_MS = 1500;
static constexpr uint32_t RESET_GESTURE_MS = 5000;
/// How long a face-down hold keeps radio (BLE) pairing open for a pair_begin (radio protocol).
static constexpr uint32_t RADIO_PAIR_WINDOW_MS = 60000;
static constexpr float FACE_DOWN_Z_G = -0.8f;

/// How a pairing or a pairing reset is confirmed (ADR 0002, revised 2026-12-04).
/// Host: the USB-connected host confirms (the user clicks Confirm in Studio); the default.
/// FaceDown: the stricter opt-in mode; only the physical face-down hold confirms.
enum class ConfirmMode : uint8_t { Host = 0, FaceDown = 1 };

/// Where a command line arrived from. Pairing-reset and confirmation-mode operations are USB-only;
/// pairing itself is USB or BLE.
enum class Transport : uint8_t { Usb = 0, Radio = 1 };

/// Whether a radio link has proven it holds a pairing key (the session handshake). Commands on a
/// Session link are authenticated by the session itself, so they carry no challenge or MAC.
enum class LinkAuth : uint8_t { None = 0, Session = 1 };

/// Where one command came from: the link, whether it is an authenticated session, and the
/// pairing slot that session proved.
struct Origin {
  uint8_t link = LINK_USB;
  LinkAuth auth = LinkAuth::None;
  int slot = -1;
};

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
  /// Persists the radio settings (Wi-Fi credentials and radio mode). Returns false when not persisted.
  virtual bool save_radio(const RadioSettings& radio) {
    (void)radio;
    return false;
  }
  /// Writes one complete record to a radio link (the framing and encryption are the link's).
  /// `link` is LINK_ALL for an event that goes to every link.
  virtual void write_link_line(uint8_t link, const char* line, size_t len) {
    (void)link;
    (void)line;
    (void)len;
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
  /// Stable board id (the USB serial number: 16 uppercase hex digits); empty when unknown.
  char board_id[17] = {};
  /// True when the NINA radio module answered at boot.
  bool radio_present = false;
  /// Wi-Fi credentials and radio mode, loaded from flash at boot.
  RadioSettings radio;
  /// What the radio is doing now, and the Wi-Fi link state. Written by the radio manager.
  RadioActive radio_active = RadioActive::Off;
  WifiState wifi_state = WifiState::None;
  uint32_t wifi_ip = 0;  // a.b.c.d as a host-order number
  int8_t wifi_rssi = 0;
  /// Raised whenever the radio settings change, so the radio manager re-reads them.
  uint32_t radio_rev = 0;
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
  /// Handles one complete command line that arrived on a radio link (the radio layer has already
  /// framed it, and decrypted it when the link is an authenticated session). Replies go to
  /// Platform::write_link_line for that link.
  void handle_radio_line(const Origin& origin, const char* line, size_t len);
  /// A radio link closed: a pairing begun over it is abandoned.
  void on_link_closed(uint8_t link);
  /// The pairing slot of a host key, or -1.
  int pairing_slot(const uint8_t host_pub[32]) const { return find_pairing(host_pub); }
  /// The pairing key of a slot (valid while the slot is used), or nullptr.
  const uint8_t* pairing_key(int slot) const;
  /// True while `slot` still holds `host_pub`'s pairing (it can be revoked while a session runs).
  bool pairing_valid(int slot, const uint8_t host_pub[32]) const;
  /// Whether a face-down hold has opened radio pairing and it is still open.
  bool radio_pairing_open() const { return _window_open; }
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
    /// The link that began it; a radio pairing is confirmed only on that link, after a fresh hold.
    uint8_t link = LINK_USB;
    bool released = false;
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

  void handle_line(char* line, size_t len, const Origin& origin);
  void respond_ok(uint32_t id, const char* op, const char* result_json);
  void respond_error(uint32_t id, const char* op, const char* error, int code);
  void emit_event(const char* event);
  void write_reply(const char* line, size_t len);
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
  uint8_t _reply_link = LINK_USB;
  bool _window_open = false;
  uint32_t _window_started_ms = 0;
  bool _arm_face_down = false;
  bool _arm_spent = false;
  uint32_t _arm_since_ms = 0;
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
