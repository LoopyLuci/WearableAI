package com.luci.wearables.calibration

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import kotlin.math.abs

/**
 * The board's calibration profile (firmware 0.4.0, `cal_get` / `cal_set`), with the same members, defaults and ranges as the
 * firmware and WearableAI Studio. The board applies the sensor members (offsets, scales, gyro bias, mounting, low-pass filter,
 * stream rate) to telemetry; the host members (angle zero, stride, height, speed correction) are stored on the board so
 * every host shares one profile, and applied here. See docs/CALIBRATION.md.
 */
data class Calibration(
    val accelBias: List<Double> = listOf(0.0, 0.0, 0.0),
    val accelScale: List<Double> = listOf(1.0, 1.0, 1.0),
    val gyroBias: List<Double> = listOf(0.0, 0.0, 0.0),
    val mount: String = "+x+y+z",
    val lpfHz: Double = 0.0,
    val rateHz: Int = 20,
    val roll0: Double = 0.0,
    val pitch0: Double = 0.0,
    val strideM: Double = 0.0,
    val heightCm: Int = 0,
    val speedScale: Double = 1.0,
) {
    /** Null when valid, otherwise the reason (same limits the firmware enforces). */
    fun problem(): String? {
        if (accelBias.size != 3 || accelScale.size != 3 || gyroBias.size != 3) return "Each sensor needs three axes."
        if (accelBias.any { !inRange(it, -0.5, 0.5) }) return "Accelerometer offset must be within ±0.5 g per axis."
        if (accelScale.any { !inRange(it, 0.8, 1.25) }) return "Accelerometer scale must be between 0.8 and 1.25."
        if (gyroBias.any { !inRange(it, -50.0, 50.0) }) return "Gyro bias must be within ±50 °/s per axis."
        if (Mount.parse(mount) == null) return "Mounting must look like +x+y+z (a rotation, not a mirror image)."
        if (!inRange(lpfHz, 0.0, 25.0)) return "Low-pass cutoff must be 0 (off) to 25 Hz."
        if (rateHz !in RATES) return "Sample rate must be 5, 10, 20 or 50 Hz."
        if (!inRange(roll0, -180.0, 180.0) || !inRange(pitch0, -90.0, 90.0)) return "Angle zero must be roll ±180° and pitch ±90°."
        if (!(strideM == 0.0 || inRange(strideM, 0.2, 2.5))) return "Stride must be 0 (use height) or 0.2 to 2.5 m."
        if (!(heightCm == 0 || heightCm in 50..250)) return "Height must be 0 (not set) or 50 to 250 cm."
        if (!inRange(speedScale, 0.5, 2.0)) return "Speed correction must be between 0.5 and 2.0."
        return null
    }

    val isValid: Boolean get() = problem() == null

    /** Walked stride, else estimated from height, else null. */
    fun effectiveStride(): Pair<Double, String>? = when {
        strideM > 0 -> strideM to "calibrated"
        heightCm > 0 -> CalibrationMath.strideFromHeight(heightCm) to "estimated from height"
        else -> null
    }

    /** Compact `cal_set` arguments with the board's precision, byte-identical to Studio's encoding. */
    fun toArgsJson(persist: Boolean): String {
        fun triple(v: List<Double>, d: Int) = v.joinToString(",", "[", "]") { fx(it, d) }
        val canonicalMount = Mount.parse(mount)?.toString() ?: mount
        return "{\"ab\":${triple(accelBias, 5)},\"as\":${triple(accelScale, 5)},\"gb\":${triple(gyroBias, 4)}," +
            "\"mount\":\"$canonicalMount\",\"lpf_hz\":${fx(lpfHz, 2)},\"rate_hz\":$rateHz,\"roll0\":${fx(roll0, 2)}," +
            "\"pitch0\":${fx(pitch0, 2)},\"stride_m\":${fx(strideM, 3)},\"height_cm\":$heightCm," +
            "\"speed_scale\":${fx(speedScale, 3)},\"persist\":$persist}"
    }

    fun toJson(): JSONObject = JSONObject()
        .put("ab", JSONArray(accelBias)).put("as", JSONArray(accelScale)).put("gb", JSONArray(gyroBias))
        .put("mount", mount).put("lpf_hz", lpfHz).put("rate_hz", rateHz).put("roll0", roll0).put("pitch0", pitch0)
        .put("stride_m", strideM).put("height_cm", heightCm).put("speed_scale", speedScale)

    companion object {
        val RATES = listOf(5, 10, 20, 50)

        fun fromJson(json: JSONObject): Calibration {
            fun triple(name: String, default: Double): List<Double> =
                json.optJSONArray(name)?.let { a -> List(3) { a.optDouble(it, Double.NaN) } } ?: listOf(default, default, default)
            return Calibration(
                accelBias = triple("ab", 0.0),
                accelScale = triple("as", 1.0),
                gyroBias = triple("gb", 0.0),
                mount = json.optString("mount", "+x+y+z"),
                lpfHz = json.optDouble("lpf_hz", 0.0),
                rateHz = json.optInt("rate_hz", 20),
                roll0 = json.optDouble("roll0", 0.0),
                pitch0 = json.optDouble("pitch0", 0.0),
                strideM = json.optDouble("stride_m", 0.0),
                heightCm = json.optInt("height_cm", 0),
                speedScale = json.optDouble("speed_scale", 1.0),
            )
        }

        private fun inRange(v: Double, lo: Double, hi: Double) = v.isFinite() && v >= lo && v <= hi

        /** Fixed decimals with a dot and without a negative zero. */
        fun fx(value: Double, decimals: Int): String {
            val text = String.format(Locale.ROOT, "%.${decimals}f", value)
            return if (text.startsWith("-") && text.drop(1).all { it == '0' || it == '.' }) text.drop(1) else text
        }
    }
}

/** What `cal_get` / `cal_set` return: the profile plus the board's bookkeeping. */
data class BoardCalibration(val calibration: Calibration, val rev: Long, val isDefault: Boolean, val persisted: Boolean) {
    companion object {
        fun from(result: JSONObject) = BoardCalibration(
            calibration = Calibration.fromJson(result),
            rev = result.optLong("rev"),
            isDefault = result.optBoolean("default", true),
            persisted = result.optBoolean("persisted"),
        )
    }
}

/** A named profile file, shared with WearableAI Studio (format `arp2040-calibration`, version 1). */
data class CalibrationProfile(
    val name: String,
    val calibration: Calibration,
    val savedUnix: Long = System.currentTimeMillis() / 1000,
    val source: String = "Wearables",
    val notes: String = "",
) {
    fun toJson(): JSONObject = JSONObject()
        .put("format", FORMAT).put("version", VERSION).put("name", name).put("savedUnix", savedUnix)
        .put("source", source).put("notes", notes).put("calibration", calibration.toJson())

    companion object {
        const val FORMAT = "arp2040-calibration"
        const val VERSION = 1

        fun parse(text: String): CalibrationProfile {
            val json = try {
                JSONObject(text)
            } catch (error: Exception) {
                throw IllegalArgumentException("Not a calibration profile.")
            }
            require(json.optString("format") == FORMAT && json.optInt("version") == VERSION) {
                "This file is not an ARP-2040 calibration profile (version 1)."
            }
            val name = json.optString("name").trim()
            require(name.isNotEmpty()) { "The profile has no name." }
            val calibration = Calibration.fromJson(json.optJSONObject("calibration") ?: throw IllegalArgumentException("The profile has no calibration."))
            calibration.problem()?.let { throw IllegalArgumentException(it) }
            return CalibrationProfile(name, calibration, json.optLong("savedUnix"), json.optString("source", ""), json.optString("notes", ""))
        }

        fun safeFileName(name: String): String {
            val cleaned = name.trim().map { if (it.isLetterOrDigit() && it.code < 128 || it == '-' || it == '_' || it == ' ') it else '_' }.joinToString("").trim()
            require(cleaned.isNotEmpty() && cleaned.length <= 64) { "Profile names need 1-64 letters, digits, spaces, - or _." }
            return cleaned
        }
    }
}

internal fun Double.near(other: Double, tol: Double = 1e-9) = abs(this - other) <= tol
