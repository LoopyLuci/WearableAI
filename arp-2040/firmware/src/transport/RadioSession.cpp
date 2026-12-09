/**
 * @file RadioSession.cpp
 * @brief Portable implementation of the authenticated radio session (see RadioSession.h).
 */
#include "transport/RadioSession.h"

#include <monocypher.h>

#include <cstring>

namespace arp::radio {

namespace {

constexpr char LABEL_DEVICE_PROOF[] = "arp2040-radio-dev-v1\n";
constexpr char LABEL_HOST_PROOF[] = "arp2040-radio-host-v1\n";
constexpr char LABEL_C2D[] = "arp2040-radio-c2d-v1\n";
constexpr char LABEL_D2C[] = "arp2040-radio-d2c-v1\n";
constexpr size_t DATA_HEADER = 5;  // type + counter

void blake_update(crypto_blake2b_ctx* ctx, const char* label, size_t label_len) {
  crypto_blake2b_update(ctx, reinterpret_cast<const uint8_t*>(label), label_len);
}

void make_nonce(uint32_t counter, uint8_t nonce[12]) {
  std::memset(nonce, 0, 12);
  nonce[0] = static_cast<uint8_t>(counter);
  nonce[1] = static_cast<uint8_t>(counter >> 8);
  nonce[2] = static_cast<uint8_t>(counter >> 16);
  nonce[3] = static_cast<uint8_t>(counter >> 24);
}

}  // namespace

void handshake_proof(const uint8_t key[32], bool device_side, const uint8_t host_pub[32],
                     const uint8_t device_pub[32], const uint8_t client_nonce[16],
                     const uint8_t device_nonce[16], uint8_t out[32]) {
  crypto_blake2b_ctx ctx;
  crypto_blake2b_keyed_init(&ctx, 32, key, 32);
  if (device_side) {
    blake_update(&ctx, LABEL_DEVICE_PROOF, sizeof(LABEL_DEVICE_PROOF) - 1);
  } else {
    blake_update(&ctx, LABEL_HOST_PROOF, sizeof(LABEL_HOST_PROOF) - 1);
  }
  crypto_blake2b_update(&ctx, host_pub, 32);
  crypto_blake2b_update(&ctx, device_pub, 32);
  crypto_blake2b_update(&ctx, client_nonce, 16);
  crypto_blake2b_update(&ctx, device_nonce, 16);
  crypto_blake2b_final(&ctx, out);
}

void derive_session_keys(const uint8_t key[32], const uint8_t client_nonce[16],
                         const uint8_t device_nonce[16], SessionKeys& out) {
  for (int direction = 0; direction < 2; ++direction) {
    crypto_blake2b_ctx ctx;
    crypto_blake2b_keyed_init(&ctx, 32, key, 32);
    if (direction == 0) {
      blake_update(&ctx, LABEL_C2D, sizeof(LABEL_C2D) - 1);
    } else {
      blake_update(&ctx, LABEL_D2C, sizeof(LABEL_D2C) - 1);
    }
    crypto_blake2b_update(&ctx, client_nonce, 16);
    crypto_blake2b_update(&ctx, device_nonce, 16);
    crypto_blake2b_final(&ctx, direction == 0 ? out.c2d : out.d2c);
  }
}

size_t seal_data(const uint8_t key[32], uint32_t counter, const uint8_t* plain, size_t plain_len,
                 uint8_t* out, size_t out_cap) {
  const size_t total = DATA_HEADER + plain_len + TAG_BYTES;
  if (total > out_cap || total > MAX_BODY) return 0;
  out[0] = FRAME_DATA;
  out[1] = static_cast<uint8_t>(counter);
  out[2] = static_cast<uint8_t>(counter >> 8);
  out[3] = static_cast<uint8_t>(counter >> 16);
  out[4] = static_cast<uint8_t>(counter >> 24);
  uint8_t nonce[12];
  make_nonce(counter, nonce);
  crypto_aead_ctx ctx;
  crypto_aead_init_ietf(&ctx, key, nonce);
  crypto_aead_write(&ctx, out + DATA_HEADER, out + DATA_HEADER + plain_len, out, DATA_HEADER,
                    plain, plain_len);
  crypto_wipe(&ctx, sizeof(ctx));
  return total;
}

int open_data(const uint8_t key[32], const uint8_t* body, size_t body_len, uint32_t* counter_out,
              uint8_t* plain_out, size_t plain_cap) {
  if (body_len < DATA_HEADER + TAG_BYTES || body[0] != FRAME_DATA) return -1;
  const size_t plain_len = body_len - DATA_HEADER - TAG_BYTES;
  if (plain_len > plain_cap) return -1;
  const uint32_t counter = static_cast<uint32_t>(body[1]) | (static_cast<uint32_t>(body[2]) << 8) |
                           (static_cast<uint32_t>(body[3]) << 16) |
                           (static_cast<uint32_t>(body[4]) << 24);
  uint8_t nonce[12];
  make_nonce(counter, nonce);
  crypto_aead_ctx ctx;
  crypto_aead_init_ietf(&ctx, key, nonce);
  const int bad = crypto_aead_read(&ctx, plain_out, body + DATA_HEADER + plain_len, body,
                                   DATA_HEADER, body + DATA_HEADER, plain_len);
  crypto_wipe(&ctx, sizeof(ctx));
  if (bad != 0) return -1;
  *counter_out = counter;
  return static_cast<int>(plain_len);
}

RadioLink::RadioLink(uint8_t link_id, cmd::CommandProcessor& processor, cmd::Platform& platform,
                     LinkIo& io)
    : _id(link_id), _processor(processor), _platform(platform), _io(io) {}

void RadioLink::wipe_session() {
  crypto_wipe(&_keys, sizeof(_keys));
  crypto_wipe(_client_nonce, sizeof(_client_nonce));
  crypto_wipe(_device_nonce, sizeof(_device_nonce));
  crypto_wipe(_plain, sizeof(_plain));
  _state = LinkState::Idle;
  _slot = -1;
  _rx_counter = 0;
  _tx_counter = 0;
}

void RadioLink::on_open() {
  if (_open) on_close();
  wipe_session();
  _rx_len = 0;
  _failures = 0;
  _open = true;
}

void RadioLink::on_close() {
  if (!_open) return;
  _open = false;
  wipe_session();
  _rx_len = 0;
  _processor.on_link_closed(_id);
}

void RadioLink::protocol_error() {
  if (!_open) return;
  // Best effort: tell the peer why, then drop the connection.
  const uint8_t body[2] = {FRAME_REJECT, REJECT_BAD_FRAME};
  send_frame(body, sizeof(body));
  on_close();
  _io.close();
}

bool RadioLink::send_frame(const uint8_t* body, size_t len) {
  if (len == 0 || len > MAX_BODY) return false;
  _tx[0] = static_cast<uint8_t>(len);
  _tx[1] = static_cast<uint8_t>(len >> 8);
  std::memcpy(_tx + 2, body, len);
  return _io.send(_tx, 2 + len);
}

void RadioLink::reject(uint8_t reason) {
  const uint8_t body[2] = {FRAME_REJECT, reason};
  send_frame(body, sizeof(body));
}

void RadioLink::feed(const uint8_t* data, size_t len) {
  for (size_t i = 0; i < len && _open; ++i) {
    _rx[_rx_len++] = data[i];
    if (_rx_len < 2) continue;
    const size_t body_len = static_cast<size_t>(_rx[0]) | (static_cast<size_t>(_rx[1]) << 8);
    if (body_len == 0 || body_len > MAX_BODY) {
      protocol_error();
      return;
    }
    if (_rx_len == 2 + body_len) {
      _rx_len = 0;
      on_frame(_rx + 2, body_len);
    }
  }
}

void RadioLink::on_frame(const uint8_t* body, size_t len) {
  switch (body[0]) {
    case FRAME_PLAIN: {
      if (_state == LinkState::Secure) {
        protocol_error();  // plaintext never travels on a secure link
        return;
      }
      size_t n = len - 1;
      while (n > 0 && (body[n] == '\n' || body[n] == '\r')) --n;
      cmd::Origin origin;
      origin.link = _id;
      _processor.handle_radio_line(origin, reinterpret_cast<const char*>(body + 1), n);
      return;
    }
    case FRAME_HELLO:
      on_hello(body + 1, len - 1);
      return;
    case FRAME_AUTH:
      on_auth(body + 1, len - 1);
      return;
    case FRAME_DATA:
      on_data(body, len);
      return;
    default:
      protocol_error();
      return;
  }
}

void RadioLink::on_hello(const uint8_t* payload, size_t len) {
  if (len != 48 || _state == LinkState::Secure) {
    protocol_error();
    return;
  }
  std::memcpy(_host_pub, payload, 32);
  std::memcpy(_client_nonce, payload + 32, 16);
  _slot = _processor.pairing_slot(_host_pub);
  const uint8_t* key = _processor.pairing_key(_slot);
  if (key == nullptr) {
    _state = LinkState::Idle;
    reject(REJECT_NOT_PAIRED);
    if (++_failures >= MAX_AUTH_FAILURES) protocol_error();
    return;
  }
  _platform.random_bytes(_device_nonce, sizeof(_device_nonce));
  uint8_t body[1 + 16 + 32];
  body[0] = FRAME_CHALLENGE;
  std::memcpy(body + 1, _device_nonce, 16);
  handshake_proof(key, true, _host_pub, _processor.device_public_key(), _client_nonce,
                  _device_nonce, body + 17);
  _state = LinkState::Challenged;
  _challenged_ms = _platform.now_ms();
  send_frame(body, sizeof(body));
}

void RadioLink::on_auth(const uint8_t* payload, size_t len) {
  if (len != 32 || _state != LinkState::Challenged) {
    protocol_error();
    return;
  }
  const uint8_t* key = _processor.pairing_key(_slot);
  uint8_t expected[32];
  bool ok = false;
  if (key != nullptr) {
    handshake_proof(key, false, _host_pub, _processor.device_public_key(), _client_nonce,
                    _device_nonce, expected);
    ok = crypto_verify32(expected, payload) == 0;
    crypto_wipe(expected, sizeof(expected));
  }
  if (!ok) {
    wipe_session();
    reject(REJECT_BAD_PROOF);
    if (++_failures >= MAX_AUTH_FAILURES) protocol_error();
    return;
  }
  const int slot = _slot;
  derive_session_keys(key, _client_nonce, _device_nonce, _keys);
  crypto_wipe(_client_nonce, sizeof(_client_nonce));
  crypto_wipe(_device_nonce, sizeof(_device_nonce));
  _slot = slot;
  _state = LinkState::Secure;
  _failures = 0;
  _rx_counter = 0;
  _tx_counter = 0;
  static const char opened[] = "{\"type\":\"event\",\"event\":\"session_open\"}";
  send_line(opened, sizeof(opened) - 1);
}

void RadioLink::on_data(const uint8_t* body, size_t len) {
  if (_state != LinkState::Secure) {
    protocol_error();
    return;
  }
  uint32_t counter = 0;
  const int n = open_data(_keys.c2d, body, len, &counter, _plain, sizeof(_plain));
  if (n < 0 || counter != _rx_counter || _rx_counter == 0xFFFFFFFFu) {
    // A forged, replayed, dropped or reordered frame ends the session.
    protocol_error();
    return;
  }
  ++_rx_counter;
  cmd::Origin origin;
  origin.link = _id;
  origin.auth = cmd::LinkAuth::Session;
  origin.slot = _slot;
  _processor.handle_radio_line(origin, reinterpret_cast<const char*>(_plain),
                               static_cast<size_t>(n));
  crypto_wipe(_plain, sizeof(_plain));
  if (_open && !_processor.pairing_valid(_slot, _host_pub)) protocol_error();
}

bool RadioLink::send_line(const char* line, size_t len) {
  if (!_open || len == 0) return false;
  if (_state == LinkState::Secure) {
    uint8_t body[MAX_BODY];
    const size_t n = seal_data(_keys.d2c, _tx_counter, reinterpret_cast<const uint8_t*>(line), len,
                               body, sizeof(body));
    if (n == 0 || _tx_counter == 0xFFFFFFFFu) return false;
    if (!send_frame(body, n)) return false;
    ++_tx_counter;  // consumed only once the frame is queued, so the peer never sees a gap
    return true;
  }
  if (len + 1 > MAX_BODY) return false;
  uint8_t body[MAX_BODY];
  body[0] = FRAME_PLAIN;
  std::memcpy(body + 1, line, len);
  return send_frame(body, len + 1);
}

void RadioLink::tick() {
  if (!_open) return;
  if (_state == LinkState::Challenged &&
      static_cast<uint32_t>(_platform.now_ms() - _challenged_ms) >= HANDSHAKE_TIMEOUT_MS) {
    wipe_session();
  }
  if (_state == LinkState::Secure && !_processor.pairing_valid(_slot, _host_pub)) {
    protocol_error();
  }
}

void RadioHub::write_link_line(uint8_t link, const char* line, size_t len) {
  for (uint8_t i = 0; i < cmd::LINK_COUNT; ++i) {
    if (link != cmd::LINK_ALL && link != i) continue;
    RadioLink* l = _links[i];
    if (l == nullptr || !l->open()) continue;
    if (!l->send_line(line, len) && link != cmd::LINK_ALL) l->fail();
  }
}

void RadioHub::send_telemetry(Telemetry kind, const char* line, size_t len) {
  const uint8_t k = static_cast<uint8_t>(kind);
  const uint32_t now = _inner.now_ms();
  for (uint8_t i = 0; i < cmd::LINK_COUNT; ++i) {
    RadioLink* l = _links[i];
    if (l == nullptr || !l->secure()) continue;
    if (_sent_once[i][k] && static_cast<uint32_t>(now - _last_sent[i][k]) < _min_interval[i][k]) {
      continue;
    }
    if (l->send_line(line, len)) {  // a full queue just drops this sample
      _sent_once[i][k] = true;
      _last_sent[i][k] = now;
    }
  }
}

}  // namespace arp::radio
