package com.luci.wearables

import com.luci.wearables.data.MotionFeatures
import com.luci.wearables.protocol.DeviceRecord
import com.luci.wearables.router.Availability
import com.luci.wearables.router.GatewayConnector
import com.luci.wearables.router.LoopbackHttp
import com.luci.wearables.router.MobileAgentsGatewayContract
import com.luci.wearables.router.MobileAgentsRouter
import com.luci.wearables.router.ModelMistressContract
import com.luci.wearables.router.ModelMistressRouter
import com.luci.wearables.router.OnDeviceRouter
import com.luci.wearables.router.RouterCapability
import com.luci.wearables.router.RouterId
import com.luci.wearables.router.RouterRegistry
import com.luci.wearables.router.RouterRequest
import com.luci.wearables.router.RouterResult
import com.luci.wearables.security.MemoryStore
import com.luci.wearables.security.SecretBox
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

class RouterTest {
    private val summary = MotionFeatures.summarize((0L until 20).map { DeviceRecord.Imu(it, it * 50, 0f, 0f, 1f, 0f, 0f, 0f) })
    private val request = RouterRequest(RouterCapability.Insight, "What is happening?", summary, "nano-rp2040-connect", "0.3.0")

    private class FakeHttp(var up: Boolean = true, var models: Int = 1, var chatCode: Int = 200) : LoopbackHttp {
        val calls = mutableListOf<String>()
        var lastBody: String? = null
        var lastBearer: String? = null
        override fun request(method: String, url: String, bearer: String?, jsonBody: String?, timeoutMs: Int): LoopbackHttp.Response {
            calls += "$method $url"
            if (!up) throw IOException("refused")
            lastBearer = bearer
            return when {
                url.endsWith("/v1/health") -> LoopbackHttp.Response(200, "{\"ok\":true,\"version\":\"1.0\",\"models\":$models}")
                url.endsWith("/mm/v1/capabilities") -> if (bearer == KEY) LoopbackHttp.Response(200, "{\"version\":\"mm/1\"}") else LoopbackHttp.Response(401, "{}")
                url.endsWith("/v1/chat/completions") -> {
                    lastBody = jsonBody
                    if (chatCode != 200) LoopbackHttp.Response(chatCode, "{\"error\":{\"message\":\"model busy\"}}")
                    else LoopbackHttp.Response(200, "{\"model\":\"bonsai\",\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\" Resting. \"}}]}")
                }
                else -> LoopbackHttp.Response(404, "{}")
            }
        }
    }

    private fun mm(http: FakeHttp, installed: Boolean = true, signerOk: Boolean = true) = ModelMistressRouter(
        verifier = null, store = MemoryStore(), box = SecretBox.Plain, http = http,
        installed = { installed && it == ModelMistressContract.ROUTER_PACKAGE }, signerOk = { _, _ -> signerOk },
    )

    @Test fun pairingAcceptsOnlyLoopback() {
        assertNotNull(ModelMistressContract.validPairing("http://127.0.0.1:8080", KEY))
        assertNotNull(ModelMistressContract.validPairing("http://localhost:9000", KEY))
        assertNull(ModelMistressContract.validPairing("http://192.168.1.4:8080", KEY))
        assertNull(ModelMistressContract.validPairing("https://127.0.0.1:8080", KEY))
        assertNull(ModelMistressContract.validPairing("http://127.0.0.1:8080/v1", KEY))
        assertNull(ModelMistressContract.validPairing("http://127.0.0.1:8080", "short"))
        assertNull(ModelMistressContract.validPairing(null, KEY))
    }

    @Test fun modelMistressLifecycle() = runTest {
        val http = FakeHttp()
        val router = mm(http)
        assertEquals(Availability.NeedsPairing, router.probe().availability)
        assertTrue(!router.savePairing("http://10.0.0.2:8080", KEY))
        assertTrue(router.savePairing("http://127.0.0.1:8080", KEY))
        val ready = router.probe()
        assertEquals(Availability.Ready, ready.availability)
        assertEquals("mm/1", ready.version)
        val answer = router.handle(request) as RouterResult.Answer
        assertEquals("Resting.", answer.text)
        assertEquals("bonsai", answer.model)
        assertEquals(KEY, http.lastBearer)
        val body = JSONObject(http.lastBody!!)
        assertEquals(false, body.getBoolean("stream"))
        assertTrue(!body.has("tools"))
        assertTrue(body.getJSONArray("messages").getJSONObject(1).getString("content").contains("\"motion\":\"still\""))
    }

    @Test fun modelMistressStates() = runTest {
        assertEquals(Availability.NotInstalled, mm(FakeHttp(), installed = false).probe().availability)
        val down = FakeHttp(up = false)
        mm(down).let { it.savePairing("http://127.0.0.1:8080", KEY); assertEquals(Availability.Unreachable, it.probe().availability) }
        mm(FakeHttp(models = 0)).let { it.savePairing("http://127.0.0.1:8080", KEY); assertEquals(Availability.Unreachable, it.probe().availability) }
        mm(FakeHttp(), signerOk = false).let { router ->
            router.savePairing("http://127.0.0.1:8080", KEY)
            // No verifier in tests, so no pin was recorded and the signer check is skipped.
            assertEquals(Availability.Ready, router.probe().availability)
        }
        val rotated = mm(FakeHttp())
        rotated.savePairing("http://127.0.0.1:8080", "a".repeat(16) + "rotatedkey")
        assertEquals(Availability.NeedsPairing, rotated.probe().availability)
    }

    private class FakeGateway(val resolves: Boolean, val hello: String?, val submit: String?) : GatewayConnector {
        val sent = mutableListOf<Pair<Int, String>>()
        override fun resolves() = resolves
        override suspend fun exchange(what: Int, json: String, timeoutMs: Long): String? {
            sent += what to json
            return if (what == MobileAgentsGatewayContract.MSG_HELLO) hello else submit
        }
    }

    private fun ma(gateway: FakeGateway, installed: Boolean = true) =
        MobileAgentsRouter(null, gateway, MemoryStore(), "com.luci.wearables", installed = { installed }, signers = { setOf("abc") })

    @Test fun mobileAgentsWithoutGatewayReportsNoApi() = runTest {
        assertEquals(Availability.NotInstalled, ma(FakeGateway(false, null, null), installed = false).probe().availability)
        assertEquals(Availability.NoApi, ma(FakeGateway(false, null, null)).probe().availability)
    }

    @Test fun mobileAgentsGatewayContract() = runTest {
        val pending = ma(FakeGateway(true, "{\"protocol\":\"ma-gateway/1\",\"status\":\"pending\",\"capabilities\":[]}", null))
        assertEquals(Availability.NeedsPairing, pending.probe().availability)
        val denied = ma(FakeGateway(true, "{\"protocol\":\"ma-gateway/1\",\"status\":\"denied\"}", null))
        assertEquals(Availability.NeedsPairing, denied.probe().availability)
        val gateway = FakeGateway(
            true,
            "{\"protocol\":\"ma-gateway/1\",\"status\":\"allowed\",\"version\":\"0.1.0\",\"capabilities\":[\"ask\"]}",
            "{\"protocol\":\"ma-gateway/1\",\"ok\":true,\"text\":\"Resting, it seems.\",\"model\":\"demo\"}",
        )
        val router = ma(gateway)
        val status = router.probe()
        assertEquals(Availability.Ready, status.availability)
        assertEquals(setOf(RouterCapability.Insight, RouterCapability.AgentTask), status.capabilities)
        assertEquals("0.1.0", status.version)
        val hello = JSONObject(gateway.sent.first().second)
        assertEquals("com.luci.wearables", hello.getString("client"))
        val answer = router.handle(request) as RouterResult.Answer
        assertEquals("Resting, it seems.", answer.text)
        assertEquals("demo", answer.model)
        val submit = JSONObject(gateway.sent.last().second)
        assertEquals("ma-gateway/1", submit.getString("protocol"))
        assertEquals("com.luci.wearables", submit.getString("client"))
        assertEquals("ask", submit.getString("kind"))
        assertTrue(submit.getString("prompt").contains("\"motion\":\"still\""))
        // Generic contract only: no wearable-specific fields are sent to MobileAgents.
        assertEquals(setOf("protocol", "client", "kind", "prompt", "system"), submit.keys().asSequence().toSet())
    }

    @Test fun mobileAgentsGatewayErrors() = runTest {
        val allowed = "{\"protocol\":\"ma-gateway/1\",\"status\":\"allowed\",\"capabilities\":[\"ask\"]}"
        val busy = ma(FakeGateway(true, allowed, "{\"ok\":false,\"code\":\"busy\",\"message\":\"A request from this app is already running.\"}"))
        val retry = busy.handle(request) as RouterResult.Failure
        assertTrue(retry.retryable)
        val refused = ma(FakeGateway(true, allowed, "{\"ok\":false,\"code\":\"not_allowed\",\"message\":\"No.\"}"))
        val final = refused.handle(request) as RouterResult.Failure
        assertEquals("No.", final.message)
        assertTrue(!final.retryable)
    }

    @Test fun registryFallsBackInOrderAndAlwaysAnswers() = runTest {
        val down = mm(FakeHttp(up = false)).also { it.savePairing("http://127.0.0.1:8080", KEY) }
        val registry = RouterRegistry(
            listOf(down, ma(FakeGateway(false, null, null)), OnDeviceRouter()),
            order = { listOf(RouterId.ModelMistress, RouterId.MobileAgents) },
            enabled = { true },
        )
        val routed = registry.route(request)
        val answer = routed.result as RouterResult.Answer
        assertEquals(RouterId.OnDevice, answer.router)
        assertEquals(listOf(RouterId.ModelMistress, RouterId.MobileAgents), routed.attempts.map { it.first })
        assertTrue(answer.text.contains("still", ignoreCase = true))
    }

    @Test fun registryPrefersFirstReadyAndHonoursToggles() = runTest {
        val http = FakeHttp()
        val up = mm(http).also { it.savePairing("http://127.0.0.1:8080", KEY) }
        val maReady = ma(FakeGateway(true, "{\"protocol\":\"ma-gateway/1\",\"status\":\"allowed\",\"capabilities\":[\"ask\"]}", "{\"ok\":true,\"text\":\"From MA\"}"))
        var mmOn = true
        val registry = RouterRegistry(listOf(up, maReady, OnDeviceRouter()), order = { listOf(RouterId.ModelMistress, RouterId.MobileAgents) }, enabled = { it != RouterId.ModelMistress || mmOn })
        assertEquals(RouterId.ModelMistress, registry.route(request).result.router)
        mmOn = false
        assertEquals(RouterId.MobileAgents, registry.route(request).result.router)
        http.chatCode = 503
        mmOn = true
        val fallback = registry.route(request)
        assertEquals(RouterId.MobileAgents, fallback.result.router)
        assertTrue(fallback.attempts.first().second.contains("model busy"))
    }

    private companion object {
        const val KEY = "k3y_ABCDEFGHIJKLMNOPQRSTUV"
    }
}
