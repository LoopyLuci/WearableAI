// Host-compiled unit tests for the portable firmware command processor.
// Build: see tests/host/run_host_tests.py (g++ + gcc, ArduinoJson single header, Monocypher).
#include "transport/CommandProtocol.h"
#include "calibration/Calibration.h"

#include <cmath>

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
  // Radio replies (and the copy of each event for the radio links), kept apart from USB output.
  std::vector<std::string> link_lines;
  void write_link_line(uint8_t link, const char* line, size_t len) override {
    (void)link;
    link_lines.emplace_back(line, len);
  }
  int saves = 0;
  ConfirmMode saved = ConfirmMode::Host;
  bool save_confirm_mode(ConfirmMode mode) override {
    ++saves;
    saved = mode;
    return true;
  }
  int cal_saves = 0;
  bool cal_save_ok = true;
  arp::cal::Calibration saved_cal;
  bool save_calibration(const arp::cal::Calibration& calibration) override {
    ++cal_saves;
    saved_cal = calibration;
    return cal_save_ok;
  }
};

static bool near(float a, float b, float tol = 1e-4f) { return std::fabs(a - b) <= tol; }

// Pure calibration helpers: mounting, validation, formatting and the sample pipeline.
static void calibration_unit_tests() {
  using namespace arp::cal;
  int8_t mount[3];
  CHECK(parse_mount("+x+y+z", mount) && mount[0] == 1 && mount[1] == 2 && mount[2] == 3);
  CHECK(parse_mount("-Y+X+z", mount) && mount[0] == -2 && mount[1] == 1 && mount[2] == 3);
  CHECK(parse_mount("+x-y-z", mount));   // rotated 180 degrees about x: still right-handed
  CHECK(!parse_mount("+y+x+z", mount));  // a mirror image (determinant -1)
  CHECK(!parse_mount("-x+y+z", mount));
  CHECK(!parse_mount("+x+x+z", mount));
  CHECK(!parse_mount("+x+y", mount));
  CHECK(!parse_mount("*x+y+z", mount));
  char text[7];
  const int8_t m2[3] = {-2, 1, 3};
  format_mount(m2, text);
  CHECK(std::string(text) == "-y+x+z");

  char num[24];
  CHECK(format_fixed(num, sizeof(num), 1.23456f, 3) == 5 && std::string(num) == "1.235");
  format_fixed(num, sizeof(num), -0.00004f, 4);
  CHECK(std::string(num) == "0.0000");
  format_fixed(num, sizeof(num), -12.5f, 1);
  CHECK(std::string(num) == "-12.5");
  format_fixed(num, sizeof(num), 7.0f, 0);
  CHECK(std::string(num) == "7");
  CHECK(format_fixed(num, 3, 123.0f, 2) == 0);

  Calibration cal;
  CHECK(validate(cal) && is_default(cal));
  cal.accel_bias[0] = 0.6f;
  CHECK(!validate(cal));
  cal = Calibration{};
  cal.accel_scale[2] = 1.3f;
  CHECK(!validate(cal));
  cal = Calibration{};
  cal.rate_hz = 7;
  CHECK(!validate(cal));
  cal = Calibration{};
  cal.stride_m = 0.1f;
  CHECK(!validate(cal));
  cal.stride_m = 0.75f;
  cal.height_cm = 40;
  CHECK(!validate(cal));
  cal.height_cm = 180;
  cal.lpf_hz = NAN;
  CHECK(!validate(cal));
  cal.lpf_hz = 5.0f;
  CHECK(validate(cal) && !is_default(cal));

  char json[400];
  Calibration shown;
  shown.rev = 9;
  shown.accel_bias[0] = 0.0125f;
  shown.mount[0] = -2;
  shown.mount[1] = 1;
  CHECK(to_json(shown, true, json, sizeof(json)) > 0);
  JsonDocument doc;
  CHECK(!deserializeJson(doc, json));
  CHECK(doc["rev"] == 9 && near(doc["ab"][0].as<float>(), 0.0125f) && doc["as"][1] == 1.0);
  CHECK(doc["mount"] == "-y+x+z" && doc["rate_hz"] == 20 && doc["default"] == false && doc["persisted"] == true);
  CHECK(to_json(shown, true, json, 40) == 0);

  // Pipeline: offset/scale, gyro bias, mounting and clamping.
  Calibration p;
  p.accel_bias[0] = 0.02f;
  p.accel_scale[0] = 1.01f;
  p.gyro_bias[2] = 1.5f;
  p.mount[0] = -2;  // body x = -board y
  p.mount[1] = 1;   // body y = +board x
  p.rev = 1;
  Pipeline pipe;
  const float raw_a[3] = {1.02f, 0.5f, -0.25f};
  const float raw_g[3] = {10.0f, -20.0f, 31.5f};
  float board[3], acc[3], gyr[3];
  pipe.apply(p, 20, raw_a, raw_g, board, acc, gyr);
  CHECK(near(board[0], 1.01f) && near(board[1], 0.5f) && near(board[2], -0.25f));
  CHECK(near(acc[0], -0.5f) && near(acc[1], 1.01f) && near(acc[2], -0.25f));
  CHECK(near(gyr[0], 20.0f) && near(gyr[1], 10.0f) && near(gyr[2], 30.0f));
  const float big[3] = {3.99f, 0.0f, 0.0f};
  p.accel_scale[0] = 1.2f;
  p.accel_bias[0] = 0.0f;
  p.mount[0] = 1;
  p.mount[1] = 2;
  p.rev = 2;
  pipe.apply(p, 20, big, raw_g, board, acc, gyr);
  CHECK(acc[0] == ACCEL_LIMIT_G);

  // Low-pass: a step input approaches the new value gradually and converges.
  Calibration lp;
  lp.lpf_hz = 2.0f;
  lp.rev = 3;
  Pipeline lpipe;
  const float zero[3] = {0.0f, 0.0f, 0.0f};
  const float one[3] = {1.0f, 1.0f, 1.0f};
  lpipe.apply(lp, 50, zero, zero, board, acc, gyr);
  lpipe.apply(lp, 50, one, one, board, acc, gyr);
  const float first = acc[0];
  CHECK(first > 0.1f && first < 0.5f);  // alpha = dt/(RC+dt) ~ 0.2 at 2 Hz, 50 Hz
  for (int i = 0; i < 200; ++i) lpipe.apply(lp, 50, one, one, board, acc, gyr);
  CHECK(near(acc[0], 1.0f, 1e-3f) && near(gyr[2], 1.0f, 1e-3f));
  CHECK(near(board[0], 1.0f));  // the gesture input is never filtered
}

static std::vector<uint8_t> hex_bytes(const std::string& hex) {
  std::vector<uint8_t> out(hex.size() / 2);
  CHECK(from_hex(hex.c_str(), hex.size(), out.data(), out.size()));
  return out;
}

static JsonDocument send(CommandProcessor& processor, FakePlatform& platform, const std::string& line,
                         Transport transport = Transport::Usb) {
  // Output of the legacy raw-stream radio transport goes to the radio link, USB output to USB.
  std::vector<std::string>& sink = transport == Transport::Usb ? platform.lines : platform.link_lines;
  const size_t before = sink.size();
  const std::string framed = line + "\r\n";
  processor.push_bytes(reinterpret_cast<const uint8_t*>(framed.data()), framed.size(), transport);
  JsonDocument doc;
  CHECK(sink.size() > before);
  if (sink.size() > before) deserializeJson(doc, sink.back());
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
  CHECK(r["result"]["firmware"] == "0.5.0" && r["result"]["ops"].size() == 19);
  // The result object must fit the 512-byte result buffer; the whole line fits the 576-byte one.
  CHECK(platform.lines.back().size() < MAX_RESPONSE_LINE + 64);
  {
    std::string result_json;
    serializeJson(r["result"], result_json);
    CHECK(result_json.size() < MAX_RESPONSE_LINE - 32);
  }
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
  CHECK(r["error"] == "usb_or_ble_required" && r["code"] == -9 && !processor.pairing_pending());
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

  // Calibration: cal_get needs no pairing; cal_set/cal_reset are authenticated and persisted.
  r = send(processor, platform, R"({"v":1,"id":40,"op":"cal_get"})");
  CHECK(r["ok"] == true && r["result"]["rev"] == 0 && r["result"]["default"] == true);
  CHECK(r["result"]["mount"] == "+x+y+z" && r["result"]["persisted"] == false);
  r = send(processor, platform, R"({"v":1,"id":41,"op":"cal_set","args":{"ab":[0,0,0]}})");
  CHECK(r["error"] == "unauthorized");
  {
    const std::string full_args =
        R"({"ab":[0.01234,-0.00200,0.03000],"as":[1.00100,0.99900,1.00000],"gb":[0.1234,-0.4560,0.7890],)"
        R"("mount":"-y+x+z","lpf_hz":5.00,"rate_hz":10,"roll0":-12.50,"pitch0":3.25,"stride_m":0.762,)"
        R"("height_cm":180,"speed_scale":1.050})";
    r = send(processor, platform, R"({"v":1,"id":42,"op":"challenge"})");
    fresh = r["result"]["nonce"].as<std::string>();
    const std::string line = authed(key, 43, "cal_set", full_args, host_hex, fresh);
    CHECK(line.size() <= MAX_COMMAND_LINE);  // a full profile fits one command line
    r = send(processor, platform, line);
    CHECK(r["ok"] == true && r["result"]["rev"] == 1 && r["result"]["persisted"] == true);
    CHECK(r["result"]["mount"] == "-y+x+z" && r["result"]["rate_hz"] == 10 && r["result"]["default"] == false);
    CHECK(near(r["result"]["ab"][0].as<float>(), 0.01234f) && near(r["result"]["gb"][2].as<float>(), 0.789f));
    CHECK(near(r["result"]["stride_m"].as<float>(), 0.762f) && r["result"]["height_cm"] == 180);
    CHECK(platform.lines.back().size() < MAX_RESPONSE_LINE + 64);
    CHECK(platform.cal_saves == 1 && platform.saved_cal.mount[0] == -2 && near(platform.saved_cal.lpf_hz, 5.0f));
    CHECK(state.sample_rate_hz == 10 && state.calibration.rev == 1 && state.calibration_persisted);
  }
  // Partial update keeps the other members; persist:false is volatile.
  r = send(processor, platform, R"({"v":1,"id":44,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 45, "cal_set", R"({"roll0":4,"persist":false})", host_hex, fresh));
  CHECK(r["ok"] == true && r["result"]["rev"] == 2 && r["result"]["persisted"] == false);
  CHECK(near(r["result"]["roll0"].as<float>(), 4.0f) && r["result"]["mount"] == "-y+x+z" && platform.cal_saves == 1);
  // Out-of-range, unknown and mirrored values are refused without changing anything.
  const char* bad_args[] = {R"({"as":[1.5,1,1]})", R"({"mount":"+y+x+z"})", R"({"rate_hz":7})",
                            R"({"bogus":1})", R"({"ab":[0,0]})", R"({})", R"({"persist":true})",
                            R"({"gb":["1",0,0]})"};
  uint32_t bad_id = 46;
  for (const char* bad : bad_args) {
    r = send(processor, platform, R"({"v":1,"id":1,"op":"challenge"})");
    fresh = r["result"]["nonce"].as<std::string>();
    r = send(processor, platform, authed(key, bad_id++, "cal_set", bad, host_hex, fresh));
    CHECK(r["error"] == "bad_args");
  }
  CHECK(state.calibration.rev == 2 && state.sample_rate_hz == 10);
  // A failed flash write is reported, not hidden.
  platform.cal_save_ok = false;
  r = send(processor, platform, R"({"v":1,"id":60,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 61, "cal_set", R"({"speed_scale":1.1})", host_hex, fresh));
  CHECK(r["ok"] == true && r["result"]["persisted"] == false);
  platform.cal_save_ok = true;
  // Reset returns to defaults (and the default 20 Hz rate) and persists.
  r = send(processor, platform, R"({"v":1,"id":62,"op":"challenge"})");
  fresh = r["result"]["nonce"].as<std::string>();
  r = send(processor, platform, authed(key, 63, "cal_reset", "", host_hex, fresh));
  CHECK(r["ok"] == true && r["result"]["default"] == true && r["result"]["rev"] == 4);
  CHECK(r["result"]["persisted"] == true && state.sample_rate_hz == 20);
  r = send(processor, platform, R"({"v":1,"id":64,"op":"cal_get"})");
  CHECK(r["result"]["rev"] == 4 && r["result"]["mount"] == "+x+y+z");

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
  // 20 Hz: the calibration reset above restored the default stream rate.
  CHECK(r["ok"] == true && r["result"]["rate_hz"] == 20 && r["result"]["commands_rejected"].as<int>() > 0);

  calibration_unit_tests();
  if (failures == 0) std::printf("command protocol host tests: all passed\n");
  return failures == 0 ? 0 : 1;
}
