package com.luci.wearables.data

import com.luci.wearables.protocol.DeviceRecord
import kotlin.math.sqrt

enum class MotionState(val label: String) { Unknown("Waiting"), Still("Still"), Moving("Moving"), Active("Active") }

enum class Orientation(val label: String) {
    Unknown("Unknown"), FaceUp("Face up"), FaceDown("Face down"), Upright("Upright"), OnSide("On its side")
}

/** A compact, privacy-preserving description of a sensor window: what routers receive instead of raw samples by default. */
data class MotionSummary(
    val windowMs: Long,
    val samples: Int,
    val meanAccelG: Double,
    val accelStdG: Double,
    val peakAccelG: Double,
    val meanGyroDps: Double,
    val peakGyroDps: Double,
    val state: MotionState,
    val orientation: Orientation,
    val shocks: Int,
) {
    fun toJson(): String =
        "{\"window_ms\":$windowMs,\"samples\":$samples,\"mean_accel_g\":${r(meanAccelG)},\"accel_std_g\":${r(accelStdG)}," +
            "\"peak_accel_g\":${r(peakAccelG)},\"mean_gyro_dps\":${r(meanGyroDps)},\"peak_gyro_dps\":${r(peakGyroDps)}," +
            "\"motion\":\"${state.name.lowercase()}\",\"orientation\":\"${orientation.name.lowercase()}\",\"shocks\":$shocks}"

    fun describe(): String = buildString {
        append(state.label).append(", ").append(orientation.label.lowercase())
        append(". Mean |a| ").append("%.2f".format(meanAccelG)).append(" g (σ ").append("%.3f".format(accelStdG)).append(")")
        append(", mean rotation ").append("%.0f".format(meanGyroDps)).append(" °/s")
        if (shocks > 0) append(", ").append(shocks).append(if (shocks == 1) " shock" else " shocks")
        append('.')
    }

    private fun r(value: Double) = "%.4f".format(java.util.Locale.ROOT, value)

    companion object {
        val Empty = MotionSummary(0, 0, 0.0, 0.0, 0.0, 0.0, 0.0, MotionState.Unknown, Orientation.Unknown, 0)
    }
}

/** Pure feature extraction over a window of samples; cheap enough to run on every UI tick on a Fire tablet. */
object MotionFeatures {
    const val SHOCK_G = 2.5
    private const val STILL_STD_G = 0.02
    private const val STILL_GYRO_DPS = 6.0
    private const val ACTIVE_STD_G = 0.25
    private const val GRAVITY_AXIS_G = 0.8

    fun summarize(samples: List<DeviceRecord.Imu>): MotionSummary {
        if (samples.size < 2) return MotionSummary.Empty.copy(samples = samples.size)
        var sum = 0.0
        var sumSq = 0.0
        var peak = 0.0
        var gyroSum = 0.0
        var gyroPeak = 0.0
        var shocks = 0
        var aboveShock = false
        var mx = 0.0
        var my = 0.0
        var mz = 0.0
        for (sample in samples) {
            val magnitude = sqrt((sample.ax * sample.ax + sample.ay * sample.ay + sample.az * sample.az).toDouble())
            val gyro = sqrt((sample.gx * sample.gx + sample.gy * sample.gy + sample.gz * sample.gz).toDouble())
            sum += magnitude
            sumSq += magnitude * magnitude
            if (magnitude > peak) peak = magnitude
            gyroSum += gyro
            if (gyro > gyroPeak) gyroPeak = gyro
            if (magnitude >= SHOCK_G && !aboveShock) shocks++
            aboveShock = magnitude >= SHOCK_G
            mx += sample.ax
            my += sample.ay
            mz += sample.az
        }
        val n = samples.size.toDouble()
        val mean = sum / n
        val std = sqrt((sumSq / n - mean * mean).coerceAtLeast(0.0))
        val gyroMean = gyroSum / n
        val state = when {
            std < STILL_STD_G && gyroMean < STILL_GYRO_DPS -> MotionState.Still
            std > ACTIVE_STD_G -> MotionState.Active
            else -> MotionState.Moving
        }
        val gx = mx / n
        val gy = my / n
        val gz = mz / n
        val orientation = when {
            gz >= GRAVITY_AXIS_G -> Orientation.FaceUp
            gz <= -GRAVITY_AXIS_G -> Orientation.FaceDown
            kotlin.math.abs(gy) >= GRAVITY_AXIS_G -> Orientation.Upright
            kotlin.math.abs(gx) >= GRAVITY_AXIS_G -> Orientation.OnSide
            else -> Orientation.Unknown
        }
        val window = (samples.last().timestampMs - samples.first().timestampMs).let { if (it < 0) it + 0x1_0000_0000L else it }
        return MotionSummary(window, samples.size, mean, std, peak, gyroMean, gyroPeak, state, orientation, shocks)
    }
}
