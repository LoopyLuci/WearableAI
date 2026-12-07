package com.luci.wearables.router

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import com.luci.wearables.security.KeyValueStore
import com.luci.wearables.security.PackageVerifier
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject

/**
 * MobileAgents' Agent Gateway, `ma-gateway/1` (MobileAgents ADR-014; docs/proposals/mobileagents-agent-gateway.md). It is a
 * generic, owner-approved entry point: any app binds [ACTION_BIND], says HELLO, and may SUBMIT a text prompt once the owner has
 * allowed it on MobileAgents' [ACTION_REQUEST_ACCESS] screen. The only capability is "ask" (text in, text out, no tools).
 * MobileAgents builds without the gateway report [Availability.NoApi] and the registry falls back.
 */
object MobileAgentsGatewayContract {
    const val PACKAGE = "com.mobileagents"
    const val ACTION_BIND = "com.mobileagents.action.BIND_AGENT_GATEWAY"
    const val ACTION_REQUEST_ACCESS = "com.mobileagents.action.REQUEST_GATEWAY_ACCESS"
    const val CAPABILITY_ASK = "ask"
    const val PROTOCOL = "ma-gateway/1"

    /** Messenger `what` codes. Every message carries one JSON string under [KEY_JSON]. */
    const val MSG_HELLO = 1
    const val MSG_SUBMIT = 2
    const val MSG_REPLY = 100
    const val KEY_JSON = "json"

    fun hello(clientPackage: String) = JSONObject()
        .put("protocol", PROTOCOL)
        .put("client", clientPackage)
        .toString()

    /** Only the generic fields: MobileAgents knows nothing about wearables, so the summary travels inside the prompt. */
    fun submit(clientPackage: String, request: RouterRequest) = JSONObject()
        .put("protocol", PROTOCOL)
        .put("client", clientPackage)
        .put("kind", CAPABILITY_ASK)
        .put("prompt", Prompts.user(request))
        .put("system", Prompts.SYSTEM)
        .toString()

    /** Error codes worth retrying on the next router or later; the rest are final for this request. */
    val RETRYABLE = setOf("busy", "rate_limited", "timeout", "failed")
}

/** Binder seam: resolve and exchange one JSON message with the gateway. */
interface GatewayConnector {
    fun resolves(): Boolean
    suspend fun exchange(what: Int, json: String, timeoutMs: Long): String?
}

class AndroidGatewayConnector(private val context: Context) : GatewayConnector {
    private fun intent() = Intent(MobileAgentsGatewayContract.ACTION_BIND).setPackage(MobileAgentsGatewayContract.PACKAGE)

    override fun resolves(): Boolean = context.packageManager.resolveService(intent(), 0) != null

    override suspend fun exchange(what: Int, json: String, timeoutMs: Long): String? {
        val reply = CompletableDeferred<String?>()
        val handler = Handler(Looper.getMainLooper()) { message ->
            if (message.what == MobileAgentsGatewayContract.MSG_REPLY) {
                reply.complete(message.data?.getString(MobileAgentsGatewayContract.KEY_JSON))
            }
            true
        }
        val replyTo = Messenger(handler)
        val connection = object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
                val message = Message.obtain(null, what).apply {
                    data = Bundle().apply { putString(MobileAgentsGatewayContract.KEY_JSON, json) }
                    this.replyTo = replyTo
                }
                runCatching { Messenger(service).send(message) }.onFailure { reply.complete(null) }
            }

            override fun onServiceDisconnected(name: ComponentName?) {
                reply.complete(null)
            }

            override fun onNullBinding(name: ComponentName?) {
                reply.complete(null)
            }
        }
        val bound = withContext(Dispatchers.Main) { context.bindService(intent(), connection, Context.BIND_AUTO_CREATE) }
        if (!bound) return null
        return try {
            withTimeoutOrNull(timeoutMs) { reply.await() }
        } finally {
            withContext(Dispatchers.Main) { runCatching { context.unbindService(connection) } }
        }
    }
}

class MobileAgentsRouter(
    private val verifier: PackageVerifier?,
    private val connector: GatewayConnector,
    private val store: KeyValueStore,
    private val clientPackage: String,
    private val clock: () -> Long = System::currentTimeMillis,
    private val installed: (String) -> Boolean = { verifier?.isInstalled(it) == true },
    private val signers: (String) -> Set<String> = { verifier?.signerDigests(it).orEmpty() },
) : WearableRouter {
    override val id = RouterId.MobileAgents

    override suspend fun probe(): RouterStatus = withContext(Dispatchers.IO) {
        val pkg = MobileAgentsGatewayContract.PACKAGE
        if (!installed(pkg)) return@withContext RouterStatus(id, Availability.NotInstalled, "MobileAgents isn't installed.")
        if (!connector.resolves()) {
            return@withContext RouterStatus(
                id,
                Availability.NoApi,
                "This MobileAgents version has no Agent Gateway (ma-gateway/1). Update MobileAgents to use it here.",
            )
        }
        val current = signers(pkg)
        val pin = store.get(PIN)
        if (pin != null && pin !in current) {
            return@withContext RouterStatus(id, Availability.SignerMismatch, "MobileAgents is signed by a different key than before.")
        }
        val reply = connector.exchange(MobileAgentsGatewayContract.MSG_HELLO, MobileAgentsGatewayContract.hello(clientPackage), HELLO_TIMEOUT_MS)
            ?: return@withContext RouterStatus(id, Availability.Unreachable, "MobileAgents didn't answer.")
        val root = runCatching { JSONObject(reply) }.getOrNull()
            ?: return@withContext RouterStatus(id, Availability.Unreachable, "MobileAgents sent an unreadable reply.")
        if (root.optString("protocol") != MobileAgentsGatewayContract.PROTOCOL) {
            return@withContext RouterStatus(id, Availability.NoApi, "MobileAgents speaks ${root.optString("protocol", "another protocol")}.")
        }
        when (root.optString("status")) {
            "allowed" -> Unit
            "pending" -> return@withContext RouterStatus(id, Availability.NeedsPairing, "Allow Wearables in MobileAgents to use it.")
            else -> return@withContext RouterStatus(id, Availability.NeedsPairing, "MobileAgents hasn't allowed Wearables. Ask again to change that.")
        }
        if (pin == null) current.firstOrNull()?.let { store.put(PIN, it) }
        val caps = buildSet {
            val offered = root.optJSONArray("capabilities")
            for (i in 0 until (offered?.length() ?: 0)) {
                // "ask": MobileAgents answers with the owner's selected model, as text and without tools. It serves both a
                // plain question and "Hand to an agent".
                if (offered!!.optString(i) == MobileAgentsGatewayContract.CAPABILITY_ASK) {
                    add(RouterCapability.Insight)
                    add(RouterCapability.AgentTask)
                }
            }
        }
        RouterStatus(id, Availability.Ready, "Connected to MobileAgents.", caps, root.optString("version").ifEmpty { null })
    }

    override suspend fun handle(request: RouterRequest): RouterResult {
        val started = clock()
        val reply = connector.exchange(MobileAgentsGatewayContract.MSG_SUBMIT, MobileAgentsGatewayContract.submit(clientPackage, request), SUBMIT_TIMEOUT_MS)
            ?: return RouterResult.Failure(id, "MobileAgents didn't answer in time.", true)
        val root = runCatching { JSONObject(reply) }.getOrNull()
            ?: return RouterResult.Failure(id, "MobileAgents sent an unreadable reply.", false)
        if (!root.optBoolean("ok")) {
            val message = root.optString("message").ifEmpty { "MobileAgents declined the request." }
            return RouterResult.Failure(id, message, root.optString("code") in MobileAgentsGatewayContract.RETRYABLE)
        }
        val text = root.optString("text").trim()
        return if (text.isEmpty()) {
            RouterResult.Failure(id, "MobileAgents returned no text.", true)
        } else {
            RouterResult.Answer(id, text, root.optString("model").ifEmpty { null }, clock() - started)
        }
    }

    private companion object {
        const val PIN = "ma.signer"
        // Covers a cold start of MobileAgents (several seconds on a Fire tablet).
        const val HELLO_TIMEOUT_MS = 10_000L
        const val SUBMIT_TIMEOUT_MS = 120_000L
    }
}
