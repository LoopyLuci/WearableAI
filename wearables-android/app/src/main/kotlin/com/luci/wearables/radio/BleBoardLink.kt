package com.luci.wearables.radio

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.content.Context
import android.os.Build
import java.util.ArrayDeque
import java.util.UUID

/**
 * Splits bytes into the writes a GATT link carries and hands them out one at a time: the next only after the last was confirmed.
 * Plain logic so it is tested on the JVM.
 */
class ChunkQueue(private val chunk: Int = RadioProtocol.CHUNK) {
    private val queue = ArrayDeque<ByteArray>()
    private var inFlight = false

    @Synchronized
    fun add(bytes: ByteArray) {
        var at = 0
        while (at < bytes.size) {
            val n = minOf(chunk, bytes.size - at)
            queue.add(bytes.copyOfRange(at, at + n))
            at += n
        }
    }

    /** The next chunk to write, or null when one is still in flight or nothing waits. */
    @Synchronized
    fun next(): ByteArray? {
        if (inFlight) return null
        val c = queue.poll() ?: return null
        inFlight = true
        return c
    }

    /** The write in flight finished. */
    @Synchronized
    fun done() {
        inFlight = false
    }

    @Synchronized
    fun clear() {
        queue.clear()
        inFlight = false
    }
}

/**
 * One GATT connection to a board: connects, finds the board's service, subscribes to its TX characteristic and writes frame bytes to
 * its RX characteristic in 20-byte chunks. It knows nothing of frames or keys; [RadioChannel] sits on top.
 *
 * Callbacks arrive on binder threads. Writes go through a [ChunkQueue] so only one is outstanding.
 */
@SuppressLint("MissingPermission") // BLUETOOTH_CONNECT is requested by the screen before a link is opened.
class BleBoardLink(
    private val context: Context,
    private val device: BluetoothDevice,
    private val callbacks: Callbacks,
) {
    interface Callbacks {
        /** The service was found and notifications are on: bytes can flow. */
        fun onReady()
        fun onBytes(bytes: ByteArray)
        fun onDisconnected(message: String)
    }

    private val queue = ChunkQueue()
    private var gatt: BluetoothGatt? = null
    private var rx: BluetoothGattCharacteristic? = null
    @Volatile private var closed = false

    fun connect() {
        gatt = device.connectGatt(context, false, gattCallback, BluetoothDevice.TRANSPORT_LE)
    }

    /** Queue frame bytes. Throws when the link is closed. */
    fun write(bytes: ByteArray) {
        if (closed) throw java.io.IOException("The Bluetooth link is closed.")
        queue.add(bytes)
        pump()
    }

    fun close() {
        if (closed) return
        closed = true
        queue.clear()
        runCatching { gatt?.disconnect() }
        runCatching { gatt?.close() }
        gatt = null
    }

    private fun pump() {
        val g = gatt ?: return
        val characteristic = rx ?: return
        val chunk = queue.next() ?: return
        val ok = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            g.writeCharacteristic(characteristic, chunk, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) == BluetoothStatusCodes.SUCCESS
        } else {
            @Suppress("DEPRECATION")
            run {
                characteristic.writeType = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
                characteristic.value = chunk
                g.writeCharacteristic(characteristic)
            }
        }
        if (!ok) fail("The board didn't take a Bluetooth write.")
    }

    private fun fail(message: String) {
        if (closed) return
        close()
        callbacks.onDisconnected(message)
    }

    private val gattCallback = object : BluetoothGattCallback() {
        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            when {
                newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS -> g.discoverServices()
                newState == BluetoothProfile.STATE_DISCONNECTED -> fail(if (status == BluetoothGatt.GATT_SUCCESS) "The board disconnected." else "Bluetooth link lost (status $status).")
                status != BluetoothGatt.GATT_SUCCESS -> fail("Couldn't connect over Bluetooth (status $status).")
            }
        }

        override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
            val service = g.getService(UUID.fromString(RadioProtocol.SERVICE_UUID))
            val tx = service?.getCharacteristic(UUID.fromString(RadioProtocol.TX_UUID))
            val receive = service?.getCharacteristic(UUID.fromString(RadioProtocol.RX_UUID))
            if (status != BluetoothGatt.GATT_SUCCESS || tx == null || receive == null) {
                fail("That Bluetooth device isn't a wearable board with radio firmware.")
                return
            }
            rx = receive
            if (!g.setCharacteristicNotification(tx, true)) {
                fail("Couldn't subscribe to the board.")
                return
            }
            val cccd = tx.getDescriptor(CCCD)
            if (cccd == null) {
                fail("The board's notifications can't be turned on.")
                return
            }
            val started = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                g.writeDescriptor(cccd, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE) == BluetoothStatusCodes.SUCCESS
            } else {
                @Suppress("DEPRECATION")
                run {
                    cccd.value = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                    g.writeDescriptor(cccd)
                }
            }
            if (!started) fail("Couldn't turn the board's notifications on.")
        }

        override fun onDescriptorWrite(g: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) {
            if (status != BluetoothGatt.GATT_SUCCESS) {
                fail("Couldn't turn the board's notifications on (status $status).")
                return
            }
            if (descriptor.uuid == CCCD) callbacks.onReady()
        }

        override fun onCharacteristicWrite(g: BluetoothGatt, characteristic: BluetoothGattCharacteristic, status: Int) {
            if (status != BluetoothGatt.GATT_SUCCESS) {
                fail("The board didn't take a Bluetooth write (status $status).")
                return
            }
            queue.done()
            pump()
        }

        override fun onCharacteristicChanged(g: BluetoothGatt, characteristic: BluetoothGattCharacteristic, value: ByteArray) {
            if (!closed) callbacks.onBytes(value)
        }

        @Deprecated("Replaced by the three-argument form on Android 13 and later.")
        override fun onCharacteristicChanged(g: BluetoothGatt, characteristic: BluetoothGattCharacteristic) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU && !closed) {
                @Suppress("DEPRECATION")
                characteristic.value?.let(callbacks::onBytes)
            }
        }
    }

    private companion object {
        val CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
    }
}
