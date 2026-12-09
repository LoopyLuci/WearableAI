/**
 * @file RadioManager.cpp
 * @brief BLE GATT and Wi-Fi TCP glue for the framed command channel (see RadioManager.h).
 */
#include "radio/RadioManager.h"

#include <Arduino.h>
#include <ArduinoBLE.h>
#include <WiFiNINA.h>
#include <WiFiUdp.h>

#include <cstdio>
#include <cstring>

#include "transport/ByteQueue.h"
#include "transport/Mdns.h"

namespace arp::radio {

namespace {

constexpr size_t BLE_CHUNK = 20;               // a notification always fits the default ATT MTU of 23
constexpr size_t BLE_CHUNKS_PER_UPDATE = 6;    // bounded work per loop iteration
constexpr size_t TCP_BYTES_PER_UPDATE = 512;
constexpr uint32_t UNAUTHENTICATED_LINK_MS = 30000;  // a peer that never authenticates is dropped
constexpr uint32_t WIFI_RETRY_MS = 15000;
constexpr uint32_t MDNS_ANNOUNCE_MS[] = {0, 1000, 3000};

}  // namespace

struct RadioManager::Impl {
  struct BleIo : LinkIo {
    ByteQueue<2048> tx;
    bool want_close = false;
    bool send(const uint8_t* data, size_t len) override { return tx.push_all(data, len); }
    void close() override { want_close = true; }
  };
  struct TcpIo : LinkIo {
    ByteQueue<2048> tx;
    bool want_close = false;
    bool send(const uint8_t* data, size_t len) override { return tx.push_all(data, len); }
    void close() override { want_close = true; }
  };

  Impl(cmd::CommandProcessor& p, RadioHub& h, cmd::DeviceState& s)
      : processor(p),
        hub(h),
        state(s),
        ble_link(cmd::LINK_BLE, p, h, ble_io),
        tcp_link(cmd::LINK_TCP, p, h, tcp_io) {}

  cmd::CommandProcessor& processor;
  RadioHub& hub;
  cmd::DeviceState& state;
  RadioScheduler scheduler;
  BleIo ble_io;
  TcpIo tcp_io;
  RadioLink ble_link;
  RadioLink tcp_link;
  uint32_t seen_rev = 0;
  bool ready = false;
  bool start_failed = false;
  uint32_t start_failed_ms = 0;

  // --- Bluetooth -------------------------------------------------------------------------------
  BLEService* ble_service = nullptr;
  BLECharacteristic* ble_rx = nullptr;
  BLECharacteristic* ble_tx = nullptr;
  ByteQueue<1024> ble_in;  // filled by the GATT write handler, drained outside it
  volatile bool ble_connected = false;
  volatile bool ble_disconnected = false;
  uint32_t ble_connected_ms = 0;
  bool ble_up = false;

  // --- Wi-Fi -----------------------------------------------------------------------------------
  WiFiServer server{cmd::TCP_PORT};
  bool server_up = false;
  WiFiClient client;
  WiFiUDP mdns_rx;
  WiFiUDP mdns_tx;
  bool wifi_up = false;
  bool wifi_assoc = false;
  uint32_t wifi_started_ms = 0;
  uint32_t wifi_try_ms = 0;
  bool mdns_up = false;
  uint32_t mdns_started_ms = 0;
  uint8_t mdns_announced = 0;
  uint32_t tcp_connected_ms = 0;
  bool tcp_active = false;
};

namespace {
RadioManager::Impl* g_impl = nullptr;  // the ArduinoBLE handlers are plain function pointers

void on_ble_connected(BLEDevice central) {
  RadioManager::Impl* m = g_impl;
  if (m == nullptr) return;
  if (m->ble_connected) {
    central.disconnect();  // one central at a time: the characteristic is one byte stream
    return;
  }
  m->ble_connected = true;
}

void on_ble_disconnected(BLEDevice central) {
  (void)central;
  RadioManager::Impl* m = g_impl;
  if (m != nullptr) m->ble_disconnected = true;
}

void on_ble_rx(BLEDevice central, BLECharacteristic characteristic) {
  (void)central;
  RadioManager::Impl* m = g_impl;
  if (m == nullptr || m->ble_rx == nullptr) return;
  uint8_t buffer[244];
  const int n = characteristic.readValue(buffer, sizeof(buffer));
  if (n > 0) m->ble_in.push_all(buffer, static_cast<size_t>(n));  // overflow drops the write: the link then fails its framing
}
}  // namespace

RadioManager::RadioManager(cmd::CommandProcessor& processor, RadioHub& hub, cmd::DeviceState& state)
    : _impl(new Impl(processor, hub, state)) {
  hub.attach(cmd::LINK_BLE, &_impl->ble_link);
  hub.attach(cmd::LINK_TCP, &_impl->tcp_link);
  // Telemetry over radio is decimated: BLE notifications are 20 bytes each, Wi-Fi is not limited.
  hub.set_min_interval(cmd::LINK_BLE, RadioHub::Telemetry::Imu, 500);
  hub.set_min_interval(cmd::LINK_BLE, RadioHub::Telemetry::Caps, 5000);
  hub.set_min_interval(cmd::LINK_TCP, RadioHub::Telemetry::Imu, 0);
  hub.set_min_interval(cmd::LINK_TCP, RadioHub::Telemetry::Caps, 1000);
}

void RadioManager::begin() {
  Impl& m = *_impl;
  g_impl = _impl;
  // WiFiNINA reports WL_NO_MODULE when the NINA does not answer on SPI.
  m.state.radio_present = WiFi.status() != WL_NO_MODULE;
  m.ready = m.state.radio_present;
}

namespace {

void ble_stop(RadioManager::Impl& m) {
  if (!m.ble_up) return;
  m.ble_link.on_close();
  BLE.stopAdvertise();
  BLE.end();
  delete m.ble_tx;
  delete m.ble_rx;
  delete m.ble_service;
  m.ble_tx = nullptr;
  m.ble_rx = nullptr;
  m.ble_service = nullptr;
  m.ble_in.clear();
  m.ble_io.tx.clear();
  m.ble_io.want_close = false;
  m.ble_connected = false;
  m.ble_disconnected = false;
  m.ble_up = false;
}

bool ble_start(RadioManager::Impl& m) {
  if (!BLE.begin()) return false;  // resets the NINA into Bluetooth (HCI) mode
  const size_t id_len = std::strlen(m.state.board_id);
  char name[32];
  std::snprintf(name, sizeof(name), "%s%.8s", cmd::BLE_NAME_PREFIX,
                id_len > 8 ? m.state.board_id + id_len - 8 : m.state.board_id);
  m.ble_service = new BLEService(cmd::BLE_SERVICE_UUID);
  m.ble_rx = new BLECharacteristic(cmd::BLE_RX_UUID, BLEWrite | BLEWriteWithoutResponse, 244);
  m.ble_tx = new BLECharacteristic(cmd::BLE_TX_UUID, BLENotify, static_cast<int>(BLE_CHUNK));
  m.ble_service->addCharacteristic(*m.ble_rx);
  m.ble_service->addCharacteristic(*m.ble_tx);
  BLE.setLocalName(name);
  BLE.setDeviceName(name);
  BLE.setAdvertisedService(*m.ble_service);
  BLE.addService(*m.ble_service);
  BLE.setEventHandler(BLEConnected, on_ble_connected);
  BLE.setEventHandler(BLEDisconnected, on_ble_disconnected);
  m.ble_rx->setEventHandler(BLEWritten, on_ble_rx);
  BLE.setConnectionInterval(8, 16);  // 10 to 20 ms: notifications are the bottleneck
  m.ble_up = true;
  m.ble_connected = false;
  m.ble_disconnected = false;
  return BLE.advertise() != 0;
}

void ble_update(RadioManager::Impl& m) {
  BLE.poll();
  if (m.ble_disconnected) {
    m.ble_disconnected = false;
    m.ble_connected = false;
    m.ble_link.on_close();
    m.ble_io.tx.clear();
    m.ble_in.clear();
    m.ble_io.want_close = false;
    BLE.advertise();
  }
  if (m.ble_connected && !m.ble_link.open()) {
    m.ble_link.on_open();
    m.ble_connected_ms = millis();
  }
  if (m.ble_link.open()) {
    uint8_t chunk[BLE_CHUNK * 4];
    size_t n;
    while ((n = m.ble_in.pop(chunk, sizeof(chunk))) > 0) m.ble_link.feed(chunk, n);
    m.ble_link.tick();
    if (!m.ble_link.secure() && millis() - m.ble_connected_ms > UNAUTHENTICATED_LINK_MS &&
        m.processor.pairing_pending() == false) {
      m.ble_io.want_close = true;
    }
  }
  if (m.ble_io.want_close) {
    m.ble_io.want_close = false;
    BLE.disconnect();
    return;
  }
  if (m.ble_connected && m.ble_tx != nullptr && m.ble_tx->subscribed()) {
    for (size_t i = 0; i < BLE_CHUNKS_PER_UPDATE && !m.ble_io.tx.empty(); ++i) {
      uint8_t out[BLE_CHUNK];
      const size_t n = m.ble_io.tx.pop(out, sizeof(out));
      m.ble_tx->writeValue(out, static_cast<int>(n));
    }
  }
}

void mdns_stop(RadioManager::Impl& m) {
  if (!m.mdns_up) return;
  m.mdns_rx.stop();
  m.mdns_tx.stop();
  m.mdns_up = false;
}

void mdns_send(RadioManager::Impl& m) {
  arp::mdns::Service service;
  service.board_id = m.state.board_id;
  service.port = cmd::TCP_PORT;
  const IPAddress ip = WiFi.localIP();
  service.ip = (static_cast<uint32_t>(ip[0]) << 24) | (static_cast<uint32_t>(ip[1]) << 16) |
               (static_cast<uint32_t>(ip[2]) << 8) | static_cast<uint32_t>(ip[3]);
  uint8_t packet[400];
  const size_t n = arp::mdns::build_response(service, packet, sizeof(packet));
  if (n == 0) return;
  if (m.mdns_tx.beginPacket(IPAddress(224, 0, 0, 251), 5353)) {
    m.mdns_tx.write(packet, n);
    m.mdns_tx.endPacket();
  }
}

void mdns_update(RadioManager::Impl& m) {
  if (!m.mdns_up) return;
  const uint32_t now = millis();
  if (m.mdns_announced < sizeof(MDNS_ANNOUNCE_MS) / sizeof(MDNS_ANNOUNCE_MS[0]) &&
      now - m.mdns_started_ms >= MDNS_ANNOUNCE_MS[m.mdns_announced]) {
    ++m.mdns_announced;
    mdns_send(m);
  }
  const int size = m.mdns_rx.parsePacket();
  if (size > 0 && size <= 512) {
    uint8_t packet[512];
    const int n = m.mdns_rx.read(packet, sizeof(packet));
    arp::mdns::Service service;
    service.board_id = m.state.board_id;
    service.port = cmd::TCP_PORT;
    if (n > 0 && arp::mdns::is_query_for(service, packet, static_cast<size_t>(n))) mdns_send(m);
  } else if (size > 512) {
    uint8_t scratch[64];
    while (m.mdns_rx.available() > 0) m.mdns_rx.read(scratch, sizeof(scratch));
  }
}

void wifi_stop(RadioManager::Impl& m) {
  if (!m.wifi_up) return;
  m.tcp_link.on_close();
  if (m.client) m.client.stop();
  mdns_stop(m);
  m.server_up = false;
  WiFi.disconnect();
  WiFi.end();
  m.tcp_io.tx.clear();
  m.tcp_io.want_close = false;
  m.wifi_up = false;
  m.wifi_assoc = false;
  m.tcp_active = false;
  m.state.wifi_state = cmd::WifiState::None;
  m.state.wifi_ip = 0;
}

void wifi_begin_join(RadioManager::Impl& m) {
  const cmd::RadioSettings& r = m.state.radio;
  if (!r.wifi_configured) return;
  const size_t id_len = std::strlen(m.state.board_id);
  char host[32];
  std::snprintf(host, sizeof(host), "wai-%.8s",
                id_len > 8 ? m.state.board_id + id_len - 8 : m.state.board_id);
  for (char* c = host; *c != '\0'; ++c) {
    if (*c >= 'A' && *c <= 'Z') *c = static_cast<char>(*c - 'A' + 'a');
  }
  WiFi.setHostname(host);
  WiFi.setTimeout(100);  // begin() then returns at once; association is polled below
  WiFi.begin(r.ssid, r.psk);
  m.wifi_try_ms = millis();
  m.state.wifi_state = cmd::WifiState::Connecting;
}

bool wifi_start(RadioManager::Impl& m) {
  if (!m.state.radio.wifi_configured) return false;
  m.wifi_up = true;
  m.wifi_assoc = false;
  m.wifi_started_ms = millis();
  wifi_begin_join(m);
  return true;
}

void wifi_update(RadioManager::Impl& m) {
  const uint32_t now = millis();
  const uint8_t status = WiFi.status();
  if (status == WL_CONNECTED) {
    if (!m.wifi_assoc) {
      m.wifi_assoc = true;
      m.state.wifi_state = cmd::WifiState::Connected;
      m.server.begin();  // a new socket every time the module comes up
      m.server_up = true;
      m.mdns_rx.beginMulticast(IPAddress(224, 0, 0, 251), 5353);
      m.mdns_up = true;
      m.mdns_started_ms = now;
      m.mdns_announced = 0;
    }
    const IPAddress ip = WiFi.localIP();
    m.state.wifi_ip = (static_cast<uint32_t>(ip[0]) << 24) | (static_cast<uint32_t>(ip[1]) << 16) |
                      (static_cast<uint32_t>(ip[2]) << 8) | static_cast<uint32_t>(ip[3]);
    m.state.wifi_rssi = static_cast<int8_t>(WiFi.RSSI());
  } else {
    if (m.wifi_assoc) {
      // The network went away: drop what ran on it and join again.
      m.wifi_assoc = false;
      m.tcp_link.on_close();
      if (m.client) m.client.stop();
      mdns_stop(m);
      m.server_up = false;
      m.tcp_active = false;
      m.state.wifi_ip = 0;
      m.state.wifi_state = cmd::WifiState::Connecting;
      wifi_begin_join(m);
    } else if (now - m.wifi_try_ms >= WIFI_RETRY_MS) {
      m.state.wifi_state = cmd::WifiState::Failed;
      wifi_begin_join(m);
    }
    return;
  }

  mdns_update(m);

  // One TCP client at a time; a second connection is closed at once.
  if (m.server_up) {
    WiFiClient incoming = m.server.accept();
    if (incoming) {
      if (m.client && m.client.connected()) {
        incoming.stop();
      } else {
        m.client = incoming;
        m.tcp_io.tx.clear();
        m.tcp_io.want_close = false;
        m.tcp_link.on_open();
        m.tcp_connected_ms = now;
        m.tcp_active = true;
      }
    }
  }
  if (m.tcp_active) {
    if (!m.client || !m.client.connected()) {
      m.tcp_link.on_close();
      m.tcp_active = false;
      m.tcp_io.tx.clear();
    } else {
      uint8_t chunk[128];
      size_t budget = TCP_BYTES_PER_UPDATE;
      while (budget > 0 && m.client.available() > 0 && m.tcp_link.open()) {
        const int n = m.client.read(chunk, budget < sizeof(chunk) ? budget : sizeof(chunk));
        if (n <= 0) break;
        m.tcp_link.feed(chunk, static_cast<size_t>(n));
        budget -= static_cast<size_t>(n);
      }
      m.tcp_link.tick();
      if (!m.tcp_link.secure() && now - m.tcp_connected_ms > UNAUTHENTICATED_LINK_MS) {
        m.tcp_io.want_close = true;
      }
      uint8_t out[128];
      size_t sent = 0;
      while (sent < TCP_BYTES_PER_UPDATE && !m.tcp_io.tx.empty()) {
        const size_t n = m.tcp_io.tx.pop(out, sizeof(out));
        m.client.write(out, n);
        sent += n;
      }
      if (m.tcp_io.want_close || !m.tcp_link.open()) {
        // Let the last frame (a REJECT, say) leave before the connection ends.
        while (!m.tcp_io.tx.empty()) {
          const size_t n = m.tcp_io.tx.pop(out, sizeof(out));
          m.client.write(out, n);
        }
        m.client.flush();
        m.client.stop();
        m.tcp_link.on_close();
        m.tcp_active = false;
        m.tcp_io.want_close = false;
      }
    }
  }
}

}  // namespace

void RadioManager::update(bool usb_host) {
  Impl& m = *_impl;
  if (!m.ready) return;
  const uint32_t now = millis();

  SchedulerInput in;
  in.now_ms = now;
  in.mode = static_cast<cmd::RadioMode>(m.state.radio.mode);
  in.radio_present = true;
  in.wifi_configured = m.state.radio.wifi_configured != 0;
  in.wifi_connected = m.wifi_assoc;
  in.ble_peer = m.ble_link.open();
  in.tcp_peer = m.tcp_link.open();
  in.usb_host = usb_host;

  const bool settings_changed = m.seen_rev != m.state.radio_rev;
  m.seen_rev = m.state.radio_rev;
  const cmd::RadioActive want = m.scheduler.update(in);
  if (want != m.state.radio_active || (settings_changed && want == cmd::RadioActive::Wifi)) {
    if (m.start_failed && now - m.start_failed_ms < 10000) return;  // do not reset the module in a loop
    // Leave the current radio (this closes its links), then bring the other one up. Each switch
    // resets the module and takes about a second.
    ble_stop(m);
    wifi_stop(m);
    m.state.radio_active = cmd::RadioActive::Off;
    bool started = want == cmd::RadioActive::Off;
    if (want == cmd::RadioActive::Ble) {
      started = ble_start(m);
      if (started) m.state.radio_active = cmd::RadioActive::Ble;
    } else if (want == cmd::RadioActive::Wifi) {
      started = wifi_start(m);
      if (started) m.state.radio_active = cmd::RadioActive::Wifi;
    }
    m.start_failed = !started;
    m.start_failed_ms = now;
    return;
  }
  if (m.state.radio_active == cmd::RadioActive::Ble) ble_update(m);
  if (m.state.radio_active == cmd::RadioActive::Wifi) wifi_update(m);
}

}  // namespace arp::radio
