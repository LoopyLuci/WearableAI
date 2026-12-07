package com.luci.wearables.usb

import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbEndpoint
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbManager
import java.io.IOException

/**
 * A minimal USB CDC-ACM port over Android's USB host API, enough for the board's JSONL link: it claims the data
 * interface, sets 921600 8N1 and raises DTR/RTS. DTR matters: firmware 0.3.0 ties pairing and reset to the USB session
 * that DTR opens, and drops pending pairings when it falls. No third-party driver is needed for the RP2040's CDC stack.
 */
class UsbCdcPort private constructor(
    private val connection: UsbDeviceConnection,
    private val control: UsbInterface?,
    private val data: UsbInterface,
    private val inEndpoint: UsbEndpoint,
    private val outEndpoint: UsbEndpoint,
) {
    private val writeLock = Any()
    @Volatile private var closed = false

    /** Reads into [buffer]; returns bytes read, 0 on timeout. Throws when the port is closed. */
    fun read(buffer: ByteArray, timeoutMs: Int): Int {
        if (closed) throw IOException("Port closed")
        val count = connection.bulkTransfer(inEndpoint, buffer, buffer.size, timeoutMs)
        return if (count < 0) 0 else count
    }

    fun writeLine(line: String) {
        val bytes = (line + "\n").toByteArray(Charsets.UTF_8)
        synchronized(writeLock) {
            if (closed) throw IOException("The board is disconnected.")
            var offset = 0
            while (offset < bytes.size) {
                val chunk = minOf(outEndpoint.maxPacketSize.coerceAtLeast(64), bytes.size - offset)
                val sent = connection.bulkTransfer(outEndpoint, bytes, offset, chunk, WRITE_TIMEOUT_MS)
                if (sent <= 0) throw IOException("Couldn't write to the board.")
                offset += sent
            }
        }
    }

    fun close() {
        if (closed) return
        closed = true
        runCatching { setControlLines(dtr = false) }
        runCatching { connection.releaseInterface(data) }
        control?.let { runCatching { connection.releaseInterface(it) } }
        runCatching { connection.close() }
    }

    private fun setControlLines(dtr: Boolean) {
        val value = if (dtr) 0x03 else 0x00 // DTR | RTS
        connection.controlTransfer(REQUEST_TYPE_CLASS_INTERFACE_OUT, SET_CONTROL_LINE_STATE, value, controlIndex(), null, 0, CONTROL_TIMEOUT_MS)
    }

    private fun controlIndex(): Int = (control ?: data).id

    private fun configure() {
        val coding = byteArrayOf(
            (BAUD and 0xFF).toByte(), ((BAUD shr 8) and 0xFF).toByte(), ((BAUD shr 16) and 0xFF).toByte(), ((BAUD shr 24) and 0xFF).toByte(),
            0, // 1 stop bit
            0, // no parity
            8, // data bits
        )
        val coded = connection.controlTransfer(REQUEST_TYPE_CLASS_INTERFACE_OUT, SET_LINE_CODING, 0, controlIndex(), coding, coding.size, CONTROL_TIMEOUT_MS)
        if (coded < 0) throw IOException("The board refused the serial settings.")
        if (connection.controlTransfer(REQUEST_TYPE_CLASS_INTERFACE_OUT, SET_CONTROL_LINE_STATE, 0x03, controlIndex(), null, 0, CONTROL_TIMEOUT_MS) < 0) {
            throw IOException("Couldn't open the board's serial session (DTR).")
        }
    }

    companion object {
        const val BAUD = 921_600
        private const val SET_LINE_CODING = 0x20
        private const val SET_CONTROL_LINE_STATE = 0x22
        private const val REQUEST_TYPE_CLASS_INTERFACE_OUT = 0x21
        private const val CONTROL_TIMEOUT_MS = 1_000
        private const val WRITE_TIMEOUT_MS = 1_000

        fun open(manager: UsbManager, device: UsbDevice): UsbCdcPort {
            var control: UsbInterface? = null
            var data: UsbInterface? = null
            var input: UsbEndpoint? = null
            var output: UsbEndpoint? = null
            for (index in 0 until device.interfaceCount) {
                val candidate = device.getInterface(index)
                when (candidate.interfaceClass) {
                    UsbConstants.USB_CLASS_COMM -> if (control == null) control = candidate
                    UsbConstants.USB_CLASS_CDC_DATA -> if (data == null) {
                        var i: UsbEndpoint? = null
                        var o: UsbEndpoint? = null
                        for (e in 0 until candidate.endpointCount) {
                            val endpoint = candidate.getEndpoint(e)
                            if (endpoint.type != UsbConstants.USB_ENDPOINT_XFER_BULK) continue
                            if (endpoint.direction == UsbConstants.USB_DIR_IN) i = endpoint else o = endpoint
                        }
                        if (i != null && o != null) {
                            data = candidate
                            input = i
                            output = o
                        }
                    }
                }
            }
            if (data == null || input == null || output == null) throw IOException("This USB device has no CDC serial interface.")
            val connection = manager.openDevice(device) ?: throw IOException("Android didn't open the device. Allow USB access and try again.")
            if (control != null && !connection.claimInterface(control, true)) {
                connection.close()
                throw IOException("Another app is using the board.")
            }
            if (!connection.claimInterface(data, true)) {
                connection.close()
                throw IOException("Another app is using the board.")
            }
            return UsbCdcPort(connection, control, data, input, output).also { port ->
                try {
                    port.configure()
                } catch (error: IOException) {
                    port.close()
                    throw error
                }
            }
        }
    }
}
