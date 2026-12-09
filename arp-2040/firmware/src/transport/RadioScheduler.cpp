/**
 * @file RadioScheduler.cpp
 */
#include "transport/RadioScheduler.h"

namespace arp::radio {

cmd::RadioActive RadioScheduler::update(const SchedulerInput& in) {
  using cmd::RadioActive;
  using cmd::RadioMode;
  RadioActive want = _active;
  if (!in.radio_present) {
    want = RadioActive::Off;
  } else if (in.mode == RadioMode::Ble || !in.wifi_configured) {
    // Pinned to Bluetooth, or no network to join (also the way back in to provision one).
    want = RadioActive::Ble;
  } else if (in.mode == RadioMode::Wifi) {
    want = RadioActive::Wifi;
  } else if (_active == RadioActive::Off) {
    want = RadioActive::Wifi;
  } else {
    const bool held = in.usb_host || (_active == RadioActive::Wifi && in.tcp_peer) ||
                      (_active == RadioActive::Ble && in.ble_peer);
    uint32_t slice = BLE_SLICE_MS;
    if (_active == RadioActive::Wifi) {
      slice = in.wifi_connected ? WIFI_SLICE_MS : WIFI_UNCONNECTED_SLICE_MS;
    }
    if (!held && static_cast<uint32_t>(in.now_ms - _since_ms) >= slice) {
      want = _active == RadioActive::Wifi ? RadioActive::Ble : RadioActive::Wifi;
    }
  }
  if (want != _active) {
    _active = want;
    _since_ms = in.now_ms;
  }
  return _active;
}

}  // namespace arp::radio
