package com.luci.wearables.router

import com.luci.wearables.data.MotionState

/** Always available, no model: explains the summary with fixed rules. It is the last fallback, so nothing is ever lost. */
class OnDeviceRouter(private val clock: () -> Long = System::currentTimeMillis) : WearableRouter {
    override val id = RouterId.OnDevice

    override suspend fun probe() = RouterStatus(
        id = id,
        availability = Availability.Ready,
        detail = "Built-in rules. Works offline with no other app.",
        capabilities = setOf(RouterCapability.Insight),
        version = "rules/1",
    )

    override suspend fun handle(request: RouterRequest): RouterResult {
        val started = clock()
        val summary = request.summary
        val text = if (summary.samples < 2) {
            "Not enough sensor data yet. Connect the board and wait a few seconds."
        } else {
            val activity = when (summary.state) {
                MotionState.Still -> "The wearable is still"
                MotionState.Moving -> "The wearable is moving gently"
                MotionState.Active -> "The wearable is moving vigorously"
                MotionState.Unknown -> "Motion is unclear"
            }
            val shocks = if (summary.shocks > 0) " There were ${summary.shocks} sharp impacts over ${summary.windowMs / 1000.0} s." else ""
            "$activity and ${summary.orientation.label.lowercase()}.$shocks ${summary.describe()}"
        }
        return RouterResult.Answer(id, text.trim(), model = null, latencyMs = clock() - started)
    }
}
