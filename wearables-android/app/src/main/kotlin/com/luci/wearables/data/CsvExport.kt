package com.luci.wearables.data

import com.luci.wearables.protocol.DeviceRecord

object CsvExport {
    const val HEADER = "sequence,uptime_ms,accel_x_g,accel_y_g,accel_z_g,gyro_x_dps,gyro_y_dps,gyro_z_dps"

    fun write(samples: List<DeviceRecord.Imu>, out: Appendable) {
        out.append(HEADER).append("\r\n")
        samples.forEach { s ->
            out.append(s.sequence.toString()).append(',').append(s.timestampMs.toString())
            floatArrayOf(s.ax, s.ay, s.az, s.gx, s.gy, s.gz).forEach { out.append(',').append(it.toString()) }
            out.append("\r\n")
        }
    }
}
