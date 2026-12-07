package com.luci.wearables

import com.luci.wearables.protocol.DeviceRecord
import com.luci.wearables.protocol.JsonlDecoder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class JsonlDecoderTest {
    private val caps = "{\"type\":\"capabilities\",\"protocol\":\"arp2040-jsonl\",\"version\":1,\"device\":\"nano-rp2040-connect\",\"imu\":true," +
        "\"sample_rate_hz\":20,\"sensor_rate_hz\":104,\"accel_unit\":\"g\",\"gyro_unit\":\"dps\",\"audio\":false,\"init_error\":null,\"commands\":1}"
    private val imu = "{\"type\":\"imu\",\"seq\":41,\"timestamp_ms\":1200,\"accel_g\":[0.01,-0.02,1.0],\"gyro_dps\":[0.5,-1.5,2]}"

    private fun decode(text: String, decoder: JsonlDecoder = JsonlDecoder()) = text.toByteArray().let { decoder.append(it, it.size) }

    @Test fun decodesCapabilitiesWithCommands() {
        val record = decode("$caps\n").records.single() as DeviceRecord.Capabilities
        assertEquals(1, record.commandsVersion)
        assertEquals(20, record.sampleRateHz)
        assertNull(record.initError)
        assertNull(record.calRev)
    }

    @Test fun decodesCalibrationRevision() {
        val record = decode(caps.replace(",\"commands\":1", ",\"commands\":1,\"cal_rev\":4,\"calibrated\":true") + "\n").records.single() as DeviceRecord.Capabilities
        assertEquals(4L, record.calRev)
        assertEquals(true, record.calibrated)
    }

    @Test fun telemetryOnlyFirmwareHasNoCommands() {
        val record = decode(caps.replace(",\"commands\":1", "") + "\n").records.single() as DeviceRecord.Capabilities
        assertNull(record.commandsVersion)
    }

    @Test fun handlesFragmentsCrlfAndSeveralRecords() {
        val decoder = JsonlDecoder()
        val all = "$imu\r\n$imu\n"
        val first = decode(all.substring(0, 30), decoder)
        val rest = decode(all.substring(30), decoder)
        assertEquals(0, first.records.size)
        assertEquals(2, rest.records.size)
        val sample = rest.records[0] as DeviceRecord.Imu
        assertEquals(41L, sample.sequence)
        assertEquals(1.0f, sample.az)
    }

    @Test fun decodesResponsesAndEvents() {
        val batch = decode(
            "{\"type\":\"resp\",\"id\":7,\"op\":\"status\",\"ok\":true,\"result\":{\"rate_hz\":20}}\n" +
                "{\"type\":\"resp\",\"id\":8,\"op\":\"set_stream\",\"ok\":false,\"error\":\"not_paired\",\"code\":-1}\n" +
                "{\"type\":\"event\",\"event\":\"pair_confirmed\"}\n",
        )
        val ok = batch.records[0] as DeviceRecord.Response
        assertTrue(ok.ok)
        assertEquals(20, ok.result!!.getInt("rate_hz"))
        val failed = batch.records[1] as DeviceRecord.Response
        assertEquals("not_paired", failed.error)
        assertEquals(-1, failed.code)
        assertEquals("pair_confirmed", (batch.records[2] as DeviceRecord.Event).name)
    }

    @Test fun rejectsInvalidRecordsAndRecovers() {
        val bad = listOf(
            "{not json}",
            imu.replace("1.0]", "9.0]"), // out of range
            imu.replace("\"seq\":41", "\"seq\":-1"),
            caps.replace("\"version\":1", "\"version\":2"),
            caps.replace("\"g\"", "\"mg\""),
            "{\"type\":\"mystery\"}",
            "{\"type\":\"imu\",\"seq\":1,\"timestamp_ms\":1,\"accel_g\":[1,2],\"gyro_dps\":[0,0,0]}",
        )
        val batch = decode(bad.joinToString("\n") + "\n$imu\n")
        assertEquals(bad.size, batch.malformed)
        assertEquals(1, batch.records.size)
    }

    @Test fun oversizedLinesAreDiscarded() {
        val decoder = JsonlDecoder()
        val huge = "x".repeat(JsonlDecoder.MAX_LINE_BYTES + 10)
        val batch = decode("$huge\n$imu\n", decoder)
        assertEquals(1, batch.malformed)
        assertEquals(1, batch.records.size)
    }

    @Test fun invalidUtf8IsRejected() {
        val bytes = byteArrayOf(0xC3.toByte(), 0x28, '\n'.code.toByte())
        assertEquals(1, JsonlDecoder().append(bytes, bytes.size).malformed)
    }
}
