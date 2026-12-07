package com.luci.wearables.protocol

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import kotlin.math.abs

/**
 * Streaming decoder for `arp2040-jsonl` v1 (arp-2040/docs/docs/protocol-spec.md) and the v1 command channel's `resp`/`event`
 * records (command-protocol.md). It accepts fragmented reads, several records per read and CRLF. Invalid UTF-8, lines over
 * [MAX_LINE_BYTES], malformed JSON, unknown types, wrong units/versions and out-of-range samples are counted and discarded
 * through the next newline; they are never turned into telemetry. Not thread-safe: one reader thread owns an instance.
 */
class JsonlDecoder {
    private val line = ByteArrayOutputStream(256)
    private var discarding = false

    fun append(bytes: ByteArray, length: Int = bytes.size): DecodeBatch {
        require(length in 0..bytes.size)
        val records = ArrayList<DeviceRecord>(8)
        var malformed = 0
        for (index in 0 until length) {
            val byte = bytes[index]
            if (byte == NEWLINE) {
                if (discarding) {
                    malformed++
                    discarding = false
                } else if (line.size() > 0) {
                    val record = decodeLine(line.toByteArray())
                    if (record == null) malformed++ else records.add(record)
                }
                line.reset()
            } else if (!discarding) {
                if (line.size() >= MAX_LINE_BYTES) {
                    line.reset()
                    discarding = true
                } else {
                    line.write(byte.toInt())
                }
            }
        }
        return DecodeBatch(records, malformed)
    }

    /** Drops any partial line, e.g. after a reconnect. */
    fun reset() {
        line.reset()
        discarding = false
    }

    private fun decodeLine(encoded: ByteArray): DeviceRecord? {
        val length = if (encoded.last() == CR) encoded.size - 1 else encoded.size
        if (length == 0) return null
        return try {
            val text = StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(encoded, 0, length))
                .toString()
            decodeRecord(JSONObject(text))
        } catch (_: CharacterCodingException) {
            null
        } catch (_: JSONException) {
            null
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    private fun decodeRecord(record: JSONObject): DeviceRecord = when (record.string("type")) {
        "imu" -> {
            val accel = record.getJSONArray("accel_g").triple(MAX_ACCEL_G)
            val gyro = record.getJSONArray("gyro_dps").triple(MAX_GYRO_DPS)
            DeviceRecord.Imu(
                sequence = record.long("seq").also { require(it in 0..UINT32_MAX) },
                timestampMs = record.long("timestamp_ms").also { require(it in 0..UINT32_MAX) },
                ax = accel[0], ay = accel[1], az = accel[2],
                gx = gyro[0], gy = gyro[1], gz = gyro[2],
            )
        }
        "capabilities" -> {
            require(record.string("protocol") == PROTOCOL_NAME)
            require(record.int("version") == PROTOCOL_VERSION)
            require(record.string("accel_unit") == "g")
            require(record.string("gyro_unit") == "dps")
            val sampleRate = record.int("sample_rate_hz")
            val sensorRate = record.int("sensor_rate_hz")
            require(sampleRate in 0..MAX_RATE_HZ && sensorRate in 0..MAX_RATE_HZ)
            DeviceRecord.Capabilities(
                device = record.string("device").also { require(it.isNotBlank()) },
                imuAvailable = record.bool("imu"),
                sampleRateHz = sampleRate,
                sensorRateHz = sensorRate,
                audioAvailable = record.bool("audio"),
                initError = if (record.isNull("init_error")) null else record.int("init_error"),
                commandsVersion = if (record.has("commands")) record.int("commands").also { require(it >= 1) } else null,
                calRev = if (record.has("cal_rev")) record.long("cal_rev").also { require(it in 0..UINT32_MAX) } else null,
                calibrated = if (record.has("calibrated")) record.bool("calibrated") else null,
            )
        }
        "error" -> DeviceRecord.DeviceError(
            operation = record.string("operation").also { require(it.isNotBlank()) },
            code = record.int("code"),
        )
        "resp" -> {
            val ok = record.bool("ok")
            DeviceRecord.Response(
                id = record.long("id").also { require(it in 0..Int.MAX_VALUE.toLong()) },
                op = record.string("op"),
                ok = ok,
                result = if (ok) record.optJSONObject("result") ?: JSONObject() else null,
                error = if (ok) null else record.string("error"),
                code = if (ok) null else record.int("code"),
            )
        }
        "event" -> DeviceRecord.Event(record.string("event").also { require(it.isNotBlank()) })
        else -> throw JSONException("Unsupported record type")
    }

    private fun JSONObject.string(name: String): String =
        (get(name) as? String) ?: throw JSONException("$name must be a string")

    private fun JSONObject.bool(name: String): Boolean =
        (get(name) as? Boolean) ?: throw JSONException("$name must be a boolean")

    private fun JSONObject.long(name: String): Long {
        val value = get(name)
        if (value !is Int && value !is Long) throw JSONException("$name must be an integer")
        return (value as Number).toLong()
    }

    private fun JSONObject.int(name: String): Int {
        val value = long(name)
        if (value !in Int.MIN_VALUE..Int.MAX_VALUE) throw JSONException("$name is out of range")
        return value.toInt()
    }

    private fun JSONArray.triple(limit: Double): FloatArray {
        require(length() == 3)
        return FloatArray(3) { index ->
            val value = get(index) as? Number ?: throw JSONException("axis must be numeric")
            val number = value.toDouble()
            require(number.isFinite() && abs(number) <= limit)
            number.toFloat()
        }
    }

    companion object {
        const val MAX_LINE_BYTES = 1024
        const val PROTOCOL_NAME = "arp2040-jsonl"
        const val PROTOCOL_VERSION = 1
        private const val MAX_RATE_HZ = 1000
        private const val MAX_ACCEL_G = 4.0
        private const val MAX_GYRO_DPS = 2000.0
        private const val UINT32_MAX = 0xFFFF_FFFFL
        private const val NEWLINE = '\n'.code.toByte()
        private const val CR = '\r'.code.toByte()
    }
}
