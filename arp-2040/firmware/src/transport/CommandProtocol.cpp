/**
 * @file CommandProtocol.cpp
 * @brief Portable implementation of the arp2040 command channel (v1).
 */
#include "transport/CommandProtocol.h"

#include <ArduinoJson.h>
#include <monocypher.h>

#include <cstdio>
#include <cstring>

namespace arp::cmd {

namespace {

// Numeric codes mirror arp::ErrorCode so hosts can share one table.
constexpr int CODE_NOT_READY = -1;
constexpr int CODE_INVALID_PARAMETER = -3;
constexpr int CODE_INVALID_STATE = -4;
constexpr int CODE_BUSY = -6;
constexpr int CODE_SIGNATURE_INVALID = -9;
constexpr int CODE_MEMORY_INSUFFICIENT = -11;
constexpr int CODE_UNSUPPORTED_VERSION = -12;
constexpr int CODE_TIMEOUT = -5;

constexpr char MAC_MARKER[] = ",\"mac\":\"";
constexpr size_t MAC_MARKER_LEN = sizeof(MAC_MARKER) - 1;
constexpr size_t MAC_HEX_LEN = 64;
constexpr char PAIR_KEY_LABEL[] = "arp2040-pair-v1";
constexpr char PAIR_CODE_LABEL[] = "arp2040-pair-code-v1";
constexpr char CMD_MAC_LABEL[] = "arp2040-cmd-v1\n";
constexpr char FIRMWARE_VERSION[] = "0.5.0";
constexpr char OPS_JSON[] =
    "[\"ping\",\"info\",\"status\",\"challenge\",\"set_stream\",\"pair_begin\","
    "\"pair_confirm\",\"pair_cancel\",\"unpair\",\"reset_pairings\",\"reset_confirm\","
    "\"set_confirm_mode\",\"cal_get\",\"cal_set\",\"cal_reset\",\"wifi_set\",\"wifi_clear\","
    "\"wifi_status\",\"radio_set\"]";

const char* const KNOWN_OPS[] = {"ping",          "info",          "status",
                                 "challenge",     "set_stream",    "pair_begin",
                                 "pair_confirm",  "pair_cancel",   "unpair",
                                 "reset_pairings", "reset_confirm", "set_confirm_mode",
                                 "cal_get",       "cal_set",       "cal_reset",
                                 "wifi_set",      "wifi_clear",    "wifi_status",
                                 "radio_set"};

// Operations that reset every pairing or change how pairing is confirmed: USB only.
bool usb_only(const char* op) {
  return std::strcmp(op, "reset_pairings") == 0 || std::strcmp(op, "reset_confirm") == 0 ||
         std::strcmp(op, "set_confirm_mode") == 0;
}

// Pairing itself: USB, or BLE after a face-down hold has opened radio pairing. Never Wi-Fi.
bool pairing_op(const char* op) {
  return std::strcmp(op, "pair_begin") == 0 || std::strcmp(op, "pair_confirm") == 0;
}

// Operations that point the board at a Wi-Fi network: the wired or the Bluetooth link, never
// a session that arrived over the network the credentials describe.
bool provisioning_op(const char* op) {
  return std::strcmp(op, "wifi_set") == 0 || std::strcmp(op, "wifi_clear") == 0;
}

// What a radio peer that has not proven a pairing key may ask.
bool open_radio_op(const char* op) {
  return std::strcmp(op, "info") == 0 || std::strcmp(op, "ping") == 0 || pairing_op(op) ||
         std::strcmp(op, "pair_cancel") == 0;
}

// Wi-Fi network name: 1 to 32 printable characters.
bool valid_ssid(const char* text) {
  if (text == nullptr) return false;
  const size_t len = std::strlen(text);
  if (len == 0 || len > WIFI_SSID_MAX) return false;
  for (size_t i = 0; i < len; ++i) {
    const unsigned char c = static_cast<unsigned char>(text[i]);
    if (c < 0x20 || c == 0x7F) return false;
  }
  return true;
}

// WPA2 pre-shared key: 8 to 63 printable ASCII characters, or exactly 64 hex digits.
bool valid_psk(const char* text) {
  if (text == nullptr) return false;
  const size_t len = std::strlen(text);
  if (len == 64) {
    for (size_t i = 0; i < len; ++i) {
      const char c = text[i];
      const bool hex = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
      if (!hex) return false;
    }
    return true;
  }
  if (len < 8 || len > 63) return false;
  for (size_t i = 0; i < len; ++i) {
    const unsigned char c = static_cast<unsigned char>(text[i]);
    if (c < 0x20 || c > 0x7E) return false;
  }
  return true;
}

const char* wifi_label(const DeviceState& state) {
  if (!state.radio.wifi_configured) return "none";
  if (state.wifi_state == WifiState::None) return "configured";
  return wifi_state_name(state.wifi_state);
}

const char* known_op(const char* op) {
  if (op == nullptr) return "";
  for (const char* candidate : KNOWN_OPS) {
    if (std::strcmp(candidate, op) == 0) return candidate;
  }
  return "";
}

bool constant_time_equal(const uint8_t* a, const uint8_t* b, size_t len) {
  uint8_t diff = 0;
  for (size_t i = 0; i < len; ++i) diff |= static_cast<uint8_t>(a[i] ^ b[i]);
  return diff == 0;
}

bool read_hex_field(JsonVariantConst value, uint8_t* out, size_t out_len) {
  const char* text = value.as<const char*>();
  if (text == nullptr) return false;
  return from_hex(text, std::strlen(text), out, out_len);
}

// Reads a JSON number into `out` (integers are accepted as numbers too).
bool read_float(JsonVariantConst value, float& out) {
  if (!value.is<float>() && !value.is<long>()) return false;
  out = value.as<float>();
  return true;
}

bool read_triple(JsonVariantConst value, float out[3]) {
  const JsonArrayConst array = value.as<JsonArrayConst>();
  if (array.isNull() || array.size() != 3) return false;
  float parsed[3];
  for (size_t i = 0; i < 3; ++i) {
    if (!read_float(array[i], parsed[i])) return false;
  }
  std::memcpy(out, parsed, sizeof(parsed));
  return true;
}

// Applies the members present in `args` to `cal` (a partial update). Unknown members and
// wrong types fail the whole update; ranges are checked afterwards by cal::validate.
bool apply_calibration_args(JsonObjectConst args, cal::Calibration& cal, bool& persist) {
  persist = true;
  size_t known = 0;
  for (JsonPairConst member : args) {
    const char* key = member.key().c_str();
    const JsonVariantConst value = member.value();
    bool ok = false;
    if (std::strcmp(key, "ab") == 0) {
      ok = read_triple(value, cal.accel_bias);
    } else if (std::strcmp(key, "as") == 0) {
      ok = read_triple(value, cal.accel_scale);
    } else if (std::strcmp(key, "gb") == 0) {
      ok = read_triple(value, cal.gyro_bias);
    } else if (std::strcmp(key, "mount") == 0) {
      ok = cal::parse_mount(value.as<const char*>(), cal.mount);
    } else if (std::strcmp(key, "lpf_hz") == 0) {
      ok = read_float(value, cal.lpf_hz);
    } else if (std::strcmp(key, "rate_hz") == 0) {
      ok = value.is<uint16_t>() && cal::valid_rate(value.as<uint16_t>());
      if (ok) cal.rate_hz = value.as<uint16_t>();
    } else if (std::strcmp(key, "roll0") == 0) {
      ok = read_float(value, cal.roll0_deg);
    } else if (std::strcmp(key, "pitch0") == 0) {
      ok = read_float(value, cal.pitch0_deg);
    } else if (std::strcmp(key, "stride_m") == 0) {
      ok = read_float(value, cal.stride_m);
    } else if (std::strcmp(key, "height_cm") == 0) {
      ok = value.is<uint16_t>();
      if (ok) cal.height_cm = value.as<uint16_t>();
    } else if (std::strcmp(key, "speed_scale") == 0) {
      ok = read_float(value, cal.speed_scale);
    } else if (std::strcmp(key, "persist") == 0) {
      ok = value.is<bool>();
      if (ok) persist = value.as<bool>();
      if (ok) continue;  // not a calibration member
    }
    if (!ok) return false;
    ++known;
  }
  return known > 0 && cal::validate(cal);
}

bool elapsed(uint32_t now, uint32_t since, uint32_t duration) {
  return static_cast<uint32_t>(now - since) >= duration;
}

}  // namespace

const char* confirm_mode_name(ConfirmMode mode) {
  return mode == ConfirmMode::FaceDown ? "face_down" : "host";
}

const char* radio_mode_name(RadioMode mode) {
  switch (mode) {
    case RadioMode::Ble:
      return "ble";
    case RadioMode::Wifi:
      return "wifi";
    default:
      return "auto";
  }
}

const char* radio_active_name(RadioActive active) {
  switch (active) {
    case RadioActive::Ble:
      return "ble";
    case RadioActive::Wifi:
      return "wifi";
    default:
      return "off";
  }
}

const char* wifi_state_name(WifiState state) {
  switch (state) {
    case WifiState::Connecting:
      return "connecting";
    case WifiState::Connected:
      return "connected";
    case WifiState::Failed:
      return "failed";
    default:
      return "none";
  }
}

void to_hex(const uint8_t* data, size_t len, char* out) {
  static const char digits[] = "0123456789abcdef";
  for (size_t i = 0; i < len; ++i) {
    out[i * 2] = digits[data[i] >> 4];
    out[i * 2 + 1] = digits[data[i] & 0x0F];
  }
  out[len * 2] = '\0';
}

bool from_hex(const char* hex, size_t hex_len, uint8_t* out, size_t out_len) {
  if (hex == nullptr || hex_len != out_len * 2) return false;
  for (size_t i = 0; i < out_len; ++i) {
    uint8_t value = 0;
    for (size_t j = 0; j < 2; ++j) {
      const char c = hex[i * 2 + j];
      uint8_t nibble;
      if (c >= '0' && c <= '9') {
        nibble = static_cast<uint8_t>(c - '0');
      } else if (c >= 'a' && c <= 'f') {
        nibble = static_cast<uint8_t>(c - 'a' + 10);
      } else {
        return false;  // Lowercase only: one canonical encoding.
      }
      value = static_cast<uint8_t>((value << 4) | nibble);
    }
    out[i] = value;
  }
  return true;
}

CommandProcessor::CommandProcessor(Platform& platform, DeviceState& state)
    : _platform(platform), _state(state) {}

void CommandProcessor::begin() { generate_identity(); }

void CommandProcessor::generate_identity() {
  _platform.random_bytes(_device_priv, sizeof(_device_priv));
  crypto_x25519_public_key(_device_pub, _device_priv);
}

void CommandProcessor::derive_key(const uint8_t shared[32], const uint8_t host_pub[32],
                                  const uint8_t device_pub[32], uint8_t out_key[32]) {
  crypto_blake2b_ctx ctx;
  crypto_blake2b_keyed_init(&ctx, 32, shared, 32);
  crypto_blake2b_update(&ctx, reinterpret_cast<const uint8_t*>(PAIR_KEY_LABEL),
                        sizeof(PAIR_KEY_LABEL) - 1);
  crypto_blake2b_update(&ctx, host_pub, 32);
  crypto_blake2b_update(&ctx, device_pub, 32);
  crypto_blake2b_final(&ctx, out_key);
}

uint32_t CommandProcessor::comparison_code(const uint8_t host_pub[32],
                                           const uint8_t device_pub[32]) {
  uint8_t digest[32];
  crypto_blake2b_ctx ctx;
  crypto_blake2b_init(&ctx, 32);
  crypto_blake2b_update(&ctx, reinterpret_cast<const uint8_t*>(PAIR_CODE_LABEL),
                        sizeof(PAIR_CODE_LABEL) - 1);
  crypto_blake2b_update(&ctx, host_pub, 32);
  crypto_blake2b_update(&ctx, device_pub, 32);
  crypto_blake2b_final(&ctx, digest);
  const uint32_t value = (static_cast<uint32_t>(digest[0]) << 24) |
                         (static_cast<uint32_t>(digest[1]) << 16) |
                         (static_cast<uint32_t>(digest[2]) << 8) | digest[3];
  return value % 1000000u;
}

void CommandProcessor::command_mac(const uint8_t key[32], const char* prefix, size_t len,
                                   uint8_t out[32]) {
  crypto_blake2b_ctx ctx;
  crypto_blake2b_keyed_init(&ctx, 32, key, 32);
  crypto_blake2b_update(&ctx, reinterpret_cast<const uint8_t*>(CMD_MAC_LABEL),
                        sizeof(CMD_MAC_LABEL) - 1);
  crypto_blake2b_update(&ctx, reinterpret_cast<const uint8_t*>(prefix), len);
  crypto_blake2b_final(&ctx, out);
}

size_t CommandProcessor::pairing_count() const {
  size_t count = 0;
  for (const Pairing& pairing : _pairings) count += pairing.used ? 1 : 0;
  return count;
}

int CommandProcessor::find_pairing(const uint8_t host_pub[32]) const {
  for (size_t i = 0; i < MAX_PAIRINGS; ++i) {
    if (_pairings[i].used && constant_time_equal(_pairings[i].host_pub, host_pub, 32)) {
      return static_cast<int>(i);
    }
  }
  return -1;
}

void CommandProcessor::push_bytes(const uint8_t* data, size_t len, Transport transport) {
  _reply_link = LINK_USB;
  if (len > 0 && transport != _line_transport) {
    // Never splice bytes from two transports into one command line.
    _line_len = 0;
    _discarding = false;
    _line_transport = transport;
  }
  for (size_t i = 0; i < len; ++i) {
    const char c = static_cast<char>(data[i]);
    if (c == '\n') {
      if (_discarding) {
        _discarding = false;
        ++_rx;
        ++_rejected;
        respond_error(0, "", "line_too_long", CODE_INVALID_PARAMETER);
      } else if (_line_len > 0) {
        if (_line[_line_len - 1] == '\r') --_line_len;
        _line[_line_len] = '\0';
        if (_line_len > 0) {
          Origin origin;
          if (_line_transport == Transport::Radio) origin.link = LINK_TCP;  // strictest radio rules
          handle_line(_line, _line_len, origin);
          crypto_wipe(_line, sizeof(_line));  // a wifi_set line carries the network key
        }
      }
      _line_len = 0;
    } else if (!_discarding) {
      if (_line_len == MAX_COMMAND_LINE) {
        _line_len = 0;
        _discarding = true;
      } else {
        _line[_line_len++] = c;
      }
    }
  }
}

void CommandProcessor::on_host_session(bool connected) {
  if (connected == _host_connected) return;
  _host_connected = connected;
  ++_session;
  if (_line_transport == Transport::Usb) {
    _line_len = 0;
    _discarding = false;
  }
  // A pairing begun over USB is bound to that USB session; one begun over BLE is not.
  if (_pending.active && _pending.link == LINK_USB) {
    crypto_wipe(&_pending, sizeof(_pending));
    emit_event("pair_cancelled");
  }
  if (_reset.active) {
    crypto_wipe(&_reset, sizeof(_reset));
    emit_event("reset_cancelled");
  }
}

void CommandProcessor::on_link_closed(uint8_t link) {
  if (link == LINK_USB) return;
  if (_pending.active && _pending.link == link) {
    crypto_wipe(&_pending, sizeof(_pending));
    emit_event("pair_cancelled");
  }
}

const uint8_t* CommandProcessor::pairing_key(int slot) const {
  if (slot < 0 || slot >= static_cast<int>(MAX_PAIRINGS) || !_pairings[slot].used) return nullptr;
  return _pairings[slot].key;
}

bool CommandProcessor::pairing_valid(int slot, const uint8_t host_pub[32]) const {
  if (slot < 0 || slot >= static_cast<int>(MAX_PAIRINGS) || !_pairings[slot].used) return false;
  return constant_time_equal(_pairings[slot].host_pub, host_pub, 32);
}

void CommandProcessor::handle_radio_line(const Origin& origin, const char* line, size_t len) {
  _reply_link = origin.link;
  if (len == 0) return;
  if (len > MAX_COMMAND_LINE) {
    ++_rx;
    ++_rejected;
    respond_error(0, "", "line_too_long", CODE_INVALID_PARAMETER);
    return;
  }
  char buffer[MAX_COMMAND_LINE + 1];
  std::memcpy(buffer, line, len);
  buffer[len] = '\0';
  handle_line(buffer, len, origin);
  crypto_wipe(buffer, sizeof(buffer));
}

void CommandProcessor::reset_all_pairings() {
  for (Pairing& pairing : _pairings) crypto_wipe(&pairing, sizeof(pairing));
  crypto_wipe(&_challenge, sizeof(_challenge));
  crypto_wipe(_device_priv, sizeof(_device_priv));
  generate_identity();
  crypto_wipe(&_reset, sizeof(_reset));
}

bool CommandProcessor::verify_mac(const char* line, size_t len, const uint8_t key[32]) const {
  // The MAC must be the final member: <prefix>,"mac":"<64 hex>"}
  const size_t suffix = MAC_MARKER_LEN + MAC_HEX_LEN + 2;
  if (len <= suffix) return false;
  const size_t prefix_len = len - suffix;
  if (std::memcmp(line + prefix_len, MAC_MARKER, MAC_MARKER_LEN) != 0) return false;
  if (line[len - 2] != '"' || line[len - 1] != '}') return false;
  uint8_t claimed[32];
  if (!from_hex(line + prefix_len + MAC_MARKER_LEN, MAC_HEX_LEN, claimed, sizeof(claimed))) {
    return false;
  }
  uint8_t expected[32];
  command_mac(key, line, prefix_len, expected);
  const bool ok = constant_time_equal(claimed, expected, sizeof(expected));
  crypto_wipe(expected, sizeof(expected));
  return ok;
}

void CommandProcessor::handle_line(char* line, size_t len, const Origin& origin) {
  _reply_link = origin.link;
  ++_rx;
  JsonDocument doc;
  // const input forces ArduinoJson's copy mode so the raw bytes stay intact for MAC checks.
  const DeserializationError parse_error = deserializeJson(
      doc, static_cast<const char*>(line), len, DeserializationOption::NestingLimit(3));
  if (parse_error || !doc.is<JsonObjectConst>()) {
    ++_rejected;
    respond_error(0, "", "bad_frame", CODE_INVALID_PARAMETER);
    return;
  }
  const JsonObjectConst command = doc.as<JsonObjectConst>();
  const JsonVariantConst id_value = command["id"];
  if (!id_value.is<uint32_t>() || id_value.as<uint32_t>() == 0 ||
      id_value.as<uint32_t>() > 0x7FFFFFFFu) {
    ++_rejected;
    respond_error(0, "", "bad_frame", CODE_INVALID_PARAMETER);
    return;
  }
  const uint32_t id = id_value.as<uint32_t>();
  const char* op = known_op(command["op"].as<const char*>());
  if (!command["v"].is<int>() || command["v"].as<int>() != COMMAND_PROTOCOL_VERSION) {
    ++_rejected;
    respond_error(id, op, "bad_version", CODE_UNSUPPORTED_VERSION);
    return;
  }
  if (op[0] == '\0') {
    ++_rejected;
    respond_error(id, "", "unknown_op", CODE_INVALID_PARAMETER);
    return;
  }
  if (usb_only(op) && origin.link != LINK_USB) {
    ++_rejected;
    respond_error(id, op, "usb_required", CODE_SIGNATURE_INVALID);
    return;
  }
  if ((pairing_op(op) || provisioning_op(op)) && origin.link == LINK_TCP) {
    ++_rejected;
    respond_error(id, op, "usb_or_ble_required", CODE_SIGNATURE_INVALID);
    return;
  }
  if (origin.link != LINK_USB && origin.auth != LinkAuth::Session && !open_radio_op(op)) {
    // A radio peer that has not proven a pairing key gets info and the start of pairing only.
    ++_rejected;
    respond_error(id, op, "session_required", CODE_SIGNATURE_INVALID);
    return;
  }
  const JsonObjectConst args = command["args"].as<JsonObjectConst>();
  const uint32_t now = _platform.now_ms();
  char buffer[MAX_RESPONSE_LINE];
  const char* mode = confirm_mode_name(_state.confirm_mode);
  const bool session = origin.auth == LinkAuth::Session;

  if (std::strcmp(op, "ping") == 0) {
    std::snprintf(buffer, sizeof(buffer), "{\"uptime_ms\":%lu}", static_cast<unsigned long>(now));
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "info") == 0) {
    char pub_hex[65];
    to_hex(_device_pub, 32, pub_hex);
    std::snprintf(buffer, sizeof(buffer),
                  "{\"device\":\"nano-rp2040-connect\",\"firmware\":\"%s\",\"commands\":%u,"
                  "\"ops\":%s,\"device_pub\":\"%s\",\"paired_hosts\":%u,"
                  "\"pairing_persistence\":\"ram\",\"radios\":\"%s\",\"rng\":\"%s\","
                  "\"confirm_mode\":\"%s\",\"pairing_transport\":\"%s\",\"board\":\"%s\","
                  "\"radio\":\"%s\",\"radio_mode\":\"%s\",\"wifi\":\"%s\"}",
                  FIRMWARE_VERSION, static_cast<unsigned>(COMMAND_PROTOCOL_VERSION), OPS_JSON,
                  pub_hex, static_cast<unsigned>(pairing_count()),
                  _state.radio_present ? "ble+wifi" : "disabled",
                  _state.rng_healthy ? "ok" : "unavailable", mode,
                  _state.radio_present ? "usb+ble" : "usb", _state.board_id,
                  radio_active_name(_state.radio_active),
                  radio_mode_name(static_cast<RadioMode>(_state.radio.mode)), wifi_label(_state));
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "status") == 0) {
    std::snprintf(buffer, sizeof(buffer),
                  "{\"imu\":%s,\"stream\":%s,\"rate_hz\":%u,\"samples\":%lu,"
                  "\"commands_received\":%lu,\"commands_rejected\":%lu,"
                  "\"pairing_pending\":%s,\"reset_pending\":%s,\"confirm_mode\":\"%s\"}",
                  _state.imu_ready ? "true" : "false", _state.stream_enabled ? "true" : "false",
                  static_cast<unsigned>(_state.sample_rate_hz),
                  static_cast<unsigned long>(_state.samples_sent),
                  static_cast<unsigned long>(_rx), static_cast<unsigned long>(_rejected),
                  _pending.active ? "true" : "false", _reset.active ? "true" : "false", mode);
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "challenge") == 0) {
    _platform.random_bytes(_challenge.nonce, sizeof(_challenge.nonce));
    _challenge.active = true;
    _challenge.issued_ms = now;
    char nonce_hex[33];
    to_hex(_challenge.nonce, sizeof(_challenge.nonce), nonce_hex);
    std::snprintf(buffer, sizeof(buffer), "{\"nonce\":\"%s\",\"ttl_ms\":%lu}", nonce_hex,
                  static_cast<unsigned long>(CHALLENGE_TTL_MS));
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "cal_get") == 0) {
    if (cal::to_json(_state.calibration, _state.calibration_persisted, buffer, sizeof(buffer)) == 0) {
      respond_error(id, op, "response_too_large", CODE_MEMORY_INSUFFICIENT);
      return;
    }
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "pair_cancel") == 0) {
    // Cancels whatever confirmation is pending: a pairing or a pairing reset. A radio link can
    // cancel only the pairing it began itself.
    bool was_active = false;
    if (origin.link == LINK_USB) {
      was_active = _pending.active || _reset.active;
      crypto_wipe(&_pending, sizeof(_pending));
      crypto_wipe(&_reset, sizeof(_reset));
    } else if (_pending.active && _pending.link == origin.link) {
      was_active = true;
      crypto_wipe(&_pending, sizeof(_pending));
    }
    std::snprintf(buffer, sizeof(buffer), "{\"cancelled\":%s}", was_active ? "true" : "false");
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "reset_pairings") == 0) {
    if (_pending.active) {
      ++_rejected;
      respond_error(id, op, "busy", CODE_BUSY);
      return;
    }
    _reset = PendingReset{};
    _reset.active = true;
    _reset.started_ms = now;
    _reset.session = _session;
    _platform.random_bytes(_reset.nonce, sizeof(_reset.nonce));
    char reset_hex[33];
    to_hex(_reset.nonce, sizeof(_reset.nonce), reset_hex);
    std::snprintf(buffer, sizeof(buffer),
                  "{\"confirm\":\"%s\",\"reset_nonce\":\"%s\",\"hold_ms\":%lu,\"timeout_ms\":%lu}",
                  mode, reset_hex, static_cast<unsigned long>(RESET_GESTURE_MS),
                  static_cast<unsigned long>(PAIRING_TIMEOUT_MS));
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "reset_confirm") == 0) {
    // Host confirmation of a reset requested in this USB session (the user confirmed in Studio).
    uint8_t reset_nonce[16];
    if (!read_hex_field(args["reset_nonce"], reset_nonce, sizeof(reset_nonce))) {
      ++_rejected;
      respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
      return;
    }
    if (!_reset.active || _reset.session != _session ||
        !constant_time_equal(_reset.nonce, reset_nonce, sizeof(reset_nonce))) {
      ++_rejected;
      respond_error(id, op, "no_pending_reset", CODE_INVALID_STATE);
      return;
    }
    if (_state.confirm_mode == ConfirmMode::FaceDown) {
      ++_rejected;
      respond_error(id, op, "confirm_required", CODE_NOT_READY);
      return;
    }
    reset_all_pairings();
    respond_ok(id, op, "{\"reset\":true,\"paired_hosts\":0}");
    emit_event("pairings_reset");
    return;
  }
  if (std::strcmp(op, "pair_begin") == 0) {
    uint8_t host_pub[32];
    if (!read_hex_field(args["host_pub"], host_pub, sizeof(host_pub))) {
      ++_rejected;
      respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
      return;
    }
    if (origin.link != LINK_USB && !_window_open) {
      // BLE pairing needs the user to open it first by holding the board face down.
      ++_rejected;
      respond_error(id, op, "pair_window_closed", CODE_NOT_READY);
      return;
    }
    if (_reset.active || _pending.active) {
      ++_rejected;
      respond_error(id, op, "busy", CODE_BUSY);
      return;
    }
    if (!_state.rng_healthy) {
      ++_rejected;
      respond_error(id, op, "rng_unavailable", CODE_NOT_READY);
      return;
    }
    if (find_pairing(host_pub) < 0 && pairing_count() >= MAX_PAIRINGS) {
      ++_rejected;
      respond_error(id, op, "too_many_pairings", CODE_MEMORY_INSUFFICIENT);
      return;
    }
    uint8_t shared[32];
    crypto_x25519(shared, _device_priv, host_pub);
    const uint8_t zero[32] = {};
    if (constant_time_equal(shared, zero, sizeof(shared))) {
      crypto_wipe(shared, sizeof(shared));
      ++_rejected;
      respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
      return;
    }
    _pending = PendingPairing{};
    _pending.active = true;
    _pending.started_ms = now;
    _pending.session = _session;
    _pending.link = origin.link;
    if (origin.link != LINK_USB) _window_open = false;  // one pairing per opening
    std::memcpy(_pending.host_pub, host_pub, 32);
    derive_key(shared, host_pub, _device_pub, _pending.key);
    crypto_wipe(shared, sizeof(shared));
    _platform.random_bytes(_pending.nonce, sizeof(_pending.nonce));
    char pub_hex[65];
    char nonce_hex[33];
    to_hex(_device_pub, 32, pub_hex);
    to_hex(_pending.nonce, sizeof(_pending.nonce), nonce_hex);
    std::snprintf(buffer, sizeof(buffer),
                  "{\"device_pub\":\"%s\",\"code\":\"%06lu\",\"pair_nonce\":\"%s\","
                  "\"confirm\":\"%s\",\"hold_ms\":%lu,\"timeout_ms\":%lu}",
                  pub_hex, static_cast<unsigned long>(comparison_code(host_pub, _device_pub)),
                  nonce_hex, origin.link == LINK_USB ? mode : "face_down",
                  static_cast<unsigned long>(PAIR_GESTURE_MS),
                  static_cast<unsigned long>(PAIRING_TIMEOUT_MS));
    respond_ok(id, op, buffer);
    return;
  }

  // Remaining operations are authenticated. On USB (and for pair_confirm anywhere) they carry
  // "host", "nonce" and a trailing "mac"; on a radio link the session handshake already proved
  // the pairing key and every frame is authenticated, so none of that is needed.
  uint8_t host_pub[32] = {};
  uint8_t nonce[16] = {};
  if (std::strcmp(op, "pair_confirm") == 0 || !session) {
    if (!read_hex_field(command["host"], host_pub, sizeof(host_pub)) ||
        !read_hex_field(command["nonce"], nonce, sizeof(nonce))) {
      ++_rejected;
      respond_error(id, op, "unauthorized", CODE_SIGNATURE_INVALID);
      return;
    }
  }

  if (std::strcmp(op, "pair_confirm") == 0) {
    const bool same_origin =
        _pending.link == origin.link && (origin.link != LINK_USB || _pending.session == _session);
    if (!_pending.active || !same_origin || !constant_time_equal(_pending.host_pub, host_pub, 32) ||
        !constant_time_equal(_pending.nonce, nonce, sizeof(nonce))) {
      ++_rejected;
      respond_error(id, op, "no_pending_pairing", CODE_INVALID_STATE);
      return;
    }
    if (!verify_mac(line, len, _pending.key)) {
      // Fail closed: a bad proof abandons this pairing attempt.
      crypto_wipe(&_pending, sizeof(_pending));
      ++_rejected;
      respond_error(id, op, "unauthorized", CODE_SIGNATURE_INVALID);
      return;
    }
    // Host mode: this MAC-proven request, sent only after the user confirmed in Studio, is the
    // confirmation. Face-down mode, and every pairing begun over BLE, also need the physical hold.
    if ((_state.confirm_mode == ConfirmMode::FaceDown || _pending.link != LINK_USB) &&
        !_pending.confirmed) {
      ++_rejected;
      respond_error(id, op, "confirm_required", CODE_NOT_READY);
      return;
    }
    int slot = find_pairing(host_pub);
    if (slot < 0) {
      for (size_t i = 0; i < MAX_PAIRINGS; ++i) {
        if (!_pairings[i].used) {
          slot = static_cast<int>(i);
          break;
        }
      }
    }
    if (slot < 0) {
      crypto_wipe(&_pending, sizeof(_pending));
      ++_rejected;
      respond_error(id, op, "too_many_pairings", CODE_MEMORY_INSUFFICIENT);
      return;
    }
    Pairing& pairing = _pairings[slot];
    pairing.used = true;
    std::memcpy(pairing.host_pub, host_pub, 32);
    std::memcpy(pairing.key, _pending.key, 32);
    crypto_wipe(&_pending, sizeof(_pending));
    std::snprintf(buffer, sizeof(buffer), "{\"paired\":true,\"paired_hosts\":%u}",
                  static_cast<unsigned>(pairing_count()));
    respond_ok(id, op, buffer);
    return;
  }

  int slot = -1;
  if (session) {
    // The link's own handshake is the proof; make sure the pairing it used is still there.
    slot = origin.slot;
    if (slot < 0 || slot >= static_cast<int>(MAX_PAIRINGS) || !_pairings[slot].used) {
      ++_rejected;
      respond_error(id, op, "not_paired", CODE_NOT_READY);
      return;
    }
  } else {
    slot = find_pairing(host_pub);
    if (slot < 0) {
      ++_rejected;
      respond_error(id, op, "not_paired", CODE_NOT_READY);
      return;
    }
    // One verification attempt per challenge: consume it before checking anything else.
    const bool challenge_ok = _challenge.active &&
                              !elapsed(now, _challenge.issued_ms, CHALLENGE_TTL_MS) &&
                              constant_time_equal(_challenge.nonce, nonce, sizeof(nonce));
    crypto_wipe(&_challenge, sizeof(_challenge));
    if (!challenge_ok) {
      ++_rejected;
      respond_error(id, op, "stale_challenge", CODE_TIMEOUT);
      return;
    }
    if (!verify_mac(line, len, _pairings[slot].key)) {
      ++_rejected;
      respond_error(id, op, "unauthorized", CODE_SIGNATURE_INVALID);
      return;
    }
  }

  if (std::strcmp(op, "unpair") == 0) {
    crypto_wipe(&_pairings[slot], sizeof(Pairing));
    std::snprintf(buffer, sizeof(buffer), "{\"paired_hosts\":%u}",
                  static_cast<unsigned>(pairing_count()));
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "set_confirm_mode") == 0) {
    const char* requested = args["mode"].as<const char*>();
    ConfirmMode next;
    if (requested != nullptr && std::strcmp(requested, "host") == 0) {
      next = ConfirmMode::Host;
    } else if (requested != nullptr && std::strcmp(requested, "face_down") == 0) {
      next = ConfirmMode::FaceDown;
    } else {
      ++_rejected;
      respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
      return;
    }
    if (_pending.active || _reset.active) {
      ++_rejected;
      respond_error(id, op, "busy", CODE_BUSY);
      return;
    }
    _state.confirm_mode = next;
    const bool persisted = _platform.save_confirm_mode(next);
    std::snprintf(buffer, sizeof(buffer), "{\"confirm_mode\":\"%s\",\"persisted\":%s}",
                  confirm_mode_name(next), persisted ? "true" : "false");
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "cal_set") == 0 || std::strcmp(op, "cal_reset") == 0) {
    cal::Calibration next = _state.calibration;
    bool persist = true;
    if (std::strcmp(op, "cal_reset") == 0) {
      next = cal::Calibration{};
      if (!args.isNull()) {
        const JsonVariantConst p = args["persist"];
        if (!p.isNull() && !p.is<bool>()) {
          ++_rejected;
          respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
          return;
        }
        if (p.is<bool>()) persist = p.as<bool>();
      }
    } else if (args.isNull() || !apply_calibration_args(args, next, persist)) {
      ++_rejected;
      respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
      return;
    }
    next.rev = _state.calibration.rev + 1;
    const bool rate_changed = next.rate_hz != _state.calibration.rate_hz;
    _state.calibration = next;
    if (rate_changed) _state.sample_rate_hz = next.rate_hz;
    _state.calibration_persisted = persist && _platform.save_calibration(next);
    if (cal::to_json(_state.calibration, _state.calibration_persisted, buffer, sizeof(buffer)) == 0) {
      respond_error(id, op, "response_too_large", CODE_MEMORY_INSUFFICIENT);
      return;
    }
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "wifi_set") == 0) {
    const char* ssid = args["ssid"].as<const char*>();
    const char* psk = args["psk"].as<const char*>();
    if (!valid_ssid(ssid) || !valid_psk(psk)) {
      ++_rejected;
      respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
      return;
    }
    RadioSettings next = _state.radio;
    next.wifi_configured = 1;
    std::memset(next.ssid, 0, sizeof(next.ssid));
    std::memset(next.psk, 0, sizeof(next.psk));
    std::memcpy(next.ssid, ssid, std::strlen(ssid));
    std::memcpy(next.psk, psk, std::strlen(psk));
    _state.radio = next;
    ++_state.radio_rev;
    // The key is never echoed, logged or counted: only whether it was kept.
    const bool persisted = _platform.save_radio(_state.radio);
    crypto_wipe(&next, sizeof(next));
    std::snprintf(buffer, sizeof(buffer), "{\"configured\":true,\"persisted\":%s,\"mode\":\"%s\"}",
                  persisted ? "true" : "false",
                  radio_mode_name(static_cast<RadioMode>(_state.radio.mode)));
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "wifi_clear") == 0) {
    RadioSettings next = _state.radio;
    next.wifi_configured = 0;
    std::memset(next.ssid, 0, sizeof(next.ssid));
    std::memset(next.psk, 0, sizeof(next.psk));
    _state.radio = next;
    ++_state.radio_rev;
    const bool persisted = _platform.save_radio(_state.radio);
    std::snprintf(buffer, sizeof(buffer), "{\"configured\":false,\"persisted\":%s}",
                  persisted ? "true" : "false");
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "wifi_status") == 0) {
    const uint32_t ip = _state.wifi_ip;
    std::snprintf(buffer, sizeof(buffer),
                  "{\"configured\":%s,\"ssid\":\"%s\",\"state\":\"%s\",\"ip\":\"%u.%u.%u.%u\","
                  "\"rssi\":%d,\"radio\":\"%s\",\"radio_mode\":\"%s\"}",
                  _state.radio.wifi_configured ? "true" : "false",
                  _state.radio.wifi_configured ? _state.radio.ssid : "",
                  wifi_label(_state), static_cast<unsigned>((ip >> 24) & 0xFF),
                  static_cast<unsigned>((ip >> 16) & 0xFF), static_cast<unsigned>((ip >> 8) & 0xFF),
                  static_cast<unsigned>(ip & 0xFF), static_cast<int>(_state.wifi_rssi),
                  radio_active_name(_state.radio_active),
                  radio_mode_name(static_cast<RadioMode>(_state.radio.mode)));
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "radio_set") == 0) {
    const char* requested = args["mode"].as<const char*>();
    RadioMode next;
    if (requested != nullptr && std::strcmp(requested, "auto") == 0) {
      next = RadioMode::Auto;
    } else if (requested != nullptr && std::strcmp(requested, "ble") == 0) {
      next = RadioMode::Ble;
    } else if (requested != nullptr && std::strcmp(requested, "wifi") == 0) {
      next = RadioMode::Wifi;
    } else {
      ++_rejected;
      respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
      return;
    }
    _state.radio.mode = static_cast<uint8_t>(next);
    ++_state.radio_rev;
    const bool persisted = _platform.save_radio(_state.radio);
    std::snprintf(buffer, sizeof(buffer), "{\"mode\":\"%s\",\"persisted\":%s}",
                  radio_mode_name(next), persisted ? "true" : "false");
    respond_ok(id, op, buffer);
    return;
  }
  if (std::strcmp(op, "set_stream") == 0) {
    const JsonVariantConst enabled = args["enabled"];
    const JsonVariantConst rate = args["rate_hz"];
    const uint16_t rate_hz = rate.is<uint16_t>() ? rate.as<uint16_t>() : 0;
    if (!enabled.is<bool>() ||
        !(rate_hz == 5 || rate_hz == 10 || rate_hz == 20 || rate_hz == 50)) {
      ++_rejected;
      respond_error(id, op, "bad_args", CODE_INVALID_PARAMETER);
      return;
    }
    if (enabled.as<bool>() && !_state.imu_ready) {
      ++_rejected;
      respond_error(id, op, "not_ready", CODE_NOT_READY);
      return;
    }
    _state.stream_enabled = enabled.as<bool>();
    _state.sample_rate_hz = rate_hz;
    std::snprintf(buffer, sizeof(buffer), "{\"stream\":%s,\"rate_hz\":%u,\"volatile\":true}",
                  _state.stream_enabled ? "true" : "false",
                  static_cast<unsigned>(_state.sample_rate_hz));
    respond_ok(id, op, buffer);
    return;
  }

  ++_rejected;
  respond_error(id, op, "unknown_op", CODE_INVALID_PARAMETER);
}

void CommandProcessor::on_accel_z(float az_g) {
  const uint32_t now = _platform.now_ms();
  const bool face_down = az_g <= FACE_DOWN_Z_G;
  // Radio pairing opens only on a deliberate hold: a board that merely lies face down is not
  // enough, and the hold has to be repeated (after a release) to confirm the pairing it opened.
  if (!face_down) {
    _arm_face_down = false;
    _arm_spent = false;
  } else if (!_state.radio_present || _arm_spent || _window_open || _pending.active ||
             _reset.active) {
    _arm_face_down = false;
  } else if (!_arm_face_down) {
    _arm_face_down = true;
    _arm_since_ms = now;
  } else if (elapsed(now, _arm_since_ms, PAIR_GESTURE_MS)) {
    _arm_spent = true;
    _arm_face_down = false;
    _window_open = true;
    _window_started_ms = now;
    emit_event("radio_pairing_open");
  }
  if (_pending.active && !_pending.confirmed) {
    if (!face_down) {
      _pending.face_down = false;
      _pending.released = true;
    } else if (_pending.link != LINK_USB && !_pending.released) {
      // Still the hold that opened radio pairing: it must be released and repeated.
    } else if (!_pending.face_down) {
      _pending.face_down = true;
      _pending.face_down_since = now;
    } else if (elapsed(now, _pending.face_down_since, PAIR_GESTURE_MS)) {
      _pending.confirmed = true;
      emit_event("pair_confirmed");
    }
  }
  if (_reset.active) {
    if (!face_down) {
      _reset.face_down = false;
    } else if (!_reset.face_down) {
      _reset.face_down = true;
      _reset.face_down_since = now;
    } else if (elapsed(now, _reset.face_down_since, RESET_GESTURE_MS)) {
      reset_all_pairings();
      emit_event("pairings_reset");
    }
  }
}

void CommandProcessor::tick() {
  const uint32_t now = _platform.now_ms();
  if (_challenge.active && elapsed(now, _challenge.issued_ms, CHALLENGE_TTL_MS)) {
    crypto_wipe(&_challenge, sizeof(_challenge));
  }
  if (_window_open && elapsed(now, _window_started_ms, RADIO_PAIR_WINDOW_MS)) {
    _window_open = false;
    emit_event("radio_pairing_closed");
  }
  if (_pending.active && elapsed(now, _pending.started_ms, PAIRING_TIMEOUT_MS)) {
    crypto_wipe(&_pending, sizeof(_pending));
    emit_event("pair_expired");
  }
  if (_reset.active && elapsed(now, _reset.started_ms, PAIRING_TIMEOUT_MS)) {
    crypto_wipe(&_reset, sizeof(_reset));
    emit_event("reset_expired");
  }
}

void CommandProcessor::respond_ok(uint32_t id, const char* op, const char* result_json) {
  char line[MAX_RESPONSE_LINE + 64];
  const int written = std::snprintf(line, sizeof(line),
                                    "{\"type\":\"resp\",\"id\":%lu,\"op\":\"%s\",\"ok\":true,"
                                    "\"result\":%s}",
                                    static_cast<unsigned long>(id), op, result_json);
  if (written > 0 && static_cast<size_t>(written) < sizeof(line)) {
    write_reply(line, static_cast<size_t>(written));
  } else {
    respond_error(id, op, "response_too_large", CODE_MEMORY_INSUFFICIENT);
  }
}

void CommandProcessor::respond_error(uint32_t id, const char* op, const char* error, int code) {
  char line[160];
  const int written = std::snprintf(line, sizeof(line),
                                    "{\"type\":\"resp\",\"id\":%lu,\"op\":\"%s\",\"ok\":false,"
                                    "\"error\":\"%s\",\"code\":%d}",
                                    static_cast<unsigned long>(id), op, error, code);
  if (written > 0 && static_cast<size_t>(written) < sizeof(line)) {
    write_reply(line, static_cast<size_t>(written));
  }
}

void CommandProcessor::write_reply(const char* line, size_t len) {
  if (_reply_link == LINK_USB) {
    _platform.write_line(line, len);
  } else {
    _platform.write_link_line(_reply_link, line, len);
  }
}

void CommandProcessor::emit_event(const char* event) {
  char line[96];
  const int written =
      std::snprintf(line, sizeof(line), "{\"type\":\"event\",\"event\":\"%s\"}", event);
  if (written > 0 && static_cast<size_t>(written) < sizeof(line)) {
    // Events carry no secrets: USB and every radio link hear them.
    _platform.write_line(line, static_cast<size_t>(written));
    _platform.write_link_line(LINK_ALL, line, static_cast<size_t>(written));
  }
}

}  // namespace arp::cmd
