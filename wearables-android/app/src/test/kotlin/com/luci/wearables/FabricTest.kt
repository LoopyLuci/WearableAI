package com.luci.wearables

import com.luci.wearables.data.MotionFeatures
import com.luci.wearables.fabric.FabricException
import com.luci.wearables.fabric.FabricInvite
import com.luci.wearables.fabric.FabricLink
import com.luci.wearables.fabric.FabricPairing
import com.luci.wearables.fabric.FabricReporter
import com.luci.wearables.fabric.FabricStore
import com.luci.wearables.fabric.FabricTransport
import com.luci.wearables.fabric.ReportInput
import com.luci.wearables.fabric.ReportOutcome
import com.luci.wearables.protocol.DeviceRecord
import com.luci.wearables.protocol.Hex
import com.luci.wearables.security.MemoryStore
import com.luci.wearables.security.SecretBox
import com.luci.wearables.settings.SettingsState
import kotlinx.coroutines.test.runTest
import org.bouncycastle.crypto.params.Ed25519PublicKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.IOException

class FabricTest {
    private val pin = ByteArray(32) { (it + 1).toByte() }
    private val link = "cfpair://v1?i=0123456789abcdef&s=abcdefghijklmnopqrstuvwxyz012345&k=${FabricInvite.base64Url(pin)}" +
        "&n=Home%20node&e=https%3A%2F%2F192.168.1.20%3A8443&e=https%3A%2F%2F10.0.0.5%3A8443"

    private class FakeTransport(val script: (String, ByteArray?, String, String?, String) -> FabricTransport.Response) : FabricTransport {
        val calls = mutableListOf<List<Any?>>()
        override fun post(endpoint: String, pin: ByteArray?, path: String, bearer: String?, body: String): FabricTransport.Response {
            calls += listOf(endpoint, pin, path, bearer, body)
            return script(endpoint, pin, path, bearer, body)
        }
    }

    private fun ok(result: String) = FabricTransport.Response(200, "{\"ok\":true,\"result\":$result}")
    private fun fail(status: Int, code: String, message: String) =
        FabricTransport.Response(status, "{\"ok\":false,\"error\":{\"code\":\"$code\",\"message\":\"$message\"}}")

    private fun store() = FabricStore(MemoryStore(), SecretBox.Plain)

    private val pairedReply =
        "{\"status\":\"paired\",\"token\":\"tok-secret\",\"token_id\":\"t1\",\"role\":\"operator\",\"node\":{\"id\":\"n1\",\"name\":\"Hall\"},\"pin\":\"${FabricInvite.base64Url(pin)}\"}"

    // ---- invite parsing ----

    @Test fun parsesAPairingLinkAndFindsItInChatText() {
        val invite = FabricInvite.fromPasted("join here: $link, thanks")
        assertEquals("0123456789abcdef", invite.invite)
        assertEquals("Home node", invite.nodeName)
        assertEquals(listOf("https://192.168.1.20:8443", "https://10.0.0.5:8443"), invite.endpoints)
        assertArrayEquals(pin, invite.pin)
    }

    @Test fun refusesDamagedOrUntrustedLinks() {
        listOf(
            "http://example.com",
            "cfpair://v1?i=zz&s=abcdefghijklmnopqrstuvwxyz012345&e=https%3A%2F%2Fa.b%3A1&k=${FabricInvite.base64Url(pin)}",
            link.replace("&k=${FabricInvite.base64Url(pin)}", ""), // an address without a fingerprint
            link.replace("https%3A%2F%2F192", "http%3A%2F%2F192"), // not https
            "cfpair://v1?i=0123456789abcdef&s=abcdefghijklmnopqrstuvwxyz012345", // no address
        ).forEach {
            try {
                FabricInvite.parse(it)
                fail("accepted: $it")
            } catch (_: FabricException) {
            }
        }
        try {
            FabricInvite.fromPasted("no link here")
            fail()
        } catch (e: FabricException) {
            assertTrue(e.message!!.contains("cfpair://"))
        }
    }

    // ---- pairing ----

    @Test fun pairsWithAProofTheNodeCanVerifyAndSavesTheLinkSealed() {
        val store = store()
        val transport = FakeTransport { _, _, _, _, _ -> ok(pairedReply) }
        val paired = FabricPairing(store, "Pixel", transport).pair(FabricInvite.parse(link))
        assertEquals("Hall", paired.nodeName)
        assertEquals("tok-secret", store.link()!!.token)

        val (endpoint, usedPin, path, bearer, body) = transport.calls.single()
        assertEquals("https://192.168.1.20:8443", endpoint)
        assertArrayEquals(pin, usedPin as ByteArray)
        assertEquals("/api/v1/clients/pair", path)
        assertNull(bearer)
        val json = JSONObject(body as String)
        assertEquals("abcdefghijklmnopqrstuvwxyz012345", json.getString("secret"))
        assertEquals("phone", json.getJSONObject("device").getString("kind"))
        val publicKey = Hex.decode(json.getJSONObject("device").getString("public_key"), 32)
        val verifier = Ed25519Signer().apply { init(false, Ed25519PublicKeyParameters(publicKey, 0)) }
        val message = FabricPairing.proofMessage("0123456789abcdef", pin, publicKey)
        verifier.update(message, 0, message.size)
        assertTrue(verifier.verifySignature(Hex.decode(json.getString("proof"), 64)))
        assertEquals(publicKey.toList(), store.publicKey().toList())
    }

    @Test fun proofMessageLayoutMatchesTheFabricProtocol() {
        val pub = ByteArray(32) { 9 }
        val m = FabricPairing.proofMessage("abcd", null, pub)
        val domain = "ComputeFabric client pairing proof v1\u0000".toByteArray()
        assertArrayEquals(domain + "abcd".toByteArray() + byteArrayOf(0) + ByteArray(32) + pub, m)
    }

    @Test fun aNodeErrorStopsPairingWithoutTryingOtherAddresses() {
        val transport = FakeTransport { _, _, _, _, _ -> fail(400, "invite_used", "This invite was already used.") }
        try {
            FabricPairing(store(), "Pixel", transport).pair(FabricInvite.parse(link))
            fail()
        } catch (e: FabricException) {
            assertEquals("This invite was already used.", e.message)
            assertEquals("invite_used", e.code)
        }
        assertEquals(1, transport.calls.size)
    }

    @Test fun triesTheNextAddressWhenOneIsUnreachable() {
        val transport = FakeTransport { endpoint, _, _, _, _ -> if (endpoint.contains("192.168")) throw IOException("timeout") else ok(pairedReply) }
        val store = store()
        FabricPairing(store, "Pixel", transport).pair(FabricInvite.parse(link))
        assertEquals(2, transport.calls.size)
        assertNotNull(store.link())
    }

    @Test fun refusesAWrongCertificatePinInTheReplyAndSavesNothing() {
        val other = FabricInvite.base64Url(ByteArray(32) { 7 })
        val transport = FakeTransport { _, _, _, _, _ -> ok(pairedReply.replace(FabricInvite.base64Url(pin), other)) }
        val store = store()
        try {
            FabricPairing(store, "Pixel", transport).pair(FabricInvite.parse(link))
            fail()
        } catch (e: FabricException) {
            assertTrue(e.message!!.contains("different certificate"))
        }
        assertNull(store.link())
    }

    @Test fun linkRoundTripsAndForgetClearsIt() {
        val store = store()
        val l = FabricLink("n1", "Hall", listOf("https://a:1"), pin, listOf("https://b"), "tok", "t1", "operator")
        store.saveLink(l)
        val back = store.link()!!
        assertEquals("tok", back.token)
        assertArrayEquals(pin, back.pin)
        assertEquals(listOf("https://a:1", "https://b"), back.allEndpoints)
        store.forgetLink()
        assertNull(store.link())
    }

    // ---- reporting ----

    private fun input(still: Boolean = true) = ReportInput(
        MotionFeatures.summarize((0L until 30).map { DeviceRecord.Imu(it, it * 50, 0f, 0f, 1f, 0f, 0f, 0f) }),
        20.0, "nano_rp2040_connect",
    ).also { assertTrue(still) }

    private fun linked(): FabricStore = store().also {
        it.saveLink(FabricLink("n1", "Hall", listOf("https://192.168.1.20:8443"), pin, emptyList(), "tok-secret", "t1", "operator"))
    }

    @Test fun reportsOnlyWhenEnabledLinkedAndAStreamingBoardExists() = runTest {
        val transport = FakeTransport { _, _, _, _, _ -> ok("{}") }
        assertEquals(ReportOutcome.Disabled, FabricReporter(linked(), { false }, ::input, transport).reportOnce())
        assertEquals(ReportOutcome.NotLinked, FabricReporter(store(), { true }, ::input, transport).reportOnce())
        assertEquals(ReportOutcome.NoBoard, FabricReporter(linked(), { true }, { null }, transport).reportOnce())
        val empty = ReportInput(com.luci.wearables.data.MotionSummary.Empty, 0.0, null)
        assertEquals(ReportOutcome.NoBoard, FabricReporter(linked(), { true }, { empty }, transport).reportOnce())
        assertTrue(transport.calls.isEmpty())
    }

    @Test fun postsSummarisedEntitiesWithTheTokenAndNoRawSamples() = runTest {
        val store = linked()
        val transport = FakeTransport { _, _, _, _, _ -> ok("{\"accepted\":6}") }
        val outcome = FabricReporter(store, { true }, ::input, transport).reportOnce()
        assertEquals(ReportOutcome.Sent(6), outcome)
        val (endpoint, usedPin, path, bearer, body) = transport.calls.single()
        assertEquals("https://192.168.1.20:8443", endpoint)
        assertArrayEquals(pin, usedPin as ByteArray)
        assertEquals("/api/v1/wearable.report", path)
        assertEquals("tok-secret", bearer)
        val json = JSONObject(body as String)
        assertEquals(store.deviceId(), json.getString("device"))
        assertFalse((body as String).contains("tok-secret"))
        val entities = json.getJSONArray("entities")
        val byKey = (0 until entities.length()).associate { entities.getJSONObject(it).let { e -> e.getString("key") to e } }
        assertEquals(setOf("motion", "orientation", "accel_mean", "gyro_mean", "shocks", "stream_rate"), byKey.keys)
        assertEquals("still", byKey["motion"]!!.getString("state"))
        assertEquals("1.000", byKey["accel_mean"]!!.getString("state"))
        assertEquals("g", byKey["accel_mean"]!!.getJSONObject("attrs").getString("unit"))
        assertEquals("20.0", byKey["stream_rate"]!!.getString("state"))
        assertFalse(body.contains("accel_g")) // no raw sample fields
    }

    @Test fun surfacesNodeErrorsAndNetworkFailures() = runTest {
        val refused = FakeTransport { _, _, _, _, _ -> fail(404, "unknown_op", "no such operation: wearable.report") }
        val a = FabricReporter(linked(), { true }, ::input, refused).reportOnce()
        assertEquals(ReportOutcome.Failed("no such operation: wearable.report"), a)
        val down = FakeTransport { _, _, _, _, _ -> throw IOException("refused") }
        val b = FabricReporter(linked(), { true }, ::input, down).reportOnce() as ReportOutcome.Failed
        assertTrue(b.message.contains("Could not reach the node"))
    }

    @Test fun theLinkIsOffByDefault() {
        assertFalse(SettingsState().fabricLinkEnabled)
    }
}
