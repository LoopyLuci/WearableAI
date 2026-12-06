// Host-compiled unit tests for the portable firmware command processor.
// Build: see tests/host/run_host_tests.py (g++ + gcc, ArduinoJson single header, Monocypher).
#include "transport/CommandProtocol.h"

#include <ArduinoJson.h>
#include <monocypher.h>

#include <cstdio>
#include <cstring>
#include <deque>
#include <fstream>
#include <sstream>
#include <string>
#include <vector>

using namespace arp::cmd;

static int failures = 0;
#define CHECK(cond)                                                     \
  do {                                                                  \
    if (!(cond)) {                                                      \
      std::fprintf(stderr, "%s:%d: CHECK failed: %s\n", __FILE__, __LINE__, #cond); \
      ++failures;                                                       \
    }                                                                   \
  } while (0)

struct FakePlatform : Platform {
  uint32_t now = 1000;
  std::deque<std::vector<uint8_t>> random_queue;
  uint8_t counter = 0x40;
  std::vector<std::string> lines;
  uint32_t now_ms() override { return now; }
  void random_bytes(uint8_t* out, size_t len) override {
    if (!random_queue.empty() && random_queue.front().size() == len) {
      std::memcpy(out, random_queue.front().data(), len);
      random_queue.pop_front();
      return;
    }
    for (size_t i = 0; i < len; ++i) out[i] = counter++;
  }
  void write_line(const char* line, size_t len) override { lines.emplace_back(line, len); }
  int saves = 0;
  ConfirmMode saved = ConfirmMode::Host;
  bool save_confirm_mode(ConfirmMode mode) override {
    ++saves;
    saved = mode;
    return true;
  }
};

static std::vector<uint8_t> hex_bytes(const std::string& hex) {
  std::vector<uint8_t> out(hex.size() / 2);
  CHECK(from_hex(hex.c_str(), hex.size(), out.data(), out.size()));
  return out;
}

static JsonDocument send(CommandProcessor& processor, FakePlatform& platform, const std::string& line,
                         Transport transport = Transport::Usb) {
  const size_t before = platform.lines.size();
  const std::string framed = line + "\r\n";
  processor.push_bytes(reinterpret_cast<const uint8_t*>(framed.data()), framed.size(), transport);
  JsonDocument doc;
  CHECK(platform.lines.size() > before);
  if (platform.lines.size() > before) deserializeJson(doc, platform.lines.back());
  return doc;
}

static std::string authed(const uint8_t key[32], uint32_t id, const std::string& op,
                          const std::string& args_json, const std::string& host_hex,
                          const std::string& nonce_hex) {
  std::string prefix = "{\"v\":1,\"id\":" + std::to_string(id) + ",\"op\":\"" + op + "\"";
  if (!args_json.empty()) prefix += ",\"args\":" + args_json;
  prefix += ",\"host\":\"" + host_hex + "\",\"nonce\":\"" + nonce_hex + "\"";
  uint8_t mac[32];
  CommandProcessor::command_mac(key, prefix.data(), prefix.size(), mac);
  char mac_hex[65];
  to_hex(mac, 32, mac_hex);
  return prefix + ",\"mac\":\"" + mac_hex + "\"}";
}

int main(int argc, char** argv) {
  if (argc < 2) {
    std::fprintf(stderr, "usage: %s <command_protocol_v1.json>\n", argv[0]);
    return 2;
  }
  std::ifstream file(argv[1]);
  std::stringstream text;
  text << file.rdbuf();
  JsonDocument vectors;
  CHECK(!deserializeJson(vectors, text.str()));

  const auto host_priv = hex_bytes(vectors["host_priv"].as<std::string>());
  const auto host_pub = hex_bytes(vectors["host_pub"].as<std::string>());
  const auto device_priv = hex_bytes(vectors["device_priv"].as<std::string>());
  const auto device_pub = hex_bytes(vectors["device_pub"].as<std::string>());
  const auto expected_key = hex_bytes(vectors["key"].as<std::string>());
  const auto nonce = hex_bytes(vectors["nonce"].as<std::string>());
  const std::string host_hex = vectors["host_pub"].as<std::string>();

  // Hex helpers accept only canonical lowercase.
  uint8_t tmp[2];
  CHECK(from_hex("0aff", 4, tmp, 2) && tmp[0] == 0x0a && tmp[1] == 0xff);
  CHECK(!from_hex("0AFF", 4, tmp, 2));
  CHECK(!from_hex("0af", 3, tmp, 2));

  // Cross-language vectors.
  uint8_t pub[32];
  crypto_x25519_public_key(pub, host_priv.data());
  CHECK(std::memcmp(pub, host_pub.data(), 32) == 0);
  uint8_t shared[32];
  crypto_x25519(shared, host_priv.data(), device_pub.data());
  uint8_t key[32];
  CommandProcessor::derive_key(shared, host_pub.data(), device_pub.data(), key);
  CHECK(std::memcmp(key, expected_key.data(), 32) == 0);
  char code[7];
  std::snprintf(code, sizeof(code), "%06u",
                static_cast<unsigned>(CommandProcessor::comparison_code(host_pub.data(), device_pub.data())));
  CHECK(vectors["code"].as<std::string>() == code);

  FakePlatform platform;
  DeviceState state;
  state.imu_ready = true;
  CommandProcessor processor(platform, state);
  platform.random_queue.push_back(device_priv);
  processor.begin();
  CHECK(std::memcmp(processor.device_public_key(), device_pub.data(), 32) == 0);

  // Read-only operations and framing errors.
  JsonDocument r = send(processor, platform, R"({"v":1,"id":1,"op":"ping"})");
  CHECK(r["type"] == "resp" && r["id"] == 1 && r["ok"] == true && r["result"]["uptime_ms"] == 1000);
  r = send(processor, platform, R"({"v":1,"id":2,"op":"info"})");
  CHECK(r["ok"] == true && r["result"]["commands"] == 1 && r["result"]["radios"] == "disabled");
  CHECK(r["result"]["confirm_mode"] == "host" && r["result"]["pairing_transport"] == "usb");
  CHECK(r["result"]["firmware"] == "0.3.0" && r["result"]["ops"].size() == 12);
  CHECK(platform.lines.back().size() < MAX_RESPONSE_LINE);
  CHECK(r["result"]["device_pub"].as<std::string>() == vectors["device_pub"].as<std::string>());
  r = send(processor, platform, "not json");
  CHECK(r["ok"] == false && r["error"] == "bad_frame" && r["id"] == 0);
  r = send(processor, platform, R"({"v":2,"id":3,"op":"ping"})");
  CHECK(r["error"] == "bad_version" && r["code"] == -12);
  r = send(processor, platform, R"({"v":1,"id":4,"op":"\"injected"})");
  CHECK(r["error"] == "unknown_op" && r["op"] == "");
  r = send(processor, platform, R"({"v":1,"id":0,"op":"ping"})");
  CHECK(r["error"] == "bad_frame");
  r = send(processor, platform, std::string(600, 'x'));
  CHECK(r["error"] == "line_too_long");
  r = send(processor, platform, R"({"v":1,"id":5,"op":"ping"})");
  CHECK(r["ok"] == true);  // Recovers after an oversized line.

  // Authenticated operation before pairing.
  r = send(processor, platform, authed(key, 6, "set_stream", R"({"enabled":true,"rate_hz":10})", host_hex,
                                       vectors["nonce"].as<std::string>()));
  CHECK(r["error"] == "not_paired" && r["code"] == -1);

  const std::string begin_line =
      std::string(R"({"v":1,"id":10,"op":"pair_begin","args":{"host_pub":")") + host_hex + "\"}}";

  // Pairing is USB-only: the same request over a radio transport is refused.
  r = send(processor, platform, begin_line, Transport::Radio);
  CHECK(r["error"] == "usb_required" && r["code"] == -9 && !processor.pairing_pending());
  r = send(processor, platform, R"({"v":1,"id":9,"op":"ping"})", Transport::Radio);
  CHECK(r["ok"] == true);  // read-only ops are not transport-restricted
  // A partial line is never completed by bytes from another transport.
  processor.push_bytes(reinterpret_cast<const uint8_t*>("{\"v\":1,"), 7, Transport::Radio);
  r = send(processor, platform, R"({"v":1,"id":8,"op":"ping"})");
  CHECK(r["ok"] == true && r["id"] == 8);

  // Default host mode: begin reports confirm "host"; a USB session change cancels the request.
  processor.on_host_session(true);
  r = send(processor, platform, begin_line);
  CHECK(r["ok"] == true && r["result"]["code"] == vectors["code"] && r["result"]["confirm"] == "host");
  std::string pair_nonce = r["result"]["pair_nonce"].as<std::string>();
  processor.on_host_session(false);
  CHECK(platform.lines.back() == R"({"type":"event","event":"pair_cancelled"})");
  processor.on_host_session(true);
  r = send(processor, platform, authed(key, 11, "pair_confirm", "", host_hex, pair_nonce));
  CHECK(r["error"] == "no_pending_pairing");

  // Host confirmation: the MAC-proven pair_confirm sent after the user confirms in Studio.
  r = send(processor, platform, begin_line);
  pair_nonce = r["result"]["pair_nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 12, "pair_confirm", "", host_hex, pair_nonce));
  CHECK(r["ok"] == true && r["result"]["paired_hosts"] == 1);
  CHECK(processor.pairing_count() == 1);

  // Challenge + the exact Python-built vector line is accepted once.
  platform.random_queue.push_back(nonce);
  r = send(processor, platform, R"({"v":1,"id":13,"op":"challenge"})");
  CHECK(r["result"]["nonce"] == vectors["nonce"]);
  const std::string vector_line = vectors["set_stream_line"].as<std::string>();
  r = send(processor, platform, vector_line);
  CHECK(r["ok"] == true && r["result"]["rate_hz"] == 10 && r["result"]["volatile"] == true);
  CHECK(state.sample_rate_hz == 10);
  r = send(processor, platform, vector_line);  // replay
  CHECK(r["error"] == "stale_challenge");

  // Tampered body with the original MAC is rejected.
  platform.random_queue.push_back(nonce);
  send(processor, platform, R"({"v":1,"id":14,"op":"challenge"})");
  std::string tampered = vector_line;
  tampered.replace(tampered.find("\"rate_hz\":10"), 12, "\"rate_hz\":50");
  r = send(processor, platform, tampered);
  CHECK(r["error"] == "unauthorized");
  CHECK(state.sample_rate_hz == 10);

  // Expired challenge.
  r = send(processor, platform, R"({"v":1,"id":15,"op":"challenge"})");
  std::string fresh = r["result"]["nonce"].as<std::string>();
  platform.now += CHALLENGE_TTL_MS;
  r = send(processor, platform, authed(key, 16, "set_stream", R"({"enabled":false,"rate_hz":5})", host_hex, fresh));
  CHECK(r["error"] == "stale_challenge");

  // Bad arguments are rejected after authentication.
  r = send(processor, platform, R"({"v":1,"id":17,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 18, "set_stream", R"({"enabled":true,"rate_hz":7})", host_hex, fresh));
  CHECK(r["error"] == "bad_args");

  // Unpair (revocation) then the key no longer works.
  r = send(processor, platform, R"({"v":1,"id":19,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 20, "unpair", "", host_hex, fresh));
  CHECK(r["ok"] == true && r["result"]["paired_hosts"] == 0);
  r = send(processor, platform, R"({"v":1,"id":21,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 22, "set_stream", R"({"enabled":true,"rate_hz":20})", host_hex, fresh));
  CHECK(r["error"] == "not_paired");

  // A wrong proof abandons a pending pairing (fail closed).
  r = send(processor, platform, std::string(R"({"v":1,"id":30,"op":"pair_begin","args":{"host_pub":")") + host_hex + "\"}}");
  const std::string nonce2 = r["result"]["pair_nonce"].as<std::string>();
  uint8_t wrong_key[32] = {1};
  r = send(processor, platform, authed(wrong_key, 31, "pair_confirm", "", host_hex, nonce2));
  CHECK(r["error"] == "unauthorized" && !processor.pairing_pending());

  // Pending pairing expires.
  send(processor, platform, std::string(R"({"v":1,"id":32,"op":"pair_begin","args":{"host_pub":")") + host_hex + "\"}}");
  platform.now += PAIRING_TIMEOUT_MS;
  processor.tick();
  CHECK(platform.lines.back() == R"({"type":"event","event":"pair_expired"})");

  // Low-order public key is refused.
  r = send(processor, platform, std::string(R"({"v":1,"id":33,"op":"pair_begin","args":{"host_pub":")") +
                                    std::string(64, '0') + "\"}}");
  CHECK(r["error"] == "bad_args");

  // Re-pair (host mode), then switch to the stricter face-down mode (authenticated, persisted).
  r = send(processor, platform, std::string(R"({"v":1,"id":40,"op":"pair_begin","args":{"host_pub":")") + host_hex + "\"}}");
  std::string nonce3 = r["result"]["pair_nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 41, "pair_confirm", "", host_hex, nonce3));
  CHECK(r["ok"] == true);
  r = send(processor, platform, R"({"v":1,"id":60,"op":"set_confirm_mode","args":{"mode":"face_down"}})");
  CHECK(r["error"] == "unauthorized");  // needs a pairing
  r = send(processor, platform, R"({"v":1,"id":61,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 62, "set_confirm_mode", R"({"mode":"sideways"})", host_hex, fresh));
  CHECK(r["error"] == "bad_args" && state.confirm_mode == ConfirmMode::Host);
  r = send(processor, platform, R"({"v":1,"id":63,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 64, "set_confirm_mode", R"({"mode":"face_down"})", host_hex, fresh),
           Transport::Radio);
  CHECK(r["error"] == "usb_required");
  r = send(processor, platform, R"({"v":1,"id":65,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 66, "set_confirm_mode", R"({"mode":"face_down"})", host_hex, fresh));
  CHECK(r["ok"] == true && r["result"]["confirm_mode"] == "face_down" && r["result"]["persisted"] == true);
  CHECK(state.confirm_mode == ConfirmMode::FaceDown && platform.saved == ConfirmMode::FaceDown);
  r = send(processor, platform, R"({"v":1,"id":67,"op":"status"})");
  CHECK(r["result"]["confirm_mode"] == "face_down");

  // Face-down mode: pair_confirm needs the physical hold first.
  r = send(processor, platform, begin_line);
  CHECK(r["result"]["confirm"] == "face_down" && r["result"]["hold_ms"] == 1500);
  nonce3 = r["result"]["pair_nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 68, "pair_confirm", "", host_hex, nonce3));
  CHECK(r["error"] == "confirm_required");
  processor.on_accel_z(-0.95f);
  platform.now += 1000;
  processor.on_accel_z(-0.95f);
  CHECK(platform.lines.back().find("pair_confirmed") == std::string::npos);
  platform.now += 600;
  processor.on_accel_z(-0.95f);
  CHECK(platform.lines.back() == R"({"type":"event","event":"pair_confirmed"})");
  r = send(processor, platform, authed(key, 69, "pair_confirm", "", host_hex, nonce3));
  CHECK(r["ok"] == true && r["result"]["paired_hosts"] == 1);

  // Face-down mode: reset_confirm from the host is refused; the held gesture resets.
  processor.on_accel_z(0.0f);
  platform.random_queue.push_back(std::vector<uint8_t>(32, 0x77));  // next identity
  r = send(processor, platform, R"({"v":1,"id":42,"op":"reset_pairings"})");
  CHECK(r["ok"] == true && r["result"]["hold_ms"] == 5000 && r["result"]["confirm"] == "face_down");
  std::string reset_nonce = r["result"]["reset_nonce"].as<std::string>();
  CHECK(reset_nonce.size() == 32);
  r = send(processor, platform, std::string(R"({"v":1,"id":43,"op":"reset_confirm","args":{"reset_nonce":")") + reset_nonce + "\"}}");
  CHECK(r["error"] == "confirm_required" && processor.reset_pending());
  processor.on_accel_z(-1.0f);
  platform.now += 4000;
  processor.on_accel_z(0.2f);  // lifted too early: timer restarts
  processor.on_accel_z(-1.0f);
  platform.now += 4999;
  processor.on_accel_z(-1.0f);
  CHECK(processor.pairing_count() == 1);
  platform.now += 1;
  processor.on_accel_z(-1.0f);
  CHECK(platform.lines.back() == R"({"type":"event","event":"pairings_reset"})");
  CHECK(processor.pairing_count() == 0);
  CHECK(std::memcmp(processor.device_public_key(), device_pub.data(), 32) != 0);
  CHECK(state.confirm_mode == ConfirmMode::FaceDown);  // a reset keeps the chosen mode

  // Back to host mode: pair with the gesture (new device identity), then relax the mode.
  {
    uint8_t new_pub[32];
    std::memcpy(new_pub, processor.device_public_key(), 32);
    uint8_t shared2[32];
    crypto_x25519(shared2, host_priv.data(), new_pub);
    uint8_t key2[32];
    CommandProcessor::derive_key(shared2, host_pub.data(), new_pub, key2);
    r = send(processor, platform, begin_line);
    const std::string n4 = r["result"]["pair_nonce"].as<std::string>();
    processor.on_accel_z(-1.0f);
    platform.now += PAIR_GESTURE_MS;
    processor.on_accel_z(-1.0f);
    r = send(processor, platform, authed(key2, 70, "pair_confirm", "", host_hex, n4));
    CHECK(r["ok"] == true);
    processor.on_accel_z(0.0f);
    r = send(processor, platform, R"({"v":1,"id":71,"op":"challenge"})");
    fresh = r["result"]["nonce"].as<std::string>();
    r = send(processor, platform, authed(key2, 72, "set_confirm_mode", R"({"mode":"host"})", host_hex, fresh));
    CHECK(r["ok"] == true && r["result"]["confirm_mode"] == "host" && state.confirm_mode == ConfirmMode::Host);
    CHECK(platform.saves == 2);
  }

  // Host mode reset: bound to the request's nonce and USB session, confirmed by Studio.
  r = send(processor, platform, R"({"v":1,"id":73,"op":"reset_pairings"})");
  CHECK(r["ok"] == true && r["result"]["confirm"] == "host");
  reset_nonce = r["result"]["reset_nonce"].as<std::string>();
  r = send(processor, platform, R"({"v":1,"id":74,"op":"reset_confirm","args":{"reset_nonce":"00000000000000000000000000000000"}})");
  CHECK(r["error"] == "no_pending_reset" && processor.pairing_count() == 1);
  r = send(processor, platform, R"({"v":1,"id":75,"op":"reset_confirm","args":{}})");
  CHECK(r["error"] == "bad_args");
  processor.on_host_session(false);  // unplug / port closed: the reset request is cancelled
  CHECK(platform.lines.back() == R"({"type":"event","event":"reset_cancelled"})");
  processor.on_host_session(true);
  r = send(processor, platform, std::string(R"({"v":1,"id":76,"op":"reset_confirm","args":{"reset_nonce":")") + reset_nonce + "\"}}");
  CHECK(r["error"] == "no_pending_reset" && processor.pairing_count() == 1);
  r = send(processor, platform, R"({"v":1,"id":77,"op":"reset_pairings"})");
  reset_nonce = r["result"]["reset_nonce"].as<std::string>();
  r = send(processor, platform, R"({"v":1,"id":78,"op":"pair_cancel"})");
  CHECK(r["ok"] == true && r["result"]["cancelled"] == true && !processor.reset_pending());
  r = send(processor, platform, R"({"v":1,"id":79,"op":"reset_pairings"})");
  reset_nonce = r["result"]["reset_nonce"].as<std::string>();
  {
    uint8_t before_pub[32];
    std::memcpy(before_pub, processor.device_public_key(), 32);
    r = send(processor, platform, std::string(R"({"v":1,"id":80,"op":"reset_confirm","args":{"reset_nonce":")") + reset_nonce + "\"}}");
    CHECK(platform.lines.size() >= 2);
    JsonDocument resp;
    deserializeJson(resp, platform.lines[platform.lines.size() - 2]);
    CHECK(resp["ok"] == true && resp["result"]["reset"] == true);
    CHECK(platform.lines.back() == R"({"type":"event","event":"pairings_reset"})");
    CHECK(processor.pairing_count() == 0 && !processor.reset_pending());
    CHECK(std::memcmp(processor.device_public_key(), before_pub, 32) != 0);
  }

  // Status reflects counters and stays read-only.
  r = send(processor, platform, R"({"v":1,"id":50,"op":"status"})");
  CHECK(r["ok"] == true && r["result"]["rate_hz"] == 10 && r["result"]["commands_rejected"].as<int>() > 0);

  if (failures == 0) std::printf("command protocol host tests: all passed\n");
  return failures == 0 ? 0 : 1;
}
