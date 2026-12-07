package com.luci.wearables

import com.luci.wearables.calibration.BoardCalibration
import com.luci.wearables.calibration.Calibration
import com.luci.wearables.calibration.CalibrationMath
import com.luci.wearables.calibration.CalibrationProfile
import com.luci.wearables.calibration.CalibrationStore
import com.luci.wearables.calibration.Face
import com.luci.wearables.calibration.Mount
import com.luci.wearables.protocol.CommandLines
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.file.Files
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.sin

/** Mirrors the Rust tests in arp-2040-studio/src-tauri/src/calibration.rs so both apps compute the same results. */
class CalibrationTest {
    private fun close(a: Double, b: Double, tol: Double) = abs(a - b) <= tol

    // contentEquals treats -0.0 and 0.0 as different, so compare numerically.
    private fun same(a: DoubleArray, b: DoubleArray) = a.size == b.size && a.indices.all { a[it] == b[it] }

    @Test
    fun mountParsingAndRotationCheck() {
        assertEquals("+x+y+z", Mount.parse("+x+y+z").toString())
        assertEquals("-y+x+z", Mount.parse("-Y+X+z").toString())
        assertNotNull(Mount.parse("+x-y-z"))
        assertNull("mirror image", Mount.parse("+y+x+z"))
        assertNull(Mount.parse("+x+x+z"))
        assertNull(Mount.parse("x+y+z"))
        val m = Mount.parse("-y+x+z")!!
        val v = doubleArrayOf(0.1, 0.2, 0.3)
        assertTrue(same(m.apply(v), doubleArrayOf(-0.2, 0.1, 0.3)))
        assertTrue(same(m.invert(m.apply(v)), v))
    }

    @Test
    fun everyUpForwardPairGivesARotation() {
        for (up in Face.entries) for (forward in Face.entries) {
            val mount = Mount.fromUpForward(up, forward)
            if (up.axis == forward.axis) {
                assertNull(mount)
                continue
            }
            assertNotNull("$up $forward", mount)
            assertTrue("$up $forward", same(mount!!.apply(up.vector), doubleArrayOf(0.0, 0.0, 1.0)))
            assertTrue("$up $forward", same(mount.apply(forward.vector), doubleArrayOf(1.0, 0.0, 0.0)))
        }
        assertEquals("+x+y+z", Mount.fromUpForward(Face.PosZ, Face.PosX).toString())
    }

    @Test
    fun sixPositionRecoversOffsetAndScale() {
        val bias = doubleArrayOf(0.031, -0.018, 0.052)
        val gain = doubleArrayOf(1.012, 0.987, 1.024)
        val captures = Face.entries.associateWith { face -> DoubleArray(3) { face.vector[it] * gain[it] + bias[it] } }
        val r = CalibrationMath.solveSixPosition(captures)
        for (i in 0..2) {
            assertTrue(close(r.accelBias[i], bias[i], 1e-9))
            assertTrue(close(r.accelScale[i], 1 / gain[i], 1e-9))
        }
        assertTrue(r.maxErrorBeforeG > 0.02)
        assertTrue(r.maxErrorAfterG < 1e-9)
    }

    @Test
    fun sixPositionRejectsMissingOrBadCaptures() {
        val all = Face.entries.associateWith { it.vector }
        assertThrows(IllegalArgumentException::class.java) { CalibrationMath.solveSixPosition(all - Face.NegY) }
        val wrong = all + (Face.NegZ to doubleArrayOf(0.0, 0.0, 0.9))
        val error = assertThrows(IllegalArgumentException::class.java) { CalibrationMath.solveSixPosition(wrong) }
        assertTrue(error.message!!.contains("inconsistent"))
    }

    @Test
    fun telemetryInvertsToRawReadings() {
        val cal = Calibration(accelBias = listOf(0.02, -0.01, 0.03), accelScale = listOf(1.01, 0.99, 1.02), gyroBias = listOf(0.5, -1.0, 0.25), mount = "-y+x+z")
        val raw = doubleArrayOf(0.3, -0.4, 0.9)
        val board = DoubleArray(3) { (raw[it] - cal.accelBias[it]) * cal.accelScale[it] }
        val body = Mount.parse(cal.mount)!!.apply(board)
        val back = CalibrationMath.accelToRaw(cal, body)
        for (i in 0..2) assertTrue(close(back[i], raw[i], 1e-12))
        val gRaw = doubleArrayOf(10.0, -5.0, 2.0)
        val gBody = Mount.parse(cal.mount)!!.apply(DoubleArray(3) { gRaw[it] - cal.gyroBias[it] })
        assertTrue(same(CalibrationMath.gyroToRaw(cal, gBody), gRaw))
    }

    @Test
    fun facesFromGravity() {
        assertEquals(Face.PosZ, Face.fromGravity(doubleArrayOf(0.01, -0.02, 0.99)))
        assertEquals(Face.NegX, Face.fromGravity(doubleArrayOf(-1.02, 0.05, 0.0)))
        assertNull(Face.fromGravity(doubleArrayOf(0.7, 0.7, 0.0)))
        assertNull(Face.fromGravity(doubleArrayOf(0.0, 0.0, 0.5)))
    }

    @Test
    fun tiltAnglesAndZero() {
        val s = 30.0 * PI / 180
        CalibrationMath.tiltAngles(doubleArrayOf(0.0, 0.0, 1.0), 0.0, 0.0).let { assertTrue(close(it.first, 0.0, 1e-9) && close(it.second, 0.0, 1e-9)) }
        CalibrationMath.tiltAngles(doubleArrayOf(0.0, sin(s), cos(s)), 0.0, 0.0).let { assertTrue(close(it.first, 30.0, 1e-9)) }
        CalibrationMath.tiltAngles(doubleArrayOf(-sin(s), 0.0, cos(s)), 0.0, 0.0).let { assertTrue(close(it.second, 30.0, 1e-9)) }
        CalibrationMath.tiltAngles(doubleArrayOf(0.0, sin(s), cos(s)), 30.0, 0.0).let { assertTrue(close(it.first, 0.0, 1e-9)) }
        CalibrationMath.tiltAngles(doubleArrayOf(0.0, -0.01, -1.0), -170.0, 0.0).let { assertTrue(it.first in -180.0..180.0) }
    }

    private fun walking(rate: Double, seconds: Double, stepsPerS: Double) = List((rate * seconds).toInt()) { i ->
        doubleArrayOf(0.02, 0.0, 1.0 + 0.3 * sin(2 * PI * stepsPerS * i / rate))
    }

    @Test
    fun stepCountingOnSyntheticWalk() {
        for (rate in listOf(20.0, 50.0)) {
            val steps = CalibrationMath.countSteps(walking(rate, 20.0, 1.8), rate)
            assertTrue("rate $rate: $steps", steps in 34..37)
        }
        assertEquals(0, CalibrationMath.countSteps(List(400) { doubleArrayOf(0.0, 0.0, 1.0) }, 20.0))
    }

    @Test
    fun strideAndSpeed() {
        assertTrue(close(CalibrationMath.strideFromHeight(180), 0.7452, 1e-9))
        assertTrue(close(CalibrationMath.strideFromWalk(40, 30.0, 25.0, null), 0.75, 1e-12))
        assertTrue(close(CalibrationMath.strideFromWalk(50, null, 30.0, 1.25), 0.75, 1e-12))
        assertThrows(IllegalArgumentException::class.java) { CalibrationMath.strideFromWalk(5, 3.0, 3.0, null) }
        assertThrows(IllegalArgumentException::class.java) { CalibrationMath.strideFromWalk(40, 300.0, 25.0, null) }
        assertNull(Calibration().effectiveStride())
        assertEquals("estimated from height", Calibration(heightCm = 170).effectiveStride()!!.second)
        val cal = Calibration(heightCm = 170, strideM = 0.8)
        assertEquals(0.8 to "calibrated", cal.effectiveStride())
        val samples = walking(20.0, 20.0, 2.0).map { doubleArrayOf(it[0], it[1], it[2], 0.0, 0.0, 0.0) }
        val live = CalibrationMath.analyze(samples, 20.0, cal)
        assertFalse(live.still)
        assertTrue("${live.steps}", live.steps in 38..41)
        assertTrue("${live.speedMps}", live.speedMps!! in 1.5..1.65)
    }

    @Test
    fun analysisDetectsStillnessAndFace() {
        val cal = Calibration(mount = "-y+x+z")
        val samples = List(40) { i -> doubleArrayOf(0.0, 1.0 + 0.001 * ((i % 3) - 1), 0.0, 0.1, -0.1, 0.05) }
        val live = CalibrationMath.analyze(samples, 20.0, cal)
        assertTrue(live.still)
        assertEquals(Face.PosX, live.faceUp)
        assertTrue(close(live.rawAccelMean[0], 1.0, 1e-3))
    }

    @Test
    fun validationAndWireEncodingMatchStudio() {
        assertTrue(Calibration().isValid)
        assertFalse(Calibration(accelScale = listOf(1.3, 1.0, 1.0)).isValid)
        assertFalse(Calibration(mount = "+y+x+z").isValid)
        assertFalse(Calibration(rateHz = 7).isValid)
        assertFalse(Calibration(heightCm = 20).isValid)
        val cal = Calibration(
            accelBias = listOf(0.012345, -0.000001, 0.03), gyroBias = listOf(0.12345, -0.456, 0.789), mount = "-Y+x+z", lpfHz = 5.0,
            rateHz = 10, roll0 = -12.5, pitch0 = 3.25, strideM = 0.762, heightCm = 180, speedScale = 1.05,
        )
        // Byte-identical to Studio's Calibration::to_args_json for the same values.
        val args = cal.toArgsJson(true)
        assertEquals(
            "{\"ab\":[0.01235,0.00000,0.03000],\"as\":[1.00000,1.00000,1.00000],\"gb\":[0.1235,-0.4560,0.7890],\"mount\":\"-y+x+z\",\"lpf_hz\":5.00,\"rate_hz\":10,\"roll0\":-12.50,\"pitch0\":3.25,\"stride_m\":0.762,\"height_cm\":180,\"speed_scale\":1.050,\"persist\":true}",
            args,
        )
        val line = CommandLines.build(Int.MAX_VALUE, "cal_set", args, CommandLines.Auth(ByteArray(32) { 7 }, ByteArray(32) { 9 }, ByteArray(16) { 1 }))
        assertTrue(line.length <= CommandLines.MAX_LINE_BYTES)
        val reply = JSONObject("{\"rev\":3,\"ab\":[0.01,0,0],\"as\":[1,1,1],\"gb\":[0,0,0],\"mount\":\"+x+y+z\",\"lpf_hz\":0.00,\"rate_hz\":20,\"roll0\":0.00,\"pitch0\":0.00,\"stride_m\":0.000,\"height_cm\":0,\"speed_scale\":1.000,\"default\":false,\"persisted\":true}")
        val board = BoardCalibration.from(reply)
        assertEquals(3L, board.rev)
        assertTrue(board.persisted && !board.isDefault)
        assertEquals(0.01, board.calibration.accelBias[0], 0.0)
    }

    @Test
    fun profilesRoundTripAndRejectForeignFiles() {
        val profile = CalibrationProfile("Wrist, left", Calibration(heightCm = 175), savedUnix = 1_800_000_000)
        val text = profile.toJson().toString()
        assertEquals(profile.copy(source = "Wearables"), CalibrationProfile.parse(text))
        assertThrows(IllegalArgumentException::class.java) { CalibrationProfile.parse("{\"format\":\"other\",\"version\":1,\"name\":\"x\",\"calibration\":{}}") }
        assertThrows(IllegalArgumentException::class.java) { CalibrationProfile.parse(text.replace("\"height_cm\":175", "\"height_cm\":20")) }
        assertEquals("Wrist_ left", CalibrationProfile.safeFileName(" Wrist, left "))
        // A profile written by ARP-2040 Studio (serde camelCase) imports here.
        val studio = "{\"format\":\"arp2040-calibration\",\"version\":1,\"name\":\"Desk\",\"savedUnix\":1,\"source\":\"ARP-2040 Studio\",\"notes\":\"\",\"calibration\":{\"ab\":[0.01,0.0,0.0],\"as\":[1.0,1.0,1.0],\"gb\":[0.2,0.0,0.0],\"mount\":\"+x+y+z\",\"lpf_hz\":0.0,\"rate_hz\":20,\"roll0\":0.0,\"pitch0\":0.0,\"stride_m\":0.0,\"height_cm\":0,\"speed_scale\":1.0}}"
        assertEquals("ARP-2040 Studio", CalibrationProfile.parse(studio).source)
        val dir = Files.createTempDirectory("cal").toFile()
        val store = CalibrationStore(dir)
        store.save(profile)
        store.import(studio)
        assertEquals(listOf("Desk", "Wrist, left"), store.list().map { it.name })
        store.delete("Desk")
        assertEquals(1, store.list().size)
        store.rememberBoard("abcdef0123", Calibration())
        assertTrue(dir.resolve("board-abcdef0123.json").isFile)
        dir.deleteRecursively()
    }
}
