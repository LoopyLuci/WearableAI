package com.luci.wearables.calibration

import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.ceil
import kotlin.math.roundToInt
import kotlin.math.sqrt

/** One of the six board directions (board frame: +X toward the USB end, +Z out of the component side). */
enum class Face(val wire: String, val axis: Int, val positive: Boolean, val label: String, val hint: String) {
    PosZ("+z", 2, true, "Top / components (+Z)", "Flat, components facing up"),
    NegZ("-z", 2, false, "Bottom (−Z)", "Flat, components facing down"),
    PosX("+x", 0, true, "USB end (+X)", "On its edge, USB end pointing up"),
    NegX("-x", 0, false, "Far end (−X)", "On its edge, USB end pointing down"),
    PosY("+y", 1, true, "Left edge (+Y)", "On its long side, left edge up (USB facing you)"),
    NegY("-y", 1, false, "Right edge (−Y)", "On its long side, right edge up (USB facing you)");

    val vector: DoubleArray get() = DoubleArray(3).also { it[axis] = if (positive) 1.0 else -1.0 }

    companion object {
        fun fromWire(text: String): Face? = entries.firstOrNull { it.wire == text.lowercase() }

        /** The face pointing up for a still reading of about +1 g on one axis, or null when unclear. */
        fun fromGravity(a: DoubleArray): Face? {
            val axis = (0..2).maxBy { abs(a[it]) }
            val v = a[axis]
            if (abs(v) < 0.8 || abs(v) > 1.25) return null
            if ((0..2).any { it != axis && abs(a[it]) >= 0.35 }) return null
            return entries.first { it.axis == axis && it.positive == (v > 0) }
        }
    }
}

/** Signed axis permutation: body axis i = sign * board axis. Body frame: x forward, y left, z up. */
class Mount private constructor(val axes: IntArray) {
    fun apply(board: DoubleArray) = DoubleArray(3) { i -> sign(axes[i]) * board[abs(axes[i]) - 1] }
    fun invert(body: DoubleArray) = DoubleArray(3).also { out -> for (i in 0..2) out[abs(axes[i]) - 1] = sign(axes[i]) * body[i] }
    override fun toString() = axes.joinToString("") { (if (it < 0) "-" else "+") + "xyz"[abs(it) - 1] }
    override fun equals(other: Any?) = other is Mount && other.axes.contentEquals(axes)
    override fun hashCode() = axes.contentHashCode()

    companion object {
        private fun sign(v: Int) = if (v < 0) -1.0 else 1.0

        fun of(axes: IntArray): Mount? = if (isRotation(axes)) Mount(axes.copyOf()) else null

        fun parse(text: String): Mount? {
            if (text.length != 6) return null
            val axes = IntArray(3)
            for (i in 0..2) {
                val s = when (text[i * 2]) { '+' -> 1; '-' -> -1; else -> return null }
                val a = when (text[i * 2 + 1].lowercaseChar()) { 'x' -> 1; 'y' -> 2; 'z' -> 3; else -> return null }
                axes[i] = s * a
            }
            return of(axes)
        }

        fun isRotation(axes: IntArray): Boolean {
            if (axes.size != 3) return false
            val abs = axes.map { abs(it) }
            if (abs.sorted() != listOf(1, 2, 3)) return false
            var inversions = 0
            for (i in 0..2) for (j in i + 1..2) if (abs[i] > abs[j]) inversions++
            val parity = if (inversions % 2 == 0) 1 else -1
            val signs = axes.fold(1) { acc, v -> if (v < 0) -acc else acc }
            return parity * signs == 1
        }

        /** Mount from the board face that points up and the one that points forward when worn. */
        fun fromUpForward(up: Face, forward: Face): Mount? {
            if (up.axis == forward.axis) return null
            val x = forward.vector
            val z = up.vector
            val y = doubleArrayOf(z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0])
            fun toAxis(v: DoubleArray): Int {
                val i = (0..2).first { abs(v[it]) > 0.5 }
                return (i + 1) * if (v[i] < 0) -1 else 1
            }
            return of(intArrayOf(toAxis(x), toAxis(y), toAxis(z)))
        }
    }
}

data class SixPositionResult(val accelBias: List<Double>, val accelScale: List<Double>, val maxErrorBeforeG: Double, val maxErrorAfterG: Double)

data class LiveAnalysis(
    val count: Int = 0,
    val still: Boolean = false,
    val accelMean: DoubleArray = DoubleArray(3),
    val gyroMean: DoubleArray = DoubleArray(3),
    val accelStdG: Double = 0.0,
    val gyroStdDps: Double = 0.0,
    val rawAccelMean: DoubleArray = DoubleArray(3),
    val rawGyroMean: DoubleArray = DoubleArray(3),
    val faceUp: Face? = null,
    val rollDeg: Double = 0.0,
    val pitchDeg: Double = 0.0,
    val accelMagnitudeG: Double = 0.0,
    val linearAccelG: Double = 0.0,
    val steps: Int = 0,
    val durationS: Double = 0.0,
    val cadenceSpm: Double = 0.0,
    val strideM: Double? = null,
    val strideSource: String? = null,
    val speedMps: Double? = null,
) {
    val linearAccelMs2: Double get() = linearAccelG * CalibrationMath.G
}

/** Wizard math, mirroring `arp-2040-studio/src-tauri/src/calibration.rs` so both apps give the same answers. */
object CalibrationMath {
    const val G = 9.80665
    const val STRIDE_PER_HEIGHT = 0.414
    const val STILL_ACCEL_STD_G = 0.015
    const val STILL_GYRO_STD_DPS = 1.0
    const val STEP_THRESHOLD_G = 0.12

    fun norm(v: DoubleArray) = sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])

    fun accelToRaw(cal: Calibration, body: DoubleArray): DoubleArray {
        val board = (Mount.parse(cal.mount) ?: error("bad mount")).invert(body)
        return DoubleArray(3) { board[it] / cal.accelScale[it] + cal.accelBias[it] }
    }

    fun gyroToRaw(cal: Calibration, body: DoubleArray): DoubleArray {
        val board = (Mount.parse(cal.mount) ?: error("bad mount")).invert(body)
        return DoubleArray(3) { board[it] + cal.gyroBias[it] }
    }

    /** offset = (up + down) / 2 and scale = 2 / (up - down) per axis, so corrected readings are ±1 g. */
    fun solveSixPosition(captures: Map<Face, DoubleArray>): SixPositionResult {
        val bias = DoubleArray(3)
        val scale = DoubleArray(3) { 1.0 }
        for (axis in 0..2) {
            val up = captures[Face.entries.first { it.axis == axis && it.positive }] ?: throw IllegalArgumentException("Position ${Face.entries.first { it.axis == axis && it.positive }.wire} has not been captured yet.")
            val down = captures[Face.entries.first { it.axis == axis && !it.positive }] ?: throw IllegalArgumentException("Position ${Face.entries.first { it.axis == axis && !it.positive }.wire} has not been captured yet.")
            val span = up[axis] - down[axis]
            require(span in 1.6..2.5) { "The ${"XYZ"[axis]} axis readings are inconsistent (span ${String.format(java.util.Locale.ROOT, "%.2f", span)} g, expected about 2 g). Hold the board still on each face and capture again." }
            bias[axis] = (up[axis] + down[axis]) / 2
            scale[axis] = 2 / span
        }
        val corrected = { raw: DoubleArray -> DoubleArray(3) { (raw[it] - bias[it]) * scale[it] } }
        val before = captures.values.maxOf { abs(norm(it) - 1) }
        val after = captures.values.maxOf { abs(norm(corrected(it)) - 1) }
        val check = Calibration(accelBias = bias.toList(), accelScale = scale.toList())
        check.problem()?.let { throw IllegalArgumentException("The result is outside the sensor's plausible range: $it") }
        return SixPositionResult(bias.toList(), scale.toList(), before, after)
    }

    /** Roll and pitch in degrees from a body-frame accelerometer reading, relative to the stored zero. */
    fun tiltAngles(a: DoubleArray, roll0: Double, pitch0: Double): Pair<Double, Double> {
        val roll = Math.toDegrees(atan2(a[1], a[2]))
        val pitch = Math.toDegrees(atan2(-a[0], sqrt(a[1] * a[1] + a[2] * a[2])))
        var r = roll - roll0
        while (r > 180) r -= 360
        while (r < -180) r += 360
        return r to (pitch - pitch0).coerceIn(-90.0, 90.0)
    }

    fun strideFromHeight(heightCm: Int) = STRIDE_PER_HEIGHT * heightCm / 100.0

    /** Peaks of the detrended accelerometer magnitude above [thresholdG], at least 0.3 s apart. */
    fun countSteps(accel: List<DoubleArray>, rateHz: Double, thresholdG: Double = STEP_THRESHOLD_G): Int {
        if (accel.size < 3 || rateHz <= 0) return 0
        val mags = accel.map(::norm)
        val window = rateHz.roundToInt().coerceAtLeast(3)
        val minGap = ceil(0.3 * rateHz).toInt().coerceAtLeast(1)
        val detrended = DoubleArray(mags.size)
        var sum = 0.0
        for (i in mags.indices) {
            sum += mags[i]
            if (i >= window) sum -= mags[i - window]
            detrended[i] = mags[i] - sum / minOf(i + 1, window)
        }
        var steps = 0
        var lastPeak = -1
        var armed = true
        for (i in 1 until detrended.size - 1) {
            val v = detrended[i]
            if (v < thresholdG * 0.3) armed = true
            val peak = v >= thresholdG && v >= detrended[i - 1] && v > detrended[i + 1]
            if (peak && armed && (lastPeak < 0 || i - lastPeak >= minGap)) {
                steps++
                lastPeak = i
                armed = false
            }
        }
        return steps
    }

    /** Stride from a calibration walk: a known distance, or a known time at a known (treadmill) speed. */
    fun strideFromWalk(steps: Int, distanceM: Double?, durationS: Double, speedMps: Double?): Double {
        require(steps >= 10) { "Walk at least 10 steps so the stride is meaningful." }
        val distance = when {
            distanceM != null && distanceM > 0 -> distanceM
            speedMps != null && speedMps > 0 && durationS > 0 -> speedMps * durationS
            else -> throw IllegalArgumentException("Enter the distance walked, or the treadmill speed.")
        }
        val stride = distance / steps
        require(stride in 0.2..2.5) { "That gives ${String.format(java.util.Locale.ROOT, "%.2f", stride)} m per step, which is outside 0.2-2.5 m. Check the distance and walk again." }
        return stride
    }

    private fun meanStd(values: List<DoubleArray>): Pair<DoubleArray, Double> {
        val n = values.size.toDouble()
        val mean = DoubleArray(3)
        values.forEach { v -> for (i in 0..2) mean[i] += v[i] / n }
        val variance = values.sumOf { v -> (0..2).sumOf { (v[it] - mean[it]) * (v[it] - mean[it]) } } / n
        return mean to sqrt(variance)
    }

    /** Samples are [ax, ay, az, gx, gy, gz] as streamed (calibrated, body frame). */
    fun analyze(samples: List<DoubleArray>, rateHz: Double, cal: Calibration): LiveAnalysis {
        if (samples.isEmpty()) return LiveAnalysis()
        val accel = samples.map { doubleArrayOf(it[0], it[1], it[2]) }
        val gyro = samples.map { doubleArrayOf(it[3], it[4], it[5]) }
        val (accelMean, accelStd) = meanStd(accel)
        val (gyroMean, gyroStd) = meanStd(gyro)
        val still = samples.size >= 5 && accelStd < STILL_ACCEL_STD_G && gyroStd < STILL_GYRO_STD_DPS
        val rawAccel = accelToRaw(cal, accelMean)
        val rawGyro = gyroToRaw(cal, gyroMean)
        val (smooth, _) = meanStd(accel.takeLast(5))
        val (roll, pitch) = tiltAngles(smooth, cal.roll0, cal.pitch0)
        val magnitude = norm(accel.last())
        val rate = if (rateHz > 0) rateHz else cal.rateHz.toDouble()
        val steps = countSteps(accel, rate)
        val duration = samples.size / rate
        val stride = cal.effectiveStride()
        return LiveAnalysis(
            count = samples.size,
            still = still,
            accelMean = accelMean,
            gyroMean = gyroMean,
            accelStdG = accelStd,
            gyroStdDps = gyroStd,
            rawAccelMean = rawAccel,
            rawGyroMean = rawGyro,
            faceUp = if (still) Face.fromGravity(rawAccel) else null,
            rollDeg = roll,
            pitchDeg = pitch,
            accelMagnitudeG = magnitude,
            linearAccelG = magnitude - 1.0,
            steps = steps,
            durationS = duration,
            cadenceSpm = if (duration > 0) steps / duration * 60 else 0.0,
            strideM = stride?.first,
            strideSource = stride?.second,
            speedMps = stride?.let { steps * it.first / duration.coerceAtLeast(1e-6) * cal.speedScale },
        )
    }
}
