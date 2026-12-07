package com.luci.wearables.router

import com.luci.wearables.data.MotionSummary

enum class RouterId(val label: String) {
    ModelMistress("ModelMistress"),
    MobileAgents("MobileAgents"),
    OnDevice("On this tablet"),
}

/** What a router can do for the wearable. Negotiated from each app's own capability report. */
enum class RouterCapability {
    /** Turn a sensor summary and a question into text (a model). */
    Insight,

    /** Hand an event to an agent that may plan and act (with that app's own owner approvals). */
    AgentTask,
}

enum class Availability {
    /** The app isn't installed. */
    NotInstalled,

    /** Installed, but it has no inter-app API this version can use. */
    NoApi,

    /** Installed under a different signing certificate than the one the owner paired with. Blocked. */
    SignerMismatch,

    /** Installed with an API, but the owner hasn't allowed this app yet. */
    NeedsPairing,

    /** Paired, but its service isn't answering (e.g. the router's server is stopped). */
    Unreachable,

    Ready,
}

data class RouterStatus(
    val id: RouterId,
    val availability: Availability,
    val detail: String,
    val capabilities: Set<RouterCapability> = emptySet(),
    val version: String? = null,
) {
    val ready: Boolean get() = availability == Availability.Ready
}

/** What the wearable sends. Raw samples are never included unless the owner turns on "Share raw samples". */
data class RouterRequest(
    val capability: RouterCapability,
    val question: String,
    val summary: MotionSummary,
    val device: String?,
    val firmware: String?,
    val rawSamplesCsv: String? = null,
    val trigger: String = "manual",
)

sealed interface RouterResult {
    val router: RouterId

    data class Answer(override val router: RouterId, val text: String, val model: String?, val latencyMs: Long) : RouterResult
    data class Failure(override val router: RouterId, val message: String, val retryable: Boolean) : RouterResult
}

/** A pluggable backend the Wearables app can route sensor data and events through. */
interface WearableRouter {
    val id: RouterId

    /** Cheap: package lookups and at most one loopback/binder round trip with a short timeout. */
    suspend fun probe(): RouterStatus

    suspend fun handle(request: RouterRequest): RouterResult
}

object Prompts {
    const val SYSTEM = "You are the assistant for a small wrist-worn sensor (an Arduino Nano RP2040 Connect with a 6-axis IMU). " +
        "You receive a short summary of its recent motion as JSON. Answer briefly and plainly in two or three sentences. " +
        "Don't invent readings that aren't in the summary."

    fun user(request: RouterRequest): String = buildString {
        append(request.question.trim().ifEmpty { "What is the wearer doing right now?" })
        append("\n\nSensor summary (JSON): ").append(request.summary.toJson())
        request.device?.let { append("\nDevice: ").append(it) }
        request.firmware?.let { append(", firmware ").append(it) }
        request.rawSamplesCsv?.let { append("\n\nRecent samples (CSV):\n").append(it.take(6_000)) }
    }
}
