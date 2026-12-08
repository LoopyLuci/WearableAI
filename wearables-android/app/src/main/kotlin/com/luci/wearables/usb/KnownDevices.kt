package com.luci.wearables.usb

import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice

object KnownDevices {
    const val ARDUINO_VID = 0x2341
    const val NANO_RP2040_CONNECT_PID = 0x005E
    const val SEEED_VID = 0x2886
    const val WIO_TERMINAL_PID = 0x802D

    fun isNanoRp2040(device: UsbDevice) = device.vendorId == ARDUINO_VID && device.productId == NANO_RP2040_CONNECT_PID

    fun isWioTerminal(device: UsbDevice) = device.vendorId == SEEED_VID && device.productId == WIO_TERMINAL_PID

    /** Any CDC serial device is listed (other boards may run the same firmware), the Nano first. */
    fun isSerialCandidate(device: UsbDevice): Boolean {
        if (isNanoRp2040(device)) return true
        if (device.deviceClass == UsbConstants.USB_CLASS_COMM) return true
        return (0 until device.interfaceCount).any { device.getInterface(it).interfaceClass == UsbConstants.USB_CLASS_CDC_DATA }
    }

    fun label(device: UsbDevice): String = when {
        isNanoRp2040(device) -> "Arduino Nano RP2040 Connect"
        isWioTerminal(device) -> "Seeed Wio Terminal"
        !device.productName.isNullOrBlank() -> device.productName!!
        else -> "USB serial device %04x:%04x".format(device.vendorId, device.productId)
    }
}
