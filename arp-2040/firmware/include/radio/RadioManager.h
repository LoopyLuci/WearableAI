/**
 * @file RadioManager.h
 * @brief Runs the NINA-W102: a BLE GATT service and a Wi-Fi TCP server for the framed command
 *        channel, time-shared because the module runs one radio at a time.
 *
 * Arduino-only glue (ArduinoBLE, WiFiNINA). All protocol logic is in transport/RadioSession and is
 * host-tested; this class moves bytes, keeps the radio running and announces the board. The
 * bring-up on hardware (advertising, GATT writes, association, mDNS) has not been validated on a
 * real board: see docs/docs/radio-protocol.md, "Hardware status".
 */
#ifndef RADIO_RADIOMANAGER_H
#define RADIO_RADIOMANAGER_H

#include <cstdint>

#include "transport/CommandProtocol.h"
#include "transport/RadioScheduler.h"
#include "transport/RadioSession.h"

namespace arp::radio {

class RadioManager {
 public:
  RadioManager(cmd::CommandProcessor& processor, RadioHub& hub, cmd::DeviceState& state);

  /// Probes the NINA module once. Sets `state.radio_present`; nothing is advertised yet.
  void begin();
  /// Call every loop iteration. `usb_host` is the CDC session state (pins the current radio).
  void update(bool usb_host);

  struct Impl;

 private:
  Impl* _impl;
};

}  // namespace arp::radio

#endif  // RADIO_RADIOMANAGER_H
