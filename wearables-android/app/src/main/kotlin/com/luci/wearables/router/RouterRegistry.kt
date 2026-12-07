package com.luci.wearables.router

import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** One routed request: who answered, and every router that was tried first and why it was skipped. */
data class RoutedAnswer(
    val result: RouterResult,
    val attempts: List<Pair<RouterId, String>>,
    val atMs: Long,
)

/**
 * Picks a router per request. Order comes from the owner's priority list; disabled routers are skipped; a router is only
 * tried when it is [Availability.Ready] and offers the requested capability. Failures fall through to the next router, and
 * the built-in [OnDeviceRouter] always answers last, so a missing or stopped app never loses the request.
 */
class RouterRegistry(
    private val routers: List<WearableRouter>,
    private val order: () -> List<RouterId>,
    private val enabled: (RouterId) -> Boolean,
    private val clock: () -> Long = System::currentTimeMillis,
) {
    private val _statuses = MutableStateFlow<Map<RouterId, RouterStatus>>(emptyMap())
    val statuses: StateFlow<Map<RouterId, RouterStatus>> = _statuses.asStateFlow()

    fun router(id: RouterId): WearableRouter? = routers.firstOrNull { it.id == id }

    suspend fun refresh(): Map<RouterId, RouterStatus> = coroutineScope {
        val result = routers.map { router -> async { router.id to runCatching { router.probe() }.getOrElse { error ->
            RouterStatus(router.id, Availability.Unreachable, error.message ?: "Probe failed.")
        } } }.awaitAll().toMap()
        _statuses.value = result
        result
    }

    fun ordered(): List<WearableRouter> {
        val priority = order()
        val sorted = routers.sortedBy { router ->
            if (router.id == RouterId.OnDevice) Int.MAX_VALUE else priority.indexOf(router.id).let { if (it < 0) Int.MAX_VALUE - 1 else it }
        }
        return sorted
    }

    suspend fun route(request: RouterRequest): RoutedAnswer {
        val statuses = refresh()
        val attempts = mutableListOf<Pair<RouterId, String>>()
        for (router in ordered()) {
            if (router.id != RouterId.OnDevice && !enabled(router.id)) {
                attempts += router.id to "turned off in Settings"
                continue
            }
            val status = statuses[router.id]
            if (status == null || !status.ready) {
                attempts += router.id to (status?.detail ?: "not available")
                continue
            }
            val capable = request.capability in status.capabilities ||
                (request.capability == RouterCapability.AgentTask && RouterCapability.Insight in status.capabilities)
            if (!capable) {
                attempts += router.id to "doesn't offer ${request.capability.name}"
                continue
            }
            when (val result = runCatching { router.handle(request) }.getOrElse { RouterResult.Failure(router.id, it.message ?: "failed", true) }) {
                is RouterResult.Answer -> return RoutedAnswer(result, attempts, clock())
                is RouterResult.Failure -> attempts += router.id to result.message
            }
        }
        return RoutedAnswer(RouterResult.Failure(RouterId.OnDevice, "No router could answer.", true), attempts, clock())
    }
}
