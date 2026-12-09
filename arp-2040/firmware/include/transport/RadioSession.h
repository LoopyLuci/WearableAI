/**
 * @file RadioSession.h
 * @brief The authenticated, encrypted session that carries the command channel over BLE and Wi-Fi.
 *
 * Portable C++17 (no Arduino dependencies), so it is unit-tested on a host compiler. The radio
 * glue (ArduinoBLE, WiFiNINA) only moves bytes in and out through LinkIo. See
 * arp-2040/docs/docs/radio-protocol.md for the wire format.
 *
 * Summary: the link is a byte stream of frames `len:u16le | type:u8 | payload`. An unpaired peer
 * may send PLAIN frames (one JSON command line each) for `info` and the start of pairing only.
 * A paired host proves the pairing key in a mutual challenge/response (HELLO, CHALLENGE, AUTH,
 * keyed BLAKE2b), after which every frame is ChaCha20-Poly1305 with a strictly increasing counter
 * (replay, reordering and truncation close the link) and carries one command or reply line.
 */
#ifndef TRANSPORT_RADIOSESSION_H
#define TRANSPORT_RADIOSESSION_H

#include <cstddef>
#include <cstdint>

#include "transport/CommandProtocol.h"

namespace arp::radio {

/// The largest frame body (type byte plus payload) a link accepts or sends.
static constexpr size_t MAX_BODY = 900;
static constexpr size_t TAG_BYTES = 16;
/// How long a started handshake may take before it is dropped, and how many bad proofs close a link.
static constexpr uint32_t HANDSHAKE_TIMEOUT_MS = 10000;
static constexpr uint8_t MAX_AUTH_FAILURES = 3;

enum FrameType : uint8_t {
  FRAME_PLAIN = 0x01,      // one JSON command or reply line, unauthenticated (info, pairing only)
  FRAME_HELLO = 0x10,      // host -> device: host_pub[32] || client_nonce[16]
  FRAME_CHALLENGE = 0x11,  // device -> host: device_nonce[16] || device_proof[32]
  FRAME_AUTH = 0x12,       // host -> device: host_proof[32]
  FRAME_REJECT = 0x13,     // device -> host: reason[1]
  FRAME_DATA = 0x20,       // counter:u32le || ciphertext || tag[16]; plaintext is one JSON line
};

enum RejectReason : uint8_t {
  REJECT_NOT_PAIRED = 1,
  REJECT_BAD_PROOF = 2,
  REJECT_BAD_FRAME = 3,
};

/// Derived values, exposed so hosts and tests can check the exact bytes.
struct SessionKeys {
  uint8_t c2d[32];  // host to device
  uint8_t d2c[32];  // device to host
};

/// `BLAKE2b-256(key = K, label || host_pub || device_pub || client_nonce || device_nonce)`.
/// `device_side` selects the label: the device proves itself first, then the host.
void handshake_proof(const uint8_t key[32], bool device_side, const uint8_t host_pub[32],
                     const uint8_t device_pub[32], const uint8_t client_nonce[16],
                     const uint8_t device_nonce[16], uint8_t out[32]);
/// Session keys: `BLAKE2b-256(key = K, label || client_nonce || device_nonce)`, one per direction.
void derive_session_keys(const uint8_t key[32], const uint8_t client_nonce[16],
                         const uint8_t device_nonce[16], SessionKeys& out);
/// Seals one DATA frame body into `out` (type, counter, ciphertext, tag). Returns its length, or 0
/// when the plaintext is too long.
size_t seal_data(const uint8_t key[32], uint32_t counter, const uint8_t* plain, size_t plain_len,
                 uint8_t* out, size_t out_cap);
/// Opens a DATA frame body. Returns the plaintext length, or -1 when the tag does not verify.
/// The counter is `*counter_out`; the caller checks that it is the one it expects.
int open_data(const uint8_t key[32], const uint8_t* body, size_t body_len, uint32_t* counter_out,
              uint8_t* plain_out, size_t plain_cap);

/// What a link needs from the radio glue.
class LinkIo {
 public:
  virtual ~LinkIo() = default;
  /// Queues the bytes of one complete frame (length prefix included). False when it does not fit.
  virtual bool send(const uint8_t* data, size_t len) = 0;
  /// Drops the connection.
  virtual void close() = 0;
};

enum class LinkState : uint8_t { Idle = 0, Challenged = 1, Secure = 2 };

/// One radio connection (the BLE central, or the TCP client).
class RadioLink {
 public:
  RadioLink(uint8_t link_id, cmd::CommandProcessor& processor, cmd::Platform& platform,
            LinkIo& io);

  /// A peer connected: forget everything from the previous one.
  void on_open();
  /// The peer went away.
  void on_close();
  /// Raw bytes from the peer; any number, any split.
  void feed(const uint8_t* data, size_t len);
  /// Writes one reply, event or telemetry line to the peer: a DATA frame once the session is
  /// secure, a PLAIN frame before that. Returns false when it was not queued.
  bool send_line(const char* line, size_t len);
  /// Drops the connection after a failure the peer cannot recover from (a full queue, bad frame).
  void fail() { protocol_error(); }
  /// Drops expired handshakes and sessions whose pairing was revoked. Call from the main loop.
  void tick();

  bool open() const { return _open; }
  bool secure() const { return _state == LinkState::Secure; }
  LinkState state() const { return _state; }
  uint8_t id() const { return _id; }

 private:
  void on_frame(const uint8_t* body, size_t len);
  void on_hello(const uint8_t* payload, size_t len);
  void on_auth(const uint8_t* payload, size_t len);
  void on_data(const uint8_t* body, size_t len);
  bool send_frame(const uint8_t* body, size_t len);
  void reject(uint8_t reason);
  void protocol_error();
  void wipe_session();

  uint8_t _id;
  cmd::CommandProcessor& _processor;
  cmd::Platform& _platform;
  LinkIo& _io;
  bool _open = false;
  LinkState _state = LinkState::Idle;
  uint8_t _failures = 0;
  uint32_t _challenged_ms = 0;
  // Frame assembly.
  uint8_t _rx[2 + MAX_BODY] = {};
  size_t _rx_len = 0;
  // Handshake and session.
  int _slot = -1;
  uint8_t _host_pub[32] = {};
  uint8_t _client_nonce[16] = {};
  uint8_t _device_nonce[16] = {};
  SessionKeys _keys = {};
  uint32_t _rx_counter = 0;
  uint32_t _tx_counter = 0;
  uint8_t _plain[MAX_BODY] = {};
  uint8_t _tx[2 + MAX_BODY] = {};
};

/// Owns the links, routes the processor's output to them, and fans telemetry out.
class RadioHub : public cmd::Platform {
 public:
  /// Wraps the board's own platform: everything is forwarded, and `write_link_line` is taken
  /// over so replies and events reach the right link.
  explicit RadioHub(cmd::Platform& inner) : _inner(inner) {}

  void attach(uint8_t link_id, RadioLink* link) {
    if (link_id < cmd::LINK_COUNT) _links[link_id] = link;
  }

  // cmd::Platform
  uint32_t now_ms() override { return _inner.now_ms(); }
  void random_bytes(uint8_t* out, size_t len) override { _inner.random_bytes(out, len); }
  void write_line(const char* line, size_t len) override { _inner.write_line(line, len); }
  bool save_confirm_mode(cmd::ConfirmMode mode) override { return _inner.save_confirm_mode(mode); }
  bool save_calibration(const cal::Calibration& calibration) override {
    return _inner.save_calibration(calibration);
  }
  bool save_radio(const cmd::RadioSettings& radio) override { return _inner.save_radio(radio); }
  void write_link_line(uint8_t link, const char* line, size_t len) override;

  enum class Telemetry : uint8_t { Imu = 0, Caps = 1 };
  /// Sends a telemetry line to every secure link whose own rate limit allows it.
  void send_telemetry(Telemetry kind, const char* line, size_t len);
  /// Minimum milliseconds between telemetry lines of one kind on one link (0 sends every one).
  void set_min_interval(uint8_t link, Telemetry kind, uint32_t ms) {
    if (link < cmd::LINK_COUNT) _min_interval[link][static_cast<uint8_t>(kind)] = ms;
  }

 private:
  cmd::Platform& _inner;
  RadioLink* _links[cmd::LINK_COUNT] = {};
  uint32_t _min_interval[cmd::LINK_COUNT][2] = {};
  uint32_t _last_sent[cmd::LINK_COUNT][2] = {};
  bool _sent_once[cmd::LINK_COUNT][2] = {};
};

}  // namespace arp::radio

#endif  // TRANSPORT_RADIOSESSION_H
