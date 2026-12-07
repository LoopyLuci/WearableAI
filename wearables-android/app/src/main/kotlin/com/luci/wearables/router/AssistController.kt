package com.luci.wearables.router

import com.luci.wearables.data.CsvExport
import com.luci.wearables.data.MotionSummary
import com.luci.wearables.service.WearableSession
import com.luci.wearables.settings.WearableSettings
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class AssistEntry(val question: String, val trigger: String, val answer: RoutedAnswer?)

/** The Assist screen's state: router statuses, the conversation log, and the optional shock auto-forward. */
class AssistController(
    private val registry: RouterRegistry,
    private val session: WearableSession,
    private val settings: WearableSettings,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val _log = MutableStateFlow<List<AssistEntry>>(emptyList())
    val log: StateFlow<List<AssistEntry>> = _log.asStateFlow()
    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy.asStateFlow()
    val statuses = registry.statuses
    private var lastAutoForward = 0L

    init {
        session.onShock = { summary ->
            val now = System.currentTimeMillis()
            if (settings.value.autoForwardShocks && now - lastAutoForward > AUTO_FORWARD_INTERVAL_MS) {
                lastAutoForward = now
                ask("A sharp impact was detected. Is the wearer OK, and what likely happened?", RouterCapability.AgentTask, "shock", summary)
            }
        }
    }

    fun refresh() = scope.launch { registry.refresh() }

    fun ask(
        question: String,
        capability: RouterCapability = RouterCapability.Insight,
        trigger: String = "manual",
        summary: MotionSummary = session.telemetry.value.summary,
    ) = scope.launch {
        val caps = session.capabilities.value
        val info = session.commands.value.info
        val raw = if (settings.value.shareRawSamples) {
            StringBuilder().also { CsvExport.write(session.recentSamples().takeLast(RAW_SAMPLES), it) }.toString()
        } else {
            null
        }
        val request = RouterRequest(capability, question, summary, caps?.device, info?.firmware, raw, trigger)
        val entry = AssistEntry(question, trigger, null)
        _log.update { listOf(entry) + it }
        _busy.value = true
        val answer = try {
            registry.route(request)
        } finally {
            _busy.value = false
        }
        _log.update { list -> list.map { if (it === entry) it.copy(answer = answer) else it }.take(MAX_LOG) }
    }

    fun clear() {
        _log.value = emptyList()
    }

    private companion object {
        const val AUTO_FORWARD_INTERVAL_MS = 30_000L
        const val RAW_SAMPLES = 100
        const val MAX_LOG = 30
    }
}
