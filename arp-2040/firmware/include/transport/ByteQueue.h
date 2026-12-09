/**
 * @file ByteQueue.h
 * @brief A fixed-size byte FIFO for the radio glue (portable, header-only).
 */
#ifndef TRANSPORT_BYTEQUEUE_H
#define TRANSPORT_BYTEQUEUE_H

#include <cstddef>
#include <cstdint>

namespace arp::radio {

template <size_t N>
class ByteQueue {
 public:
  size_t size() const { return _len; }
  size_t space() const { return N - _len; }
  bool empty() const { return _len == 0; }
  void clear() {
    _head = 0;
    _len = 0;
  }
  /// Appends all of `data`, or none of it when it does not fit.
  bool push_all(const uint8_t* data, size_t len) {
    if (len > space()) return false;
    for (size_t i = 0; i < len; ++i) _buf[(_head + _len + i) % N] = data[i];
    _len += len;
    return true;
  }
  /// Removes up to `max` bytes into `out`; returns how many.
  size_t pop(uint8_t* out, size_t max) {
    size_t n = max < _len ? max : _len;
    for (size_t i = 0; i < n; ++i) out[i] = _buf[(_head + i) % N];
    _head = (_head + n) % N;
    _len -= n;
    return n;
  }

 private:
  uint8_t _buf[N] = {};
  size_t _head = 0;
  size_t _len = 0;
};

}  // namespace arp::radio

#endif  // TRANSPORT_BYTEQUEUE_H
