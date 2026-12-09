package com.luci.wearables.radio

import android.annotation.SuppressLint
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.os.ParcelUuid
import java.util.UUID

/** A board heard advertising the radio service. */
data class BleBoard(val address: String, val name: String, val rssi: Int)

/**
 * Scans for boards by the service UUID they advertise (the board's `WAI-<last 8 digits of its id>` name is only for people). Needs
 * BLUETOOTH_SCAN (and BLUETOOTH_CONNECT to read a name) on Android 12 and later, and location on 11 and earlier; the screen asks first.
 */
@SuppressLint("MissingPermission")
class BleScanner(private val context: Context) {
    private var callback: ScanCallback? = null

    val adapter: BluetoothAdapter? get() = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter

    fun device(address: String): BluetoothDevice? = runCatching { adapter?.getRemoteDevice(address) }.getOrNull()

    /** Reports each board once per scan, and again when its name or signal strength changes enough to matter. */
    fun start(onFound: (BleBoard) -> Unit, onFailed: (String) -> Unit): Boolean {
        stop()
        val scanner = adapter?.takeIf { it.isEnabled }?.bluetoothLeScanner ?: run {
            onFailed("Turn Bluetooth on to look for the board.")
            return false
        }
        val filters = listOf(ScanFilter.Builder().setServiceUuid(ParcelUuid(UUID.fromString(RadioProtocol.SERVICE_UUID))).build())
        val settings = ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build()
        val cb = object : ScanCallback() {
            override fun onScanResult(callbackType: Int, result: ScanResult) {
                val name = result.scanRecord?.deviceName ?: runCatching { result.device.name }.getOrNull().orEmpty()
                onFound(BleBoard(result.device.address, name, result.rssi))
            }

            override fun onScanFailed(errorCode: Int) = onFailed("Bluetooth scan failed (code $errorCode).")
        }
        callback = cb
        return runCatching { scanner.startScan(filters, settings, cb) }.fold(
            onSuccess = { true },
            onFailure = {
                callback = null
                onFailed("Allow Bluetooth access to look for the board.")
                false
            },
        )
    }

    fun stop() {
        val cb = callback ?: return
        callback = null
        runCatching { adapter?.bluetoothLeScanner?.stopScan(cb) }
    }
}
