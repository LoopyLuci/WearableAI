// Host-compiled tests for the radio session layer: framing, the mutual challenge/response, the
// encrypted frames and what each link may ask, BLE pairing, the radio scheduler and mDNS.
// Build: see tests/host/run_host_tests.py (g++ + gcc, ArduinoJson single header, Monocypher).
//
// Usage: test_radio_session <radio_session_v1.json> [--emit]
//   --emit writes the cross-language vectors to the given path instead of checking them.
#include "transport/CommandProtocol.h"
#include "transport/Mdns.h"
#include "transport/RadioScheduler.h"
#include "transport/RadioSession.h"

#include <ArduinoJson.h>
#include <monocypher.h>

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <sstream>
#include <string>
#include <vector>

using namespace arp::cmd;
using namespace arp::radio;

static int failures = 0;
#define CHECK(cond)                                                                    \
  do {                                                                                 \
    if (!(cond)) {                                                                     \
      std::fprintf(stderr, "%s:%d: CHECK failed: %s\n", __FILE__, __LINE__, #cond);    \
      ++failures;                                                                      \
    }                                                                                  \
  } while (0)

struct FakePlatform : Platform {
  uint32_t now = 1000;
  uint8_t counter = 0x40;
  std::vector<std::string> usb;
  int radio_saves = 0;
  RadioSettings saved_radio;
  uint32_t now_ms() override { return now; }
  void random_bytes(uint8_t* out, size_t len) override {
    for (size_t i = 0; i < len; ++i) out[i] = counter++;
  }
  void write_line(const char* line, size_t len) override { usb.emplace_back(line, len); }
  bool save_radio(const RadioSettings& radio) override {
    ++radio_saves;
    saved_radio = radio;
    return true;
  }
};

struct FakeIo : LinkIo {
  std::vector<uint8_t> out;
  bool closed = false;
  size_t capacity = 1 << 20;
  bool send(const uint8_t* data, size_t len) override {
    if (out.size() + len > capacity) return false;
    out.insert(out.end(), data, data + len);
    return true;
  }
  void close() override { closed = true; }
  // Splits what the link wrote into frame bodies.
  std::vector<std::vector<uint8_t>> frames() {
    std::vector<std::vector<uint8_t>> result;
    size_t at = 0;
    while (at + 2 <= out.size()) {
      const size_t n = out[at] | (out[at + 1] << 8);
      if (at + 2 + n > out.size()) break;
      result.emplace_back(out.begin() + at + 2, out.begin() + at + 2 + n);
      at += 2 + n;
    }
    out.clear();
    return result;
  }
};

static std::vector<uint8_t> wire(const std::vector<uint8_t>& body) {
  std::vector<uint8_t> result;
  result.push_back(static_cast<uint8_t>(body.size()));
  result.push_back(static_cast<uint8_t>(body.size() >> 8));
  result.insert(result.end(), body.begin(), body.end());
  return result;
}

static std::vector<uint8_t> plain_body(const std::string& line) {
  std::vector<uint8_t> body{FRAME_PLAIN};
  body.insert(body.end(), line.begin(), line.end());
  return body;
}

static std::string hex(const uint8_t* data, size_t len) {
  std::string out(len * 2, '0');
  to_hex(data, len, out.data());
  return out;
}

static std::vector<uint8_t> unhex(const std::string& text) {
  std::vector<uint8_t> out(text.size() / 2);
  CHECK(from_hex(text.c_str(), text.size(), out.data(), out.size()));
  return out;
}

// Everything the board has: a processor, the hub around the platform, and one link per radio.
struct Board {
  FakePlatform platform;
  RadioHub hub{platform};
  DeviceState state;
  CommandProcessor processor{hub, state};
  FakeIo ble_io, tcp_io;
  RadioLink ble{LINK_BLE, processor, hub, ble_io};
  RadioLink tcp{LINK_TCP, processor, hub, tcp_io};

  Board() {
    state.imu_ready = true;
    state.radio_present = true;
    std::strcpy(state.board_id, "E6614103E7A1B2C3");
    hub.attach(LINK_BLE, &ble);
    hub.attach(LINK_TCP, &tcp);
    processor.begin();
  }
  RadioLink& link(uint8_t id) { return id == LINK_BLE ? ble : tcp; }
  FakeIo& io(uint8_t id) { return id == LINK_BLE ? ble_io : tcp_io; }
};

// The host side of a session, written independently of the board's code paths.
struct Host {
  uint8_t priv[32];
  uint8_t pub[32];
  uint8_t key[32] = {};
  uint8_t client_nonce[16];
  uint8_t c2d[32] = {};
  uint8_t d2c[32] = {};
  uint32_t tx = 0;
  uint32_t rx = 0;
  uint32_t next_id = 1;

  explicit Host(uint8_t seed) {
    for (int i = 0; i < 32; ++i) priv[i] = static_cast<uint8_t>(seed + i);
    crypto_x25519_public_key(pub, priv);
    for (int i = 0; i < 16; ++i) client_nonce[i] = static_cast<uint8_t>(0xA0 + seed + i);
  }
  void derive(const uint8_t device_pub[32]) {
    uint8_t shared[32];
    crypto_x25519(shared, priv, device_pub);
    CommandProcessor::derive_key(shared, pub, device_pub, key);
  }
  std::vector<uint8_t> hello() const {
    std::vector<uint8_t> body{FRAME_HELLO};
    body.insert(body.end(), pub, pub + 32);
    body.insert(body.end(), client_nonce, client_nonce + 16);
    return body;
  }
  // Checks the board's proof, derives the session keys, returns the AUTH body (empty if bad).
  std::vector<uint8_t> answer(const std::vector<uint8_t>& challenge, const uint8_t device_pub[32]) {
    if (challenge.size() != 49 || challenge[0] != FRAME_CHALLENGE) return {};
    uint8_t expected[32];
    handshake_proof(key, true, pub, device_pub, client_nonce, challenge.data() + 1, expected);
    if (crypto_verify32(expected, challenge.data() + 17) != 0) return {};
    SessionKeys keys;
    derive_session_keys(key, client_nonce, challenge.data() + 1, keys);
    std::memcpy(c2d, keys.c2d, 32);
    std::memcpy(d2c, keys.d2c, 32);
    tx = 0;
    rx = 0;
    std::vector<uint8_t> body{FRAME_AUTH};
    uint8_t proof[32];
    handshake_proof(key, false, pub, device_pub, client_nonce, challenge.data() + 1, proof);
    body.insert(body.end(), proof, proof + 32);
    return body;
  }
  std::vector<uint8_t> data(const std::string& line) {
    uint8_t body[MAX_BODY];
    const size_t n = seal_data(c2d, tx++, reinterpret_cast<const uint8_t*>(line.data()), line.size(),
                               body, sizeof(body));
    return std::vector<uint8_t>(body, body + n);
  }
  std::string open(const std::vector<uint8_t>& body, bool* ok = nullptr) {
    uint32_t counter = 0;
    uint8_t plain[MAX_BODY];
    const int n = open_data(d2c, body.data(), body.size(), &counter, plain, sizeof(plain));
    const bool good = n >= 0 && counter == rx;
    if (ok) *ok = good;
    if (!good) return "";
    ++rx;
    return std::string(reinterpret_cast<char*>(plain), static_cast<size_t>(n));
  }
  std::string command(uint32_t id, const std::string& op, const std::string& args = "") {
    std::string line = "{\"v\":1,\"id\":" + std::to_string(id) + ",\"op\":\"" + op + "\"";
    if (!args.empty()) line += ",\"args\":" + args;
    return line + "}";
  }
};

static JsonDocument parse(const std::string& text) {
  JsonDocument doc;
  CHECK(!deserializeJson(doc, text));
  return doc;
}

// Pairs `host` over USB (host-confirmed) so the radio tests can start from a paired host.
static void pair_over_usb(Board& board, Host& host) {
  board.processor.on_host_session(true);
  const std::string begin = "{\"v\":1,\"id\":1,\"op\":\"pair_begin\",\"args\":{\"host_pub\":\"" +
                            hex(host.pub, 32) + "\"}}\n";
  board.processor.push_bytes(reinterpret_cast<const uint8_t*>(begin.data()), begin.size());
  JsonDocument r = parse(board.platform.usb.back());
  CHECK(r["ok"] == true);
  const std::string nonce = r["result"]["pair_nonce"].as<std::string>();
  host.derive(board.processor.device_public_key());
  std::string prefix = "{\"v\":1,\"id\":2,\"op\":\"pair_confirm\",\"host\":\"" + hex(host.pub, 32) +
                       "\",\"nonce\":\"" + nonce + "\"";
  uint8_t mac[32];
  CommandProcessor::command_mac(host.key, prefix.data(), prefix.size(), mac);
  const std::string confirm = prefix + ",\"mac\":\"" + hex(mac, 32) + "\"}\n";
  board.processor.push_bytes(reinterpret_cast<const uint8_t*>(confirm.data()), confirm.size());
  r = parse(board.platform.usb.back());
  CHECK(r["ok"] == true && r["result"]["paired"] == true);
}

// Runs the handshake on `link_id`; returns true when the board accepted it.
static bool handshake(Board& board, Host& host, uint8_t link_id) {
  board.link(link_id).on_open();
  board.io(link_id).out.clear();
  const auto hello = wire(host.hello());
  board.link(link_id).feed(hello.data(), hello.size());
  auto frames = board.io(link_id).frames();
  if (frames.size() != 1) return false;
  const auto auth = host.answer(frames[0], board.processor.device_public_key());
  if (auth.empty()) return false;
  const auto bytes = wire(auth);
  board.link(link_id).feed(bytes.data(), bytes.size());
  frames = board.io(link_id).frames();
  if (frames.size() != 1 || !board.link(link_id).secure()) return false;
  bool ok = false;
  const std::string first = host.open(frames[0], &ok);
  return ok && first.find("session_open") != std::string::npos;
}

// Sends one command on a secure link and returns the reply.
static JsonDocument ask(Board& board, Host& host, uint8_t link_id, const std::string& line) {
  const auto bytes = wire(host.data(line));
  board.link(link_id).feed(bytes.data(), bytes.size());
  auto frames = board.io(link_id).frames();
  const std::vector<uint8_t>* reply = nullptr;
  for (const auto& f : frames) {
    if (f[0] == FRAME_DATA) reply = &f;  // a closing REJECT can follow the reply
  }
  CHECK(reply != nullptr);
  if (reply == nullptr) return JsonDocument();
  bool ok = false;
  const std::string text = host.open(*reply, &ok);
  CHECK(ok);
  return parse(text);
}

static JsonDocument ask_plain(Board& board, uint8_t link_id, const std::string& line) {
  const auto bytes = wire(plain_body(line));
  board.io(link_id).out.clear();
  board.link(link_id).feed(bytes.data(), bytes.size());
  auto frames = board.io(link_id).frames();
  CHECK(!frames.empty());
  if (frames.empty()) return JsonDocument();
  CHECK(frames.back()[0] == FRAME_PLAIN);
  return parse(std::string(frames.back().begin() + 1, frames.back().end()));
}

static void secure_session_tests() {
  Board board;
  Host host(1);
  pair_over_usb(board, host);

  // An authenticated host opens a session over Wi-Fi and BLE, and commands need no challenge or MAC.
  CHECK(handshake(board, host, LINK_TCP));
  JsonDocument r = ask(board, host, LINK_TCP, host.command(10, "status"));
  CHECK(r["ok"] == true && r["op"] == "status");
  r = ask(board, host, LINK_TCP, host.command(11, "set_stream", R"({"enabled":true,"rate_hz":10})"));
  CHECK(r["ok"] == true && r["result"]["rate_hz"] == 10 && board.state.sample_rate_hz == 10);
  r = ask(board, host, LINK_TCP, host.command(12, "set_stream", R"({"enabled":true,"rate_hz":7})"));
  CHECK(r["error"] == "bad_args");

  // Replay of an old frame, a flipped bit, and a skipped counter each end the session.
  {
    const auto good = host.data(host.command(13, "ping"));
    const auto bytes = wire(good);
    board.tcp.feed(bytes.data(), bytes.size());
    CHECK(board.tcp.secure());
    board.tcp_io.frames();
    board.tcp.feed(bytes.data(), bytes.size());  // the same frame again
    CHECK(!board.tcp.open() && board.tcp_io.closed);
  }
  CHECK(handshake(board, host, LINK_TCP));
  {
    auto bad = host.data(host.command(14, "ping"));
    bad[7] ^= 0x01;  // a ciphertext bit
    const auto bytes = wire(bad);
    board.tcp.feed(bytes.data(), bytes.size());
    CHECK(!board.tcp.open());
  }
  CHECK(handshake(board, host, LINK_TCP));
  {
    host.data(host.command(15, "ping"));  // counter 0 is never sent
    const auto skipped = wire(host.data(host.command(16, "ping")));
    board.tcp.feed(skipped.data(), skipped.size());
    CHECK(!board.tcp.open());
  }
  // A frame from an older session does not decrypt in a new one.
  {
    CHECK(handshake(board, host, LINK_TCP));
    Host old = host;
    old.tx = 0;
    const auto old_frame = wire(old.data(old.command(17, "ping")));
    CHECK(handshake(board, host, LINK_TCP));
    board.tcp.feed(old_frame.data(), old_frame.size());
    CHECK(!board.tcp.open());
  }

  // Plaintext on a secure link ends it.
  CHECK(handshake(board, host, LINK_TCP));
  {
    const auto bytes = wire(plain_body(host.command(18, "ping")));
    board.tcp.feed(bytes.data(), bytes.size());
    CHECK(!board.tcp.open());
  }

  // A wrong proof is refused (and three of them close the link); the unpaired are turned away.
  {
    board.tcp.on_open();
    board.tcp_io.closed = false;
    board.tcp_io.out.clear();
    Host wrong(1);
    wrong.derive(board.processor.device_public_key());
    wrong.key[0] ^= 1;
    for (int i = 0; i < 3; ++i) {
      const auto hello = wire(wrong.hello());
      board.tcp.feed(hello.data(), hello.size());
      auto frames = board.tcp_io.frames();
      CHECK(frames.size() == 1 && frames[0][0] == FRAME_CHALLENGE);
      // The board's proof does not verify under the wrong key, so a host stops here; a rogue host
      // that sends an AUTH anyway is refused.
      CHECK(wrong.answer(frames[0], board.processor.device_public_key()).empty());
      // Built at full size, not grown from one byte: GCC 15 flags resize() on a 1-element vector (-Warray-bounds).
      std::vector<uint8_t> body(33, 0x55);
      body[0] = FRAME_AUTH;
      const auto auth = wire(body);
      board.tcp.feed(auth.data(), auth.size());
      frames = board.tcp_io.frames();
      CHECK(!frames.empty() && frames[0][0] == FRAME_REJECT && frames[0][1] == REJECT_BAD_PROOF);
    }
    CHECK(!board.tcp.open() && board.tcp_io.closed);
    Host stranger(77);
    board.tcp.on_open();
    board.tcp_io.closed = false;
    const auto hello = wire(stranger.hello());
    board.tcp.feed(hello.data(), hello.size());
    auto frames = board.tcp_io.frames();
    CHECK(frames.size() == 1 && frames[0][0] == FRAME_REJECT && frames[0][1] == REJECT_NOT_PAIRED);
    CHECK(!board.tcp.secure());
  }

  // Unpaired peers get info and nothing else; Wi-Fi never gets pairing.
  board.tcp.on_open();
  r = ask_plain(board, LINK_TCP, host.command(20, "info"));
  CHECK(r["ok"] == true && r["result"]["board"] == "E6614103E7A1B2C3");
  CHECK(r["result"]["radios"] == "ble+wifi" && r["result"]["pairing_transport"] == "usb+ble");
  r = ask_plain(board, LINK_TCP, host.command(21, "ping"));
  CHECK(r["ok"] == true);
  for (const char* op : {"status", "set_stream", "cal_get", "cal_set", "unpair", "wifi_status",
                         "radio_set", "challenge"}) {
    r = ask_plain(board, LINK_TCP, host.command(22, op));
    CHECK(r["ok"] == false && r["error"] == "session_required" && r["code"] == -9);
  }
  r = ask_plain(board, LINK_TCP, host.command(23, "pair_begin", R"({"host_pub":")" + hex(host.pub, 32) + "\"}"));
  CHECK(r["error"] == "usb_or_ble_required");
  r = ask_plain(board, LINK_TCP, host.command(24, "reset_pairings"));
  CHECK(r["error"] == "usb_required");

  // Even a secure Wi-Fi session cannot pair others, reset pairings, or change the Wi-Fi network.
  CHECK(handshake(board, host, LINK_TCP));
  r = ask(board, host, LINK_TCP, host.command(30, "pair_begin", R"({"host_pub":")" + hex(host.pub, 32) + "\"}"));
  CHECK(r["error"] == "usb_or_ble_required");
  r = ask(board, host, LINK_TCP, host.command(31, "wifi_set", R"({"ssid":"Home","psk":"correct horse"})"));
  CHECK(r["error"] == "usb_or_ble_required" && board.state.radio.wifi_configured == 0);
  r = ask(board, host, LINK_TCP, host.command(32, "reset_pairings"));
  CHECK(r["error"] == "usb_required");
  r = ask(board, host, LINK_TCP, host.command(33, "set_confirm_mode", R"({"mode":"face_down"})"));
  CHECK(r["error"] == "usb_required");
  r = ask(board, host, LINK_TCP, host.command(34, "radio_set", R"({"mode":"ble"})"));
  CHECK(r["ok"] == true && r["result"]["mode"] == "ble" && board.platform.saved_radio.mode == 1);
  r = ask(board, host, LINK_TCP, host.command(35, "radio_set", R"({"mode":"sideways"})"));
  CHECK(r["error"] == "bad_args");
  r = ask(board, host, LINK_TCP, host.command(36, "radio_set", R"({"mode":"auto"})"));
  CHECK(r["ok"] == true);

  // Wi-Fi credentials over a secure BLE session: validated, kept, never echoed.
  CHECK(handshake(board, host, LINK_BLE));
  const uint32_t rev = board.state.radio_rev;
  r = ask(board, host, LINK_BLE, host.command(40, "wifi_set", R"({"ssid":"Home Net","psk":"short"})"));
  CHECK(r["error"] == "bad_args" && board.state.radio.wifi_configured == 0);
  r = ask(board, host, LINK_BLE, host.command(41, "wifi_set", R"({"ssid":"","psk":"correct horse battery"})"));
  CHECK(r["error"] == "bad_args");
  r = ask(board, host, LINK_BLE, host.command(42, "wifi_set", R"({"ssid":"Home Net","psk":"correct horse battery"})"));
  CHECK(r["ok"] == true && r["result"]["configured"] == true && r["result"]["persisted"] == true);
  CHECK(board.state.radio_rev == rev + 1);
  CHECK(std::string(board.platform.saved_radio.ssid) == "Home Net" &&
        std::string(board.platform.saved_radio.psk) == "correct horse battery");
  {
    std::string reply;
    serializeJson(r, reply);
    CHECK(reply.find("correct horse") == std::string::npos);
  }
  r = ask(board, host, LINK_BLE, host.command(43, "wifi_status"));
  CHECK(r["ok"] == true && r["result"]["configured"] == true && r["result"]["ssid"] == "Home Net");
  {
    std::string reply;
    serializeJson(r, reply);
    CHECK(reply.find("correct horse") == std::string::npos && reply.find("psk") == std::string::npos);
  }
  // The key is not reachable by an unauthenticated peer, nor from `info`.
  board.tcp.on_open();
  r = ask_plain(board, LINK_TCP, host.command(44, "info"));
  {
    std::string reply;
    serializeJson(r, reply);
    CHECK(reply.find("correct horse") == std::string::npos && reply.find("Home Net") == std::string::npos);
    CHECK(r["result"]["wifi"] == "configured");
  }
  // 64 hex digits are a valid key too.
  r = ask(board, host, LINK_BLE, host.command(45, "wifi_set", R"({"ssid":"Net","psk":")" + std::string(64, 'a') + "\"}"));
  CHECK(r["ok"] == true);
  r = ask(board, host, LINK_BLE, host.command(46, "wifi_clear"));
  CHECK(r["ok"] == true && r["result"]["configured"] == false && board.state.radio.wifi_configured == 0);
  CHECK(board.platform.saved_radio.wifi_configured == 0 && board.platform.saved_radio.ssid[0] == '\0' &&
        board.platform.saved_radio.psk[0] == '\0');

  // Unpairing from the session closes it, and the next handshake is refused.
  r = ask(board, host, LINK_BLE, host.command(50, "unpair"));
  CHECK(r["ok"] == true && r["result"]["paired_hosts"] == 0);
  CHECK(!board.ble.open() && board.ble_io.closed);
  board.ble.on_open();
  const auto hello = wire(host.hello());
  board.ble.feed(hello.data(), hello.size());
  auto frames = board.ble_io.frames();
  CHECK(!frames.empty() && frames.back()[0] == FRAME_REJECT && frames.back()[1] == REJECT_NOT_PAIRED);
}

static void framing_tests() {
  Board board;
  Host host(2);
  pair_over_usb(board, host);

  // A frame split across many reads, and several frames in one read, both work.
  board.tcp.on_open();
  const auto hello = wire(host.hello());
  for (size_t i = 0; i < hello.size(); ++i) board.tcp.feed(&hello[i], 1);
  auto frames = board.tcp_io.frames();
  CHECK(frames.size() == 1 && frames[0][0] == FRAME_CHALLENGE);
  const auto auth = wire(host.answer(frames[0], board.processor.device_public_key()));
  std::vector<uint8_t> two = auth;
  board.tcp.feed(two.data(), two.size());
  CHECK(board.tcp.secure());
  board.tcp_io.frames();
  std::vector<uint8_t> both = wire(host.data(host.command(1, "ping")));
  const auto second = wire(host.data(host.command(2, "ping")));
  both.insert(both.end(), second.begin(), second.end());
  board.tcp.feed(both.data(), both.size());
  CHECK(board.tcp_io.frames().size() == 2);

  // A zero length, an oversized length, and an unknown type are protocol errors.
  const uint8_t zero[2] = {0, 0};
  board.tcp.on_open();
  board.tcp.feed(zero, 2);
  CHECK(!board.tcp.open());
  const uint8_t huge[2] = {0xFF, 0xFF};
  board.tcp.on_open();
  board.tcp.feed(huge, 2);
  CHECK(!board.tcp.open());
  board.tcp.on_open();
  const auto unknown = wire(std::vector<uint8_t>{0x7F, 1, 2});
  board.tcp.feed(unknown.data(), unknown.size());
  CHECK(!board.tcp.open());
  // A DATA frame before any handshake is refused.
  board.tcp.on_open();
  const auto early = wire(host.data(host.command(3, "ping")));
  board.tcp.feed(early.data(), early.size());
  CHECK(!board.tcp.open());

  // A handshake that is never finished expires; a new HELLO then starts clean.
  board.tcp.on_open();
  const auto h = wire(host.hello());
  board.tcp.feed(h.data(), h.size());
  CHECK(board.tcp.state() == LinkState::Challenged);
  board.platform.now += HANDSHAKE_TIMEOUT_MS + 1;
  board.tcp.tick();
  CHECK(board.tcp.state() == LinkState::Idle);

  // A full transmit queue drops telemetry but closes the link when a reply cannot be sent.
  CHECK(handshake(board, host, LINK_TCP));
  board.tcp_io.capacity = 0;
  board.hub.send_telemetry(RadioHub::Telemetry::Imu, "{\"type\":\"imu\"}", 14);
  CHECK(board.tcp.open());
  const auto cmd = wire(host.data(host.command(4, "ping")));
  board.tcp.feed(cmd.data(), cmd.size());
  CHECK(!board.tcp.open());
}

static void telemetry_tests() {
  Board board;
  Host host(3);
  pair_over_usb(board, host);
  CHECK(handshake(board, host, LINK_BLE));
  CHECK(handshake(board, host, LINK_TCP));
  board.hub.set_min_interval(LINK_BLE, RadioHub::Telemetry::Imu, 500);
  const std::string imu = R"({"type":"imu","seq":1,"timestamp_ms":1,"accel_g":[0,0,1],"gyro_dps":[0,0,0]})";
  board.hub.send_telemetry(RadioHub::Telemetry::Imu, imu.c_str(), imu.size());
  CHECK(board.ble_io.frames().size() == 1 && board.tcp_io.frames().size() == 1);
  board.platform.now += 100;
  board.hub.send_telemetry(RadioHub::Telemetry::Imu, imu.c_str(), imu.size());
  CHECK(board.ble_io.frames().empty() && board.tcp_io.frames().size() == 1);  // BLE is rate limited
  board.platform.now += 450;
  board.hub.send_telemetry(RadioHub::Telemetry::Imu, imu.c_str(), imu.size());
  CHECK(board.ble_io.frames().size() == 1);
  // An unauthenticated link never receives telemetry.
  board.tcp.on_open();
  board.tcp_io.out.clear();
  board.hub.send_telemetry(RadioHub::Telemetry::Imu, imu.c_str(), imu.size());
  CHECK(board.tcp_io.frames().empty());
}

// Drives the gestures that open and confirm BLE pairing.
static void hold_face_down(Board& board, uint32_t ms) {
  const uint32_t end = board.platform.now + ms;
  while (board.platform.now < end) {
    board.processor.on_accel_z(-1.0f);
    board.processor.tick();
    board.platform.now += 100;
  }
  board.processor.on_accel_z(-1.0f);
}

static void release(Board& board) {
  board.processor.on_accel_z(0.0f);
  board.platform.now += 100;
}

static void ble_pairing_tests() {
  Board board;
  Host host(4);
  board.ble.on_open();
  const std::string begin = host.command(1, "pair_begin", R"({"host_pub":")" + hex(host.pub, 32) + "\"}");

  // Nothing happens until the user holds the board face down.
  JsonDocument r = ask_plain(board, LINK_BLE, begin);
  CHECK(r["error"] == "pair_window_closed" && !board.processor.pairing_pending());
  board.platform.now += 200;
  board.processor.on_accel_z(-1.0f);  // merely lying face down is not a hold
  board.platform.now += 800;
  board.processor.on_accel_z(-1.0f);
  CHECK(!board.processor.radio_pairing_open());
  hold_face_down(board, 1700);
  CHECK(board.processor.radio_pairing_open());
  auto frames = board.ble_io.frames();
  bool heard_open = false;
  for (const auto& f : frames) {
    heard_open |= f[0] == FRAME_PLAIN && std::string(f.begin() + 1, f.end()).find("radio_pairing_open") != std::string::npos;
  }
  CHECK(heard_open);
  // The same hold does not confirm anything, and the window closes by itself.
  r = ask_plain(board, LINK_BLE, begin);
  CHECK(r["ok"] == true && r["result"]["confirm"] == "face_down" && board.processor.pairing_pending());
  const std::string code = r["result"]["code"].as<std::string>();
  char expect[8];
  std::snprintf(expect, sizeof(expect), "%06u",
                static_cast<unsigned>(CommandProcessor::comparison_code(host.pub, board.processor.device_public_key())));
  CHECK(code == expect);
  const std::string nonce = r["result"]["pair_nonce"].as<std::string>();
  host.derive(board.processor.device_public_key());
  CHECK(!board.processor.radio_pairing_open());  // one pairing per opening
  r = ask_plain(board, LINK_BLE, begin);
  CHECK(r["error"] == "pair_window_closed" || r["error"] == "busy");

  auto confirm_line = [&](uint32_t id) {
    std::string prefix = "{\"v\":1,\"id\":" + std::to_string(id) + ",\"op\":\"pair_confirm\",\"host\":\"" +
                         hex(host.pub, 32) + "\",\"nonce\":\"" + nonce + "\"";
    uint8_t mac[32];
    CommandProcessor::command_mac(host.key, prefix.data(), prefix.size(), mac);
    return prefix + ",\"mac\":\"" + hex(mac, 32) + "\"}";
  };
  // The hold that opened pairing keeps going: still not confirmed, even long after.
  hold_face_down(board, 3000);
  r = ask_plain(board, LINK_BLE, confirm_line(3));
  CHECK(r["error"] == "confirm_required");
  // Release and hold again, and it is confirmed; the host's own word is never enough on BLE.
  release(board);
  hold_face_down(board, 1700);
  r = ask_plain(board, LINK_BLE, confirm_line(4));
  CHECK(r["ok"] == true && r["result"]["paired"] == true && board.processor.pairing_count() == 1);

  // The new pairing opens a secure BLE session.
  CHECK(handshake(board, host, LINK_BLE));
  r = ask(board, host, LINK_BLE, host.command(5, "status"));
  CHECK(r["ok"] == true);

  // Over a secure BLE session another pairing needs a new opening too.
  r = ask(board, host, LINK_BLE, begin);
  CHECK(r["error"] == "pair_window_closed");
}

static void ble_pairing_edge_tests() {
  // The window expires, a closed link abandons its pairing, a wrong proof abandons it too, and a
  // USB session change does not cancel a pairing begun over BLE.
  Board board;
  Host host(5);
  const std::string begin = host.command(1, "pair_begin", R"({"host_pub":")" + hex(host.pub, 32) + "\"}");
  board.ble.on_open();
  release(board);
  hold_face_down(board, 1700);
  CHECK(board.processor.radio_pairing_open());
  board.platform.now += RADIO_PAIR_WINDOW_MS + 100;
  board.processor.tick();
  CHECK(!board.processor.radio_pairing_open());
  JsonDocument r = ask_plain(board, LINK_BLE, begin);
  CHECK(r["error"] == "pair_window_closed");

  release(board);
  hold_face_down(board, 1700);
  r = ask_plain(board, LINK_BLE, begin);
  CHECK(r["ok"] == true && board.processor.pairing_pending());
  board.processor.on_host_session(true);
  board.processor.on_host_session(false);
  CHECK(board.processor.pairing_pending());  // a USB session change does not touch a BLE pairing
  board.ble.on_close();
  CHECK(!board.processor.pairing_pending());  // but losing the link does

  // pair_cancel on a radio link cancels only the pairing that link began.
  board.ble.on_open();
  release(board);
  hold_face_down(board, 1700);
  r = ask_plain(board, LINK_BLE, begin);
  CHECK(r["ok"] == true);
  board.tcp.on_open();
  r = ask_plain(board, LINK_TCP, host.command(2, "pair_cancel"));
  CHECK(r["ok"] == true && r["result"]["cancelled"] == false && board.processor.pairing_pending());
  r = ask_plain(board, LINK_BLE, host.command(3, "pair_cancel"));
  CHECK(r["result"]["cancelled"] == true && !board.processor.pairing_pending());

  // A bad proof abandons the pairing; a USB pairing cannot be confirmed from the radio.
  release(board);
  hold_face_down(board, 1700);
  r = ask_plain(board, LINK_BLE, begin);
  const std::string nonce = r["result"]["pair_nonce"].as<std::string>();
  const std::string forged = "{\"v\":1,\"id\":4,\"op\":\"pair_confirm\",\"host\":\"" + hex(host.pub, 32) +
                             "\",\"nonce\":\"" + nonce + "\",\"mac\":\"" + std::string(64, '0') + "\"}";
  r = ask_plain(board, LINK_BLE, forged);
  CHECK(r["error"] == "unauthorized" && !board.processor.pairing_pending());
  board.processor.on_host_session(true);
  const std::string usb_begin = "{\"v\":1,\"id\":5,\"op\":\"pair_begin\",\"args\":{\"host_pub\":\"" + hex(host.pub, 32) + "\"}}\n";
  board.processor.push_bytes(reinterpret_cast<const uint8_t*>(usb_begin.data()), usb_begin.size());
  JsonDocument usb = parse(board.platform.usb.back());
  CHECK(usb["ok"] == true && usb["result"]["confirm"] == "host");
  host.derive(board.processor.device_public_key());
  const std::string usb_nonce = usb["result"]["pair_nonce"].as<std::string>();
  std::string prefix = "{\"v\":1,\"id\":6,\"op\":\"pair_confirm\",\"host\":\"" + hex(host.pub, 32) + "\",\"nonce\":\"" + usb_nonce + "\"";
  uint8_t mac[32];
  CommandProcessor::command_mac(host.key, prefix.data(), prefix.size(), mac);
  r = ask_plain(board, LINK_BLE, prefix + ",\"mac\":\"" + hex(mac, 32) + "\"}");
  CHECK(r["error"] == "no_pending_pairing" && board.processor.pairing_pending());
}

static void scheduler_tests() {
  RadioScheduler s;
  SchedulerInput in;
  in.radio_present = true;
  in.now_ms = 1000;
  // No NINA: nothing runs. No credentials: Bluetooth, always.
  in.radio_present = false;
  CHECK(s.update(in) == RadioActive::Off);
  in.radio_present = true;
  CHECK(s.update(in) == RadioActive::Ble);
  in.now_ms += 10 * 60 * 1000;
  CHECK(s.update(in) == RadioActive::Ble);
  // With credentials Auto starts on Wi-Fi, then shares the module.
  in.wifi_configured = true;
  RadioScheduler a;
  CHECK(a.update(in) == RadioActive::Wifi);
  in.wifi_connected = true;
  in.now_ms += WIFI_SLICE_MS - 1;
  CHECK(a.update(in) == RadioActive::Wifi);
  in.now_ms += 2;
  CHECK(a.update(in) == RadioActive::Ble);
  in.now_ms += BLE_SLICE_MS + 1;
  CHECK(a.update(in) == RadioActive::Wifi);
  // A connected peer is never cut off, and the slice resumes once it leaves.
  in.tcp_peer = true;
  in.now_ms += 5 * WIFI_SLICE_MS;
  CHECK(a.update(in) == RadioActive::Wifi);
  in.tcp_peer = false;
  CHECK(a.update(in) == RadioActive::Ble);
  in.ble_peer = true;
  in.now_ms += 5 * BLE_SLICE_MS;
  CHECK(a.update(in) == RadioActive::Ble);
  in.ble_peer = false;
  CHECK(a.update(in) == RadioActive::Wifi);
  // A USB host pins the current radio: switching would stall the wired telemetry.
  in.usb_host = true;
  in.now_ms += 10 * WIFI_SLICE_MS;
  CHECK(a.update(in) == RadioActive::Wifi);
  in.usb_host = false;
  CHECK(a.update(in) == RadioActive::Ble);
  in.now_ms += BLE_SLICE_MS + 1;
  CHECK(a.update(in) == RadioActive::Wifi);
  // Wi-Fi that does not associate gives Bluetooth a turn sooner.
  in.wifi_connected = false;
  in.now_ms += WIFI_UNCONNECTED_SLICE_MS + 1;
  CHECK(a.update(in) == RadioActive::Ble);
  // Pinned modes do not rotate; a pinned Wi-Fi board with no network falls back to Bluetooth.
  in.mode = RadioMode::Wifi;
  CHECK(a.update(in) == RadioActive::Wifi);
  in.now_ms += 10 * WIFI_SLICE_MS;
  CHECK(a.update(in) == RadioActive::Wifi);
  in.wifi_configured = false;
  CHECK(a.update(in) == RadioActive::Ble);
  in.wifi_configured = true;
  in.mode = RadioMode::Ble;
  CHECK(a.update(in) == RadioActive::Ble);
  in.now_ms += 10 * BLE_SLICE_MS;
  CHECK(a.update(in) == RadioActive::Ble);
}

static uint16_t be16(const uint8_t* p) { return static_cast<uint16_t>((p[0] << 8) | p[1]); }

static void mdns_tests() {
  arp::mdns::Service service;
  service.board_id = "E6614103E7A1B2C3";
  service.port = TCP_PORT;
  service.ip = (192u << 24) | (168u << 16) | (1u << 8) | 77u;
  char name[13];
  arp::mdns::instance_name(service.board_id, name);
  CHECK(std::string(name) == "WAI-E7A1B2C3");
  arp::mdns::host_name(service.board_id, name);
  CHECK(std::string(name) == "wai-e7a1b2c3");

  uint8_t packet[512];
  const size_t n = arp::mdns::build_response(service, packet, sizeof(packet));
  CHECK(n > 100 && n < sizeof(packet));
  CHECK(be16(packet + 2) == 0x8400 && be16(packet + 6) == 4);
  const std::string text(reinterpret_cast<char*>(packet), n);
  CHECK(text.find("_wearableai") != std::string::npos && text.find("id=E6614103E7A1B2C3") != std::string::npos);
  CHECK(text.find("proto=arp-radio1") != std::string::npos);
  // The A record ends the packet with the address, the SRV record carries the port.
  CHECK(packet[n - 4] == 192 && packet[n - 3] == 168 && packet[n - 2] == 1 && packet[n - 1] == 77);
  CHECK(be16(packet + n - 6) == 4);
  uint8_t tiny[40];
  CHECK(arp::mdns::build_response(service, tiny, sizeof(tiny)) == 0);

  // Queries: the service type, our instance and our host answer; others and responses do not.
  auto query = [](const std::string& dotted, uint16_t type) {
    std::vector<uint8_t> q = {0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0};
    size_t start = 0;
    while (start <= dotted.size()) {
      size_t dot = dotted.find('.', start);
      if (dot == std::string::npos) dot = dotted.size();
      q.push_back(static_cast<uint8_t>(dot - start));
      q.insert(q.end(), dotted.begin() + start, dotted.begin() + dot);
      start = dot + 1;
    }
    q.push_back(0);
    q.push_back(static_cast<uint8_t>(type >> 8));
    q.push_back(static_cast<uint8_t>(type));
    q.push_back(0);
    q.push_back(1);
    return q;
  };
  auto q = query("_wearableai._tcp.local", 12);
  CHECK(arp::mdns::is_query_for(service, q.data(), q.size()));
  q = query("_WearableAI._TCP.local", 255);
  CHECK(arp::mdns::is_query_for(service, q.data(), q.size()));
  q = query("wai-E7A1B2C3.local", 1);
  CHECK(arp::mdns::is_query_for(service, q.data(), q.size()));
  q = query("WAI-E7A1B2C3._wearableai._tcp.local", 33);
  CHECK(arp::mdns::is_query_for(service, q.data(), q.size()));
  q = query("_http._tcp.local", 12);
  CHECK(!arp::mdns::is_query_for(service, q.data(), q.size()));
  q = query("_wearableai._tcp.local", 28);  // AAAA: nothing to say
  CHECK(!arp::mdns::is_query_for(service, q.data(), q.size()));
  q = query("_wearableai._tcp.local", 12);
  q[2] = 0x84;  // the response bit
  CHECK(!arp::mdns::is_query_for(service, q.data(), q.size()));
  CHECK(!arp::mdns::is_query_for(service, q.data(), 5));
  std::vector<uint8_t> loop = {0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xC0, 12, 0, 12, 0, 1};
  CHECK(!arp::mdns::is_query_for(service, loop.data(), loop.size()));  // a compression loop is refused
}

// The vectors every implementation of the radio session checks (the Rust host, the Android app).
static std::string vector_json() {
  uint8_t host_priv[32], device_priv[32], host_pub[32], device_pub[32], shared[32], key[32];
  for (int i = 0; i < 32; ++i) {
    host_priv[i] = static_cast<uint8_t>(i);
    device_priv[i] = static_cast<uint8_t>(0x20 + i);
  }
  crypto_x25519_public_key(host_pub, host_priv);
  crypto_x25519_public_key(device_pub, device_priv);
  crypto_x25519(shared, host_priv, device_pub);
  CommandProcessor::derive_key(shared, host_pub, device_pub, key);
  uint8_t cn[16], dn[16];
  for (int i = 0; i < 16; ++i) {
    cn[i] = static_cast<uint8_t>(0x60 + i);
    dn[i] = static_cast<uint8_t>(0x80 + i);
  }
  uint8_t proof_d[32], proof_c[32];
  handshake_proof(key, true, host_pub, device_pub, cn, dn, proof_d);
  handshake_proof(key, false, host_pub, device_pub, cn, dn, proof_c);
  SessionKeys keys;
  derive_session_keys(key, cn, dn, keys);
  const std::string line_c2d = "{\"v\":1,\"id\":7,\"op\":\"status\"}";
  const std::string line_d2c = "{\"type\":\"resp\",\"id\":7,\"op\":\"status\",\"ok\":true,\"result\":{}}";
  uint8_t frame0[MAX_BODY], frame1[MAX_BODY];
  const size_t n0 = seal_data(keys.c2d, 0, reinterpret_cast<const uint8_t*>(line_c2d.data()), line_c2d.size(), frame0, sizeof(frame0));
  const size_t n1 = seal_data(keys.d2c, 5, reinterpret_cast<const uint8_t*>(line_d2c.data()), line_d2c.size(), frame1, sizeof(frame1));
  // The board's own mDNS announcement, for the host's parser.
  arp::mdns::Service service;
  service.board_id = "E6614103E7A1B2C3";
  service.port = TCP_PORT;
  service.ip = (192u << 24) | (168u << 16) | (1u << 8) | 77u;
  uint8_t announcement[512];
  const size_t announcement_len = arp::mdns::build_response(service, announcement, sizeof(announcement));
  JsonDocument doc;
  doc["description"] = "radio session v1: handshake proofs, session keys and DATA frames (generated by tests/host/test_radio_session.cpp --emit)";
  doc["host_priv"] = hex(host_priv, 32);
  doc["host_pub"] = hex(host_pub, 32);
  doc["device_priv"] = hex(device_priv, 32);
  doc["device_pub"] = hex(device_pub, 32);
  doc["key"] = hex(key, 32);
  doc["client_nonce"] = hex(cn, 16);
  doc["device_nonce"] = hex(dn, 16);
  doc["device_proof"] = hex(proof_d, 32);
  doc["host_proof"] = hex(proof_c, 32);
  doc["key_c2d"] = hex(keys.c2d, 32);
  doc["key_d2c"] = hex(keys.d2c, 32);
  doc["c2d_line"] = line_c2d;
  doc["c2d_counter"] = 0;
  doc["c2d_frame"] = hex(frame0, n0);
  doc["d2c_line"] = line_d2c;
  doc["d2c_counter"] = 5;
  doc["d2c_frame"] = hex(frame1, n1);
  doc["mdns_board"] = service.board_id;
  doc["mdns_address"] = "192.168.1.77:47200";
  doc["mdns_packet"] = hex(announcement, announcement_len);
  std::string out;
  serializeJsonPretty(doc, out);
  out.erase(std::remove(out.begin(), out.end(), '\r'), out.end());  // ArduinoJson writes CRLF
  return out + "\n";
}

int main(int argc, char** argv) {
  if (argc < 2) {
    std::fprintf(stderr, "usage: %s <radio_session_v1.json> [--emit]\n", argv[0]);
    return 2;
  }
  if (argc > 2 && std::string(argv[2]) == "--emit") {
    std::ofstream(argv[1], std::ios::binary) << vector_json();
    return 0;
  }
  {
    std::ifstream file(argv[1]);
    std::stringstream text;
    text << file.rdbuf();
    JsonDocument expected;
    CHECK(!deserializeJson(expected, text.str()));
    JsonDocument actual;
    CHECK(!deserializeJson(actual, vector_json()));
    CHECK(expected == actual);
    // Independent of the generator: the frames in the file open under the keys in the file.
    const auto key_c2d = unhex(expected["key_c2d"].as<std::string>());
    const auto frame = unhex(expected["c2d_frame"].as<std::string>());
    uint32_t counter = 99;
    uint8_t plain[MAX_BODY];
    const int n = open_data(key_c2d.data(), frame.data(), frame.size(), &counter, plain, sizeof(plain));
    CHECK(n > 0 && counter == 0 && std::string(reinterpret_cast<char*>(plain), static_cast<size_t>(n)) ==
                                         expected["c2d_line"].as<std::string>());
  }
  secure_session_tests();
  framing_tests();
  telemetry_tests();
  ble_pairing_tests();
  ble_pairing_edge_tests();
  scheduler_tests();
  mdns_tests();
  if (failures != 0) {
    std::fprintf(stderr, "%d radio session check(s) failed\n", failures);
    return 1;
  }
  std::puts("radio session host tests: all passed");
  return 0;
}
