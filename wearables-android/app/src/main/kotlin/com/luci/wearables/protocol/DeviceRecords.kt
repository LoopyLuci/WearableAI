package com.luci.wearables.protocol

import org.json.JSONObject

/** One validated record from the board's `arp2040-jsonl` v1 stream (telemetry plus command-channel replies). */
sealed interface DeviceRecord {
    data class Capabilities(
        val device: String,
        val imuAvailable: Boolean,
        val sampleRateHz: Int,
        val sensorRateHz: Int,
        val audioAvailable: Boolean,
        val initError: Int?,
        /** Command channel version advertised by `"commands":1` (firmware 0.2.0+); null on telemetry-only firmware. */
        val commandsVersion: Int?,
        /** Calibration revision (firmware 0.4.0+); changes whenever any host changes the calibration. */
        val calRev: Long? = null,
        /** True when the board's calibration differs from the defaults (firmware 0.4.0+). */
        val calibrated: Boolean? = null,
    ) : DeviceRecord

    data class Imu(
        val sequence: Long,
        val timestampMs: Long,
        val ax: Float,
        val ay: Float,
        val az: Float,
        val gx: Float,
        val gy: Float,
        val gz: Float,
    ) : DeviceRecord

    data class DeviceError(val operation: String, val code: Int) : DeviceRecord

    /** A `resp` record answering command [id]. [result] is set when [ok], otherwise [error]/[code]. */
    data class Response(
        val id: Long,
        val op: String,
        val ok: Boolean,
        val result: JSONObject?,
        val error: String?,
        val code: Int?,
    ) : DeviceRecord

    data class Event(val name: String) : DeviceRecord
}

data class DecodeBatch(val records: List<DeviceRecord>, val malformed: Int)
