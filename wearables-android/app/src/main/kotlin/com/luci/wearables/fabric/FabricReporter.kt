package com.luci.wearables.fabric

import com.luci.wearables.data.MotionSummary
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.util.Locale

/** What a report is built from: the latest motion window of a connected board. Raw samples never leave the phone. */
class ReportInput(val summary: MotionSummary, val rateHz: Double, val board: String?)

sealed interface ReportOutcome {
    data class Sent(val entities: Int) : ReportOutcome
    data object Disabled : ReportOutcome
    data object NotLinked : ReportOutcome
    data object NoBoard : ReportOutcome
    data class Failed(val message: String) : ReportOutcome
}

/**
 * While the link is on and a board is connected, posts summarised motion entities to the paired node every 5 s with op
 * `wearable.report` {device, entities:[{key, state, attrs}]}. Off by default; it sends nothing if the toggle is off, no
 * node is paired or no board is streaming, and it never invents values.
 */
class FabricReporter(
    private val store: FabricStore,
    private val enabled: () -> Boolean,
    private val input: () -> ReportInput?,
    private val transport: FabricTransport = HttpsFabricTransport(),
    private val intervalMs: Long = INTERVAL_MS,
) {
    private val _status = MutableStateFlow("Off")
    val status: StateFlow<String> = _status.asStateFlow()
    private var job: Job? = null

    fun start(scope: CoroutineScope) {
        job?.cancel()
        job = scope.launch(Dispatchers.IO) {
            while (isActive) {
                val outcome = reportOnce()
                _status.value = describe(outcome)
                delay(intervalMs)
            }
        }
    }

    fun stop() {
        job?.cancel()
        job = null
    }

    suspend fun reportOnce(): ReportOutcome = withContext(Dispatchers.IO) {
        if (!enabled()) return@withContext ReportOutcome.Disabled
        val link = store.link() ?: return@withContext ReportOutcome.NotLinked
        val current = input()?.takeIf { it.summary.samples >= 2 } ?: return@withContext ReportOutcome.NoBoard
        val entities = entitiesFor(current)
        val body = JSONObject().put("device", store.deviceId()).put("entities", entities).toString()
        var last: Exception? = null
        for (endpoint in link.allEndpoints) {
            val pin = if (endpoint in link.endpoints) link.pin else null
            try {
                interpretFabricReply(transport.post(endpoint, pin, "/api/v1/wearable.report", link.token, body))
                return@withContext ReportOutcome.Sent(entities.length())
            } catch (e: FabricException) {
                // The node answered, so another address will not help (unknown op, revoked token, read-only role).
                return@withContext ReportOutcome.Failed(e.message ?: "The node refused the report.")
            } catch (e: IOException) {
                last = e
            }
        }
        ReportOutcome.Failed("Could not reach the node. ${last?.message.orEmpty()}".trim())
    }

    companion object {
        const val INTERVAL_MS = 5_000L

        fun describe(outcome: ReportOutcome): String = when (outcome) {
            is ReportOutcome.Sent -> "Sent ${outcome.entities} entities"
            ReportOutcome.Disabled -> "Off"
            ReportOutcome.NotLinked -> "Not paired with a node"
            ReportOutcome.NoBoard -> "Waiting for a streaming board"
            is ReportOutcome.Failed -> "Failed: ${outcome.message}"
        }

        /** The summarised entities of one window: states are text as in a home's entity registry, numbers carry a unit. */
        fun entitiesFor(input: ReportInput): JSONArray {
            val s = input.summary
            fun entity(key: String, state: String, attrs: JSONObject = JSONObject()) =
                JSONObject().put("key", key).put("state", state).put("attrs", attrs)
            fun num(v: Double, digits: Int = 3) = String.format(Locale.ROOT, "%.${digits}f", v)
            val common = JSONObject().put("window_ms", s.windowMs).put("samples", s.samples)
            input.board?.let { common.put("board", it) }
            return JSONArray()
                .put(entity("motion", s.state.name.lowercase(), JSONObject(common.toString())))
                .put(entity("orientation", s.orientation.name.lowercase()))
                .put(entity("accel_mean", num(s.meanAccelG), JSONObject().put("unit", "g").put("std", num(s.accelStdG)).put("peak", num(s.peakAccelG))))
                .put(entity("gyro_mean", num(s.meanGyroDps, 1), JSONObject().put("unit", "°/s").put("peak", num(s.peakGyroDps, 1))))
                .put(entity("shocks", s.shocks.toString(), JSONObject().put("window_ms", s.windowMs)))
                .put(entity("stream_rate", num(input.rateHz, 1), JSONObject().put("unit", "Hz")))
        }
    }
}
