/**
 * @file Mdns.cpp
 */
#include "transport/Mdns.h"

#include <cstdio>
#include <cstring>

namespace arp::mdns {

namespace {

constexpr uint16_t TYPE_A = 1;
constexpr uint16_t TYPE_PTR = 12;
constexpr uint16_t TYPE_TXT = 16;
constexpr uint16_t TYPE_SRV = 33;
constexpr uint16_t TYPE_ANY = 255;
constexpr uint16_t CLASS_IN = 1;
constexpr uint16_t CACHE_FLUSH = 0x8000;
constexpr uint32_t TTL_S = 120;
constexpr char SERVICE_TYPE[] = "_wearableai._tcp";

char lower(char c) { return (c >= 'A' && c <= 'Z') ? static_cast<char>(c - 'A' + 'a') : c; }

void lower_in_place(char* text) {
  for (size_t i = 0; text[i] != '\0'; ++i) text[i] = lower(text[i]);
}

// A growing packet buffer that refuses to overflow.
struct Writer {
  uint8_t* out;
  size_t cap;
  size_t len = 0;
  bool ok = true;
  void u8(uint8_t v) {
    if (len < cap) {
      out[len++] = v;
    } else {
      ok = false;
    }
  }
  void u16(uint16_t v) {
    u8(static_cast<uint8_t>(v >> 8));
    u8(static_cast<uint8_t>(v));
  }
  void u32(uint32_t v) {
    u16(static_cast<uint16_t>(v >> 16));
    u16(static_cast<uint16_t>(v));
  }
  void bytes(const char* data, size_t n) {
    for (size_t i = 0; i < n; ++i) u8(static_cast<uint8_t>(data[i]));
  }
  // A dotted name as length-prefixed labels, ending in the root label.
  void name(const char* dotted) {
    const char* label = dotted;
    while (*label != '\0') {
      const char* end = label;
      while (*end != '\0' && *end != '.') ++end;
      u8(static_cast<uint8_t>(end - label));
      bytes(label, static_cast<size_t>(end - label));
      label = (*end == '.') ? end + 1 : end;
    }
    u8(0);
  }
  size_t reserve_u16() {
    const size_t at = len;
    u16(0);
    return at;
  }
  void patch_u16(size_t at, uint16_t v) {
    if (at + 2 <= cap) {
      out[at] = static_cast<uint8_t>(v >> 8);
      out[at + 1] = static_cast<uint8_t>(v);
    }
  }
};

void record_header(Writer& w, const char* name, uint16_t type, bool flush) {
  w.name(name);
  w.u16(type);
  w.u16(static_cast<uint16_t>(CLASS_IN | (flush ? CACHE_FLUSH : 0)));
  w.u32(TTL_S);
}

// Decodes a (possibly compressed) name at `pos` into `out` as a lowercase dotted string.
bool read_name(const uint8_t* pkt, size_t len, size_t& pos, char* out, size_t cap) {
  size_t at = pos;
  size_t used = 0;
  bool jumped = false;
  int hops = 0;
  for (;;) {
    if (at >= len) return false;
    const uint8_t n = pkt[at];
    if (n == 0) {
      if (!jumped) pos = at + 1;
      if (used >= cap) return false;
      out[used] = '\0';
      return true;
    }
    if ((n & 0xC0) == 0xC0) {
      if (at + 1 >= len || ++hops > 8) return false;
      const size_t target = static_cast<size_t>(((n & 0x3F) << 8) | pkt[at + 1]);
      if (!jumped) pos = at + 2;
      jumped = true;
      at = target;
      continue;
    }
    if ((n & 0xC0) != 0 || at + 1 + n > len) return false;
    if (used != 0) {
      if (used + 1 >= cap) return false;
      out[used++] = '.';
    }
    if (used + n >= cap) return false;
    for (uint8_t i = 0; i < n; ++i) out[used++] = lower(static_cast<char>(pkt[at + 1 + i]));
    at += 1 + n;
  }
}

void full_names(const Service& s, char service[40], char instance[64], char host[32]) {
  char inst[13];
  char hostlabel[13];
  instance_name(s.board_id, inst);
  host_name(s.board_id, hostlabel);
  std::snprintf(service, 40, "%s.local", SERVICE_TYPE);
  std::snprintf(instance, 64, "%s.%s.local", inst, SERVICE_TYPE);
  std::snprintf(host, 32, "%s.local", hostlabel);
}

}  // namespace

void instance_name(const char* board_id, char out[13]) {
  const size_t n = std::strlen(board_id);
  const char* tail = n > 8 ? board_id + n - 8 : board_id;
  std::snprintf(out, 13, "WAI-%s", tail);
}

void host_name(const char* board_id, char out[13]) {
  instance_name(board_id, out);
  for (size_t i = 0; out[i] != '\0'; ++i) out[i] = lower(out[i]);
}

size_t build_response(const Service& s, uint8_t* out, size_t cap) {
  char service[40];
  char instance[64];
  char host[32];
  full_names(s, service, instance, host);
  Writer w{out, cap};
  w.u16(0);       // id
  w.u16(0x8400);  // response, authoritative
  w.u16(0);       // questions
  w.u16(4);       // answers
  w.u16(0);
  w.u16(0);
  // PTR: service -> instance
  record_header(w, service, TYPE_PTR, false);
  size_t rdlen = w.reserve_u16();
  size_t start = w.len;
  w.name(instance);
  w.patch_u16(rdlen, static_cast<uint16_t>(w.len - start));
  // SRV: instance -> host:port
  record_header(w, instance, TYPE_SRV, true);
  rdlen = w.reserve_u16();
  start = w.len;
  w.u16(0);
  w.u16(0);
  w.u16(s.port);
  w.name(host);
  w.patch_u16(rdlen, static_cast<uint16_t>(w.len - start));
  // TXT: id=<board>, v=1, proto=arp-radio1
  record_header(w, instance, TYPE_TXT, true);
  rdlen = w.reserve_u16();
  start = w.len;
  char text[40];
  const int n = std::snprintf(text, sizeof(text), "id=%s", s.board_id);
  if (n > 0 && static_cast<size_t>(n) < sizeof(text)) {
    w.u8(static_cast<uint8_t>(n));
    w.bytes(text, static_cast<size_t>(n));
  }
  w.u8(3);
  w.bytes("v=1", 3);
  w.u8(16);
  w.bytes("proto=arp-radio1", 16);
  w.patch_u16(rdlen, static_cast<uint16_t>(w.len - start));
  // A: host -> ip
  record_header(w, host, TYPE_A, true);
  w.u16(4);
  w.u32(s.ip);
  return w.ok ? w.len : 0;
}

bool is_query_for(const Service& s, const uint8_t* pkt, size_t len) {
  if (len < 12) return false;
  const uint16_t flags = static_cast<uint16_t>((pkt[2] << 8) | pkt[3]);
  if ((flags & 0x8000) != 0) return false;  // a response, not a query
  const uint16_t questions = static_cast<uint16_t>((pkt[4] << 8) | pkt[5]);
  char service[40];
  char instance[64];
  char host[32];
  full_names(s, service, instance, host);
  lower_in_place(service);
  lower_in_place(instance);
  lower_in_place(host);
  size_t pos = 12;
  for (uint16_t q = 0; q < questions && q < 8; ++q) {
    char name[96];
    if (!read_name(pkt, len, pos, name, sizeof(name)) || pos + 4 > len) return false;
    const uint16_t type = static_cast<uint16_t>((pkt[pos] << 8) | pkt[pos + 1]);
    pos += 4;
    const bool type_ok = type == TYPE_ANY || type == TYPE_PTR || type == TYPE_SRV ||
                         type == TYPE_TXT || type == TYPE_A;
    if (type_ok && (std::strcmp(name, service) == 0 || std::strcmp(name, instance) == 0 ||
                    std::strcmp(name, host) == 0)) {
      return true;
    }
  }
  return false;
}

}  // namespace arp::mdns
