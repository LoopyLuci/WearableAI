package com.luci.wearables

import com.luci.wearables.protocol.CommandClient
import com.luci.wearables.protocol.CommandException
import com.luci.wearables.protocol.DeviceRecord
import com.luci.wearables.protocol.Hex
import com.luci.wearables.protocol.JsonlDecoder
import com.luci.wearables.protocol.PairingCrypto
import com.luci.wearables.security.DevicePairingStore
import com.luci.wearables.security.MemoryStore
import com.luci.wearables.security.SecretBox
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.security.MessageDigest

/**
 * Runs the client against a small in-process model of the firmware's v1 pairing and MAC rules (same as the Python
 * simulator). Replies are delivered synchronously, like the reader thread does in the app.
 */
class CommandClientTest {
    private class FakeBoard {
        val devicePriv = PairingCrypto.generatePrivateKey()
        val devicePub = PairingCrypto.publicKey(devicePriv)
        var pairedKeys = mutableMapOf<String, ByteArray>()
        var pendingKey: ByteArray? = null
        var pendingNonce: ByteArray? = null
        var challenge: ByteArray? = null
        var streaming = true
        var rate = 20
        lateinit var client: CommandClient
        val decoder = JsonlDecoder()

        fun reply(text: String) {
            val bytes = (text + "\n").toByteArray()
            decoder.append(bytes, bytes.size).records.forEach { client.onRecord(it as DeviceRecord.Response) }
        }

        fun ok(id: Int, op: String, result: JSONObject) = reply(JSONObject().put("type", "resp").put("id", id).put("op", op).put("ok", true).put("result", result).toString())
        fun fail(id: Int, op: String, error: String, code: Int) = reply("{\"type\":\"resp\",\"id\":$id,\"op\":\"$op\",\"ok\":false,\"error\":\"$error\",\"code\":$code}")

        private fun macOk(line: String, key: ByteArray): Boolean {
            val marker = line.lastIndexOf(",\"mac\":\"")
            val prefix = line.substring(0, marker)
            val mac = line.substring(marker + 8, line.length - 2)
            return MessageDigest.isEqual(Hex.encode(PairingCrypto.commandMac(key, prefix)).toByteArray(), mac.toByteArray())
        }

        fun handle(line: String) {
            val cmd = JSONObject(line)
            val id = cmd.getInt("id")
            val op = cmd.getString("op")
            when (op) {
                "info" -> ok(id, op, JSONObject().put("device", "nano-rp2040-connect").put("firmware", "0.3.0").put("device_pub", Hex.encode(devicePub)).put("paired_hosts", pairedKeys.size).put("confirm_mode", "host"))
                "pair_begin" -> {
                    val hostPub = Hex.decode(cmd.getJSONObject("args").getString("host_pub"), 32)
                    val shared = PairingCrypto.sharedSecret(devicePriv, hostPub)
                    pendingKey = PairingCrypto.deriveKey(shared, hostPub, devicePub)
                    pendingNonce = ByteArray(16) { it.toByte() }
                    ok(id, op, JSONObject().put("device_pub", Hex.encode(devicePub)).put("code", PairingCrypto.comparisonCode(hostPub, devicePub))
                        .put("pair_nonce", Hex.encode(pendingNonce!!)).put("confirm", "host").put("hold_ms", 1500).put("timeout_ms", 60000))
                }
                "pair_confirm" -> {
                    val key = pendingKey
                    if (key == null || cmd.getString("nonce") != Hex.encode(pendingNonce!!) || !macOk(line, key)) {
                        fail(id, op, "unauthorized", -9)
                    } else {
                        pairedKeys[cmd.getString("host")] = key
                        pendingKey = null
                        ok(id, op, JSONObject().put("paired", true))
                    }
                }
                "challenge" -> {
                    challenge = ByteArray(16) { (it * 3).toByte() }
                    ok(id, op, JSONObject().put("nonce", Hex.encode(challenge!!)))
                }
                "set_stream", "unpair" -> {
                    val key = pairedKeys[cmd.optString("host")]
                    val nonce = challenge
                    challenge = null
                    when {
                        key == null -> fail(id, op, "not_paired", -1)
                        nonce == null || cmd.getString("nonce") != Hex.encode(nonce) -> fail(id, op, "stale_challenge", -5)
                        !macOk(line, key) -> fail(id, op, "unauthorized", -9)
                        op == "unpair" -> { pairedKeys.remove(cmd.getString("host")); ok(id, op, JSONObject()) }
                        else -> {
                            val args = cmd.getJSONObject("args")
                            streaming = args.getBoolean("enabled"); rate = args.getInt("rate_hz")
                            ok(id, op, JSONObject().put("stream", streaming).put("rate_hz", rate))
                        }
                    }
                }
                "pair_cancel" -> ok(id, op, JSONObject().put("cancelled", true))
                else -> fail(id, "", "unknown_op", -3)
            }
        }
    }

    private fun setup(): Pair<FakeBoard, DevicePairingStore> {
        val board = FakeBoard()
        val store = DevicePairingStore(MemoryStore(), SecretBox.Plain)
        board.client = CommandClient({ line -> board.handle(line) }, store)
        return board to store
    }

    @Test fun pairsThenSendsAuthenticatedCommands() = runTest {
        val (board, store) = setup()
        val info = board.client.info()
        assertFalse(board.client.isPaired(info.devicePub))
        val pending = board.client.beginPairing()
        assertEquals(6, pending.code.length)
        board.client.confirmPairing(pending)
        assertTrue(board.client.isPaired(info.devicePub))
        assertNotNull(store.keyFor(info.devicePub))

        board.client.setStream(info.devicePub, true, 10)
        assertEquals(10, board.rate)
        board.client.unpair(info.devicePub)
        assertNull(store.keyFor(info.devicePub))
        assertTrue(board.pairedKeys.isEmpty())
    }

    @Test fun commandsWithoutPairingFailLocally() = runTest {
        val (board, _) = setup()
        val error = runCatching { board.client.setStream("00".repeat(32), true, 10) }.exceptionOrNull() as CommandException
        assertEquals("not_paired", error.error)
    }

    @Test fun deviceErrorsSurfaceWithFriendlyText() = runTest {
        val (board, store) = setup()
        val info = board.client.info()
        board.client.confirmPairing(board.client.beginPairing())
        store.save(info.devicePub, ByteArray(32) { 9 }) // the tablet's copy no longer matches the board's
        val error = runCatching { board.client.setStream(info.devicePub, true, 10) }.exceptionOrNull() as CommandException
        assertEquals("unauthorized", error.error)
        assertTrue(error.message!!.contains("rejected the key"))
    }

    @Test fun mismatchedComparisonCodeAbortsPairing() = runTest {
        val board = FakeBoard()
        val store = DevicePairingStore(MemoryStore(), SecretBox.Plain)
        var cancelled = false
        board.client = CommandClient({ line ->
            val cmd = JSONObject(line)
            when (cmd.getString("op")) {
                "pair_begin" -> board.ok(cmd.getInt("id"), "pair_begin", JSONObject().put("device_pub", Hex.encode(board.devicePub)).put("code", "000000").put("pair_nonce", "00".repeat(16)))
                "pair_cancel" -> { cancelled = true; board.ok(cmd.getInt("id"), "pair_cancel", JSONObject()) }
            }
        }, store)
        val error = runCatching { board.client.beginPairing() }.exceptionOrNull() as CommandException
        assertEquals("code_mismatch", error.error)
        assertTrue(cancelled)
    }

    @Test fun closeFailsOutstandingCommands() {
        val store = DevicePairingStore(MemoryStore(), SecretBox.Plain)
        lateinit var client: CommandClient
        client = CommandClient({ client.close() }, store)
        assertThrows(CommandException::class.java) { kotlinx.coroutines.runBlocking { client.ping() } }
    }

    @Test fun hostIdentityIsStable() {
        val store = DevicePairingStore(MemoryStore(), SecretBox.Plain)
        val first = Hex.encode(store.hostPrivateKey())
        assertEquals(first, Hex.encode(store.hostPrivateKey()))
        store.rotateIdentity()
        assertFalse(first == Hex.encode(store.hostPrivateKey()))
    }
}
