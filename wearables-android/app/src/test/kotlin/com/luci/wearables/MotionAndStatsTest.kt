package com.luci.wearables

import com.luci.wearables.data.CsvExport
import com.luci.wearables.data.MotionFeatures
import com.luci.wearables.data.MotionState
import com.luci.wearables.data.Orientation
import com.luci.wearables.data.SampleRing
import com.luci.wearables.data.StreamStats
import com.luci.wearables.protocol.DeviceRecord
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MotionAndStatsTest {
    private fun sample(seq: Long, az: Float = 1f, ax: Float = 0f, gx: Float = 0f) =
        DeviceRecord.Imu(seq, seq * 50, ax, 0f, az, gx, 0f, 0f)

    @Test fun stillFaceUp() {
        val summary = MotionFeatures.summarize((0L until 40).map { sample(it) })
        assertEquals(MotionState.Still, summary.state)
        assertEquals(Orientation.FaceUp, summary.orientation)
        assertEquals(0, summary.shocks)
        assertEquals(1950L, summary.windowMs)
        JSONObject(summary.toJson()) // valid JSON
    }

    @Test fun faceDownAndShocksAreCounted() {
        val samples = (0L until 40).map { i -> if (i == 10L || i == 11L || i == 30L) sample(i, az = -3.5f) else sample(i, az = -1f) }
        val summary = MotionFeatures.summarize(samples)
        assertEquals(Orientation.FaceDown, summary.orientation)
        assertEquals(2, summary.shocks)
        assertTrue(summary.state != MotionState.Still)
    }

    @Test fun vigorousMotionIsActive() {
        val samples = (0L until 40).map { i -> sample(i, az = if (i % 2 == 0L) 1.8f else 0.2f, gx = 300f) }
        assertEquals(MotionState.Active, MotionFeatures.summarize(samples).state)
    }

    @Test fun ringKeepsNewestInOrder() {
        val ring = SampleRing(16)
        (0L until 40).forEach { ring.add(sample(it)) }
        val all = ring.snapshot()
        assertEquals(16, all.size)
        assertEquals(24L, all.first().sequence)
        assertEquals(39L, all.last().sequence)
        assertEquals(listOf(37L, 38L, 39L), ring.snapshot(3).map { it.sequence })
        ring.resize(32)
        assertEquals(16, ring.snapshot().size)
        ring.add(sample(40))
        assertEquals(40L, ring.snapshot().last().sequence)
    }

    @Test fun statsCountGapsAcrossWrap() {
        val stats = StreamStats()
        stats.onSample(0xFFFF_FFFEL, 0)
        stats.onSample(0xFFFF_FFFFL, 50)
        stats.onSample(0, 100)
        assertEquals(0L, stats.gaps)
        stats.onSample(3, 150)
        assertEquals(1L, stats.gaps)
        assertEquals(2L, stats.missedSamples)
        assertEquals(20.0, stats.rateHz(), 0.01)
    }

    @Test fun csvHasHeaderAndRows() {
        val out = StringBuilder()
        CsvExport.write(listOf(sample(1), sample(2)), out)
        val lines = out.split("\r\n").filter { it.isNotEmpty() }
        assertEquals(CsvExport.HEADER, lines[0])
        assertEquals(3, lines.size)
        assertEquals(8, lines[1].split(',').size)
    }
}
