package com.luci.wearables.router

import com.luci.wearables.security.KeyValueStore
import com.luci.wearables.security.PackageVerifier
import com.luci.wearables.security.SecretBox
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/**
 * The ModelMistress Router's existing contract (X:\Projects\ModelMistress\android\router, PairActivity.kt; read-only here).
 * Pairing is an explicit owner-approved activity result; after that the router is a loopback HTTP server with a bearer key.
 */
object ModelMistressContract {
    const val ROUTER_PACKAGE = "com.modelmistress.router"
    const val APP_PACKAGE = "com.modelmistress.app"
    const val ACTION_PAIR = "com.modelmistress.router.action.PAIR"
    const val EXTRA_BASE_URL = "com.modelmistress.router.extra.BASE_URL"
    const val EXTRA_API_KEY = "com.modelmistress.router.extra.API_KEY"
    const val API_VERSION_PREFIX = "mm/1"

    private val ORIGIN = Regex("http://(127\\.0\\.0\\.1|localhost):([0-9]{1,5})")
    private val KEY = Regex("[A-Za-z0-9_-]{16,256}")

    /** Accepts only a loopback origin with a port and a key of the router's shape, as MobileAgents' client also requires. */
    fun validPairing(origin: String?, apiKey: String?): Pair<String, String>? {
        val o = origin?.trim() ?: return null
        val k = apiKey?.trim() ?: return null
        val match = ORIGIN.matchEntire(o) ?: return null
        if (match.groupValues[2].toInt() !in 1..65535) return null
        if (!KEY.matches(k)) return null
        return o to k
    }
}

/** Minimal loopback HTTP seam so the router logic is unit-testable. */
interface LoopbackHttp {
    data class Response(val code: Int, val body: String)

    fun request(method: String, url: String, bearer: String?, jsonBody: String?, timeoutMs: Int): Response

    object Default : LoopbackHttp {
        override fun request(method: String, url: String, bearer: String?, jsonBody: String?, timeoutMs: Int): Response {
            val connection = URL(url).openConnection() as HttpURLConnection
            try {
                connection.requestMethod = method
                connection.connectTimeout = timeoutMs.coerceAtMost(3_000)
                connection.readTimeout = timeoutMs
                connection.instanceFollowRedirects = false
                connection.useCaches = false
                bearer?.let { connection.setRequestProperty("Authorization", "Bearer $it") }
                connection.setRequestProperty("Accept", "application/json")
                if (jsonBody != null) {
                    connection.doOutput = true
                    connection.setRequestProperty("Content-Type", "application/json")
                    connection.outputStream.use { it.write(jsonBody.toByteArray(Charsets.UTF_8)) }
                }
                val code = connection.responseCode
                val stream = if (code in 200..299) connection.inputStream else connection.errorStream
                val body = stream?.use { it.readBytes().take(MAX_BODY).toByteArray().toString(Charsets.UTF_8) }.orEmpty()
                return Response(code, body)
            } finally {
                connection.disconnect()
            }
        }

        private const val MAX_BODY = 256 * 1024
    }
}

class ModelMistressRouter(
    private val verifier: PackageVerifier?,
    private val store: KeyValueStore,
    private val box: SecretBox,
    private val http: LoopbackHttp = LoopbackHttp.Default,
    private val clock: () -> Long = System::currentTimeMillis,
    private val installed: (String) -> Boolean = { verifier?.isInstalled(it) == true },
    private val signerOk: (String, String?) -> Boolean = { pkg, pin -> verifier?.matchesPin(pkg, pin) == true },
) : WearableRouter {
    override val id = RouterId.ModelMistress

    data class Pairing(val origin: String, val apiKey: String, val signerPin: String?)

    fun pairing(): Pairing? {
        val origin = store.get(ORIGIN) ?: return null
        val key = store.get(KEY)?.let { runCatching { String(box.open(it), Charsets.UTF_8) }.getOrNull() } ?: return null
        return Pairing(origin, key, store.get(PIN))
    }

    /** Called with the router's activity result. Returns false (and stores nothing) for an invalid or non-loopback reply. */
    fun savePairing(origin: String?, apiKey: String?): Boolean {
        val valid = ModelMistressContract.validPairing(origin, apiKey) ?: return false
        val pin = verifier?.signerDigests(ModelMistressContract.ROUTER_PACKAGE)?.firstOrNull()
        store.put(ORIGIN, valid.first)
        store.put(KEY, box.seal(valid.second.toByteArray(Charsets.UTF_8)))
        store.put(PIN, pin)
        return true
    }

    fun forget() {
        listOf(ORIGIN, KEY, PIN).forEach { store.put(it, null) }
    }

    override suspend fun probe(): RouterStatus = withContext(Dispatchers.IO) {
        if (!installed(ModelMistressContract.ROUTER_PACKAGE)) {
            val hint = if (installed(ModelMistressContract.APP_PACKAGE)) {
                "The ModelMistress app is installed, but pairing needs the ModelMistress Router app."
            } else {
                "Install the ModelMistress Router app to use the models on this tablet."
            }
            return@withContext RouterStatus(id, Availability.NotInstalled, hint)
        }
        val pairing = pairing()
            ?: return@withContext RouterStatus(id, Availability.NeedsPairing, "Allow Wearables in the router's pairing screen.")
        if (pairing.signerPin != null && !signerOk(ModelMistressContract.ROUTER_PACKAGE, pairing.signerPin)) {
            return@withContext RouterStatus(
                id,
                Availability.SignerMismatch,
                "The installed router is signed by a different key than the one you paired. Pair again only if you trust it.",
            )
        }
        try {
            val health = http.request("GET", "${pairing.origin}/v1/health", null, null, PROBE_TIMEOUT_MS)
            if (health.code != 200) {
                return@withContext RouterStatus(id, Availability.Unreachable, "The router answered ${health.code}. Start its server.")
            }
            val caps = http.request("GET", "${pairing.origin}/mm/v1/capabilities", pairing.apiKey, null, PROBE_TIMEOUT_MS)
            if (caps.code == 401) {
                return@withContext RouterStatus(id, Availability.NeedsPairing, "The router's key changed. Pair again.")
            }
            val version = runCatching { JSONObject(caps.body).optString("version") }.getOrNull().orEmpty()
            val models = runCatching { JSONObject(health.body).optInt("models", -1) }.getOrDefault(-1)
            val detail = when {
                models == 0 -> "Connected, but no model is installed in ModelMistress yet."
                models > 0 -> "Connected at ${pairing.origin} with $models model${if (models == 1) "" else "s"}."
                else -> "Connected at ${pairing.origin}."
            }
            val ready = models != 0
            RouterStatus(
                id,
                if (ready) Availability.Ready else Availability.Unreachable,
                detail,
                capabilities = if (ready) setOf(RouterCapability.Insight) else emptySet(),
                version = version.ifEmpty { null },
            )
        } catch (error: IOException) {
            RouterStatus(id, Availability.Unreachable, "The router's server isn't running. Open ModelMistress Router and start it.")
        }
    }

    override suspend fun handle(request: RouterRequest): RouterResult = withContext(Dispatchers.IO) {
        val pairing = pairing() ?: return@withContext RouterResult.Failure(id, "Not paired with the ModelMistress Router.", false)
        val started = clock()
        val body = JSONObject()
            .put(
                "messages",
                JSONArray()
                    .put(JSONObject().put("role", "system").put("content", Prompts.SYSTEM))
                    .put(JSONObject().put("role", "user").put("content", Prompts.user(request))),
            )
            .put("max_tokens", MAX_TOKENS)
            .put("stream", false)
            .toString()
        try {
            val response = http.request("POST", "${pairing.origin}/v1/chat/completions", pairing.apiKey, body, INFER_TIMEOUT_MS)
            if (response.code != 200) {
                val message = runCatching { JSONObject(response.body).getJSONObject("error").optString("message") }.getOrNull()
                return@withContext RouterResult.Failure(
                    id,
                    message?.takeIf { it.isNotBlank() } ?: "The router answered ${response.code}.",
                    retryable = response.code >= 500,
                )
            }
            val root = JSONObject(response.body)
            val text = root.getJSONArray("choices").getJSONObject(0).getJSONObject("message").optString("content").trim()
            if (text.isEmpty()) return@withContext RouterResult.Failure(id, "The model returned no text.", true)
            RouterResult.Answer(id, text, root.optString("model").ifEmpty { null }, clock() - started)
        } catch (error: IOException) {
            RouterResult.Failure(id, "Couldn't reach the router: ${error.message ?: "connection failed"}.", true)
        } catch (error: org.json.JSONException) {
            RouterResult.Failure(id, "The router's reply wasn't understood.", false)
        }
    }

    companion object {
        private const val ORIGIN = "mm.origin"
        private const val KEY = "mm.key"
        private const val PIN = "mm.signer"
        const val PROBE_TIMEOUT_MS = 1_500
        const val INFER_TIMEOUT_MS = 120_000
        const val MAX_TOKENS = 200
    }
}
