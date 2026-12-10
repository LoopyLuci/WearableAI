/**
 * @file RadioTypes.h
 * @brief Constants and settings shared by the radio session layer and the command processor.
 *
 * Portable C++17 (no Arduino dependencies). See arp-2040/docs/docs/radio-protocol.md.
 */
#ifndef TRANSPORT_RADIOTYPES_H
#define TRANSPORT_RADIOTYPES_H

#include <cstddef>
#include <cstdint>

namespace arp::cmd {

/// Link ids. Link 0 is the USB CDC stream; the radio links follow. LINK_ALL addresses every link.
static constexpr uint8_t LINK_USB = 0;
static constexpr uint8_t LINK_BLE = 1;
static constexpr uint8_t LINK_TCP = 2;
static constexpr uint8_t LINK_COUNT = 3;
static constexpr uint8_t LINK_ALL = 0xFF;

/// The one GATT service the board advertises, and its two characteristics (fixed, documented).
/// RX: the host writes frame bytes here. TX: the board notifies frame bytes from here.
static constexpr char BLE_SERVICE_UUID[] = "e8560fd5-873b-40ef-964d-f29db32adaf9";
static constexpr char BLE_RX_UUID[] = "3a4f6e42-1be9-4c58-ac5a-53020a7b252f";
static constexpr char BLE_TX_UUID[] = "816ad432-1f57-4a6c-be31-cc30780eb0e3";
/// Local name prefix; the board id's last 8 hex digits follow ("WAI-1234ABCD").
static constexpr char BLE_NAME_PREFIX[] = "WAI-";

/// The TCP port of the framed protocol on Wi-Fi, and the mDNS service that announces it.
static constexpr uint16_t TCP_PORT = 47200;
static constexpr char MDNS_SERVICE[] = "_wearableai._tcp";

/// The NINA-W102 runs Wi-Fi or Bluetooth, never both (the module is reset into one mode or the
/// other), so the board shares it over time. `Auto` time-shares; the others pin one radio.
enum class RadioMode : uint8_t { Auto = 0, Ble = 1, Wifi = 2 };

/// What the radio is doing right now.
enum class RadioActive : uint8_t { Off = 0, Ble = 1, Wifi = 2 };

enum class WifiState : uint8_t { None = 0, Connecting = 1, Connected = 2, Failed = 3 };

static constexpr size_t WIFI_SSID_MAX = 32;
static constexpr size_t WIFI_PSK_MAX = 64;  // 8..63 characters, or 64 hex digits

/// Radio settings kept in flash (with the confirmation mode and calibration). The pre-shared key
/// of the Wi-Fi network is stored as written: the flash has no read protection, so anyone with
/// physical access can read it. Studio's "Clear device settings" erases it.
struct RadioSettings {
  uint8_t mode = static_cast<uint8_t>(RadioMode::Auto);
  uint8_t wifi_configured = 0;
  char ssid[WIFI_SSID_MAX + 1] = {};
  char psk[WIFI_PSK_MAX + 1] = {};
};

const char* radio_mode_name(RadioMode mode);
const char* radio_active_name(RadioActive active);
const char* wifi_state_name(WifiState state);

}  // namespace arp::cmd

#endif  // TRANSPORT_RADIOTYPES_H
