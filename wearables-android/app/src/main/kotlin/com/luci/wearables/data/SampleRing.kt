package com.luci.wearables.data

import com.luci.wearables.protocol.DeviceRecord

/**
 * Fixed-capacity ring of IMU samples. One writer (the USB reader thread) and any number of readers that take [snapshot]s;
 * a single lock keeps it simple and cheap at the board's 5-50 Hz. Capacity is chosen by [com.luci.wearables.settings.PerformanceProfile].
 */
class SampleRing(capacity: Int) {
    private val lock = Any()
    private var buffer = arrayOfNulls<DeviceRecord.Imu>(capacity.coerceAtLeast(16))
    private var start = 0
    private var size = 0

    val capacity: Int get() = synchronized(lock) { buffer.size }

    fun add(sample: DeviceRecord.Imu) = synchronized(lock) {
        val index = (start + size) % buffer.size
        buffer[index] = sample
        if (size < buffer.size) size++ else start = (start + 1) % buffer.size
    }

    fun clear() = synchronized(lock) {
        buffer.fill(null)
        start = 0
        size = 0
    }

    fun resize(capacity: Int) = synchronized(lock) {
        val keep = snapshotLocked().takeLast(capacity.coerceAtLeast(16))
        buffer = arrayOfNulls(capacity.coerceAtLeast(16))
        start = 0
        size = 0
        keep.forEach { sample ->
            buffer[size++] = sample
        }
    }

    /** Oldest first. [limit] returns only the newest samples. */
    fun snapshot(limit: Int = Int.MAX_VALUE): List<DeviceRecord.Imu> = synchronized(lock) {
        val all = snapshotLocked()
        if (all.size <= limit) all else all.subList(all.size - limit, all.size).toList()
    }

    private fun snapshotLocked(): List<DeviceRecord.Imu> = List(size) { offset -> buffer[(start + offset) % buffer.size]!! }
}
