/**
 * @file RadioScheduler.h
 * @brief Decides which radio the NINA module runs: Wi-Fi or Bluetooth, never both at once.
 *
 * Portable C++17. The stock libraries reset the module into Bluetooth (HCI) mode or into Wi-Fi
 * (SPI) mode, so the board shares the module over time. With no Wi-Fi credentials the module stays
 * on Bluetooth. With credentials, `Auto` mode gives Wi-Fi most of the time and a Bluetooth slice
 * so a phone can still reach the board; a connected peer is never cut off by a slice ending.
 */
#ifndef TRANSPORT_RADIOSCHEDULER_H
#define TRANSPORT_RADIOSCHEDULER_H

#include <cstdint>

#include "transport/RadioTypes.h"

namespace arp::radio {

static constexpr uint32_t WIFI_SLICE_MS = 45000;            // Wi-Fi up, nobody on Bluetooth wanted
static constexpr uint32_t WIFI_UNCONNECTED_SLICE_MS = 20000;  // Wi-Fi not associated: give BLE a turn sooner
static constexpr uint32_t BLE_SLICE_MS = 20000;

struct SchedulerInput {
  uint32_t now_ms = 0;
  cmd::RadioMode mode = cmd::RadioMode::Auto;
  bool radio_present = false;
  bool wifi_configured = false;
  bool wifi_connected = false;
  /// A BLE central is connected, or a TCP client is connected.
  bool ble_peer = false;
  bool tcp_peer = false;
  /// A USB host is connected: `Auto` does not rotate the radios then, because every switch resets
  /// the module for about a second and would stall the wired telemetry.
  bool usb_host = false;
};

class RadioScheduler {
 public:
  /// The radio that should run now. Call from the main loop; cheap.
  cmd::RadioActive update(const SchedulerInput& in);
  cmd::RadioActive current() const { return _active; }

 private:
  cmd::RadioActive _active = cmd::RadioActive::Off;
  uint32_t _since_ms = 0;
};

}  // namespace arp::radio

#endif  // TRANSPORT_RADIOSCHEDULER_H
