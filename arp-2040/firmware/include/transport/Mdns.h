/**
 * @file Mdns.h
 * @brief A minimal multicast-DNS responder for `_wearableai._tcp` (RFC 6762 / 6763).
 *
 * Portable C++17: it only builds and parses packets. The Wi-Fi glue sends them on 224.0.0.251:5353
 * through WiFiUDP.
 */
#ifndef TRANSPORT_MDNS_H
#define TRANSPORT_MDNS_H

#include <cstddef>
#include <cstdint>

namespace arp::mdns {

struct Service {
  /// 16 uppercase hex digits (the USB serial number); the instance is "WAI-<last 8>".
  const char* board_id = "";
  uint16_t port = 0;
  /// IPv4 address, a.b.c.d as a host-order number.
  uint32_t ip = 0;
};

/// "WAI-1234ABCD" (the instance), and the host label "wai-1234abcd" the A record answers for.
void instance_name(const char* board_id, char out[13]);
void host_name(const char* board_id, char out[13]);

/// Builds the unsolicited announcement / query answer: PTR, SRV, TXT and A records, TTL 120 s.
/// Returns the packet length, or 0 when it does not fit `cap`.
size_t build_response(const Service& service, uint8_t* out, size_t cap);

/// True when `packet` is a query for this service, its instance or its host name.
bool is_query_for(const Service& service, const uint8_t* packet, size_t len);

}  // namespace arp::mdns

#endif  // TRANSPORT_MDNS_H
