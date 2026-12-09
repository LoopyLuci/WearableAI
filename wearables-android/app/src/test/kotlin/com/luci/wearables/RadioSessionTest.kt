package com.luci.wearables

import com.luci.wearables.protocol.Hex
import com.luci.wearables.radio.ChunkQueue
import com.luci.wearables.radio.CloseReason
import com.luci.wearables.radio.FrameReader
import com.luci.wearables.radio.RadioChannel
import com.luci.wearables.radio.RadioCrypto
import com.luci.wearables.radio.RadioException
import com.luci.wearables.radio.RadioProtocol
import com.luci.wearables.radio.SessionCredentials
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.security.SecureRandom

/** The shared radio vectors in arp-2040/tests/vectors/radio_session_v1.json (path set by app/build.gradle.kts). */
private object RadioVectors {
    val json: JSONObject by lazy {
        val path = System.getProperty("arp2040.radio.vectors") ?: error("arp2040.radio.vectors system property is not set")
        JSONObject(File(path).readText())
    }

    fun bytes(name: String) = Hex.decode(json.getString(name), json.getString(name).length / 2)
}

/** Fixed "random" bytes so the handshake is the same on every run. */
private class FixedRandom(private val fill: Int) : SecureRandom() {
    override fun nextBytes(bytes: ByteArray) {
        bytes.fill(fill.toByte())
    }
}

class RadioCryptoVectorsTest {
    private val v = RadioVectors

    @Test fun proofsMatchTheBoardsVectors() {
        val args = arrayOf(v.bytes("host_pub"), v.bytes("device_pub"), v.bytes("client_nonce"), v.bytes("device_nonce"))
        assertEquals(
            v.json.getString("device_proof"),
            Hex.encode(RadioCrypto.handshakeProof(v.bytes("key"), true, args[0], args[1], args[2], args[3])),
        )
        assertEquals(
            v.json.getString("host_proof"),
            Hex.encode(RadioCrypto.handshakeProof(v.bytes("key"), false, args[0], args[1], args[2], args[3])),
        )
    }

    @Test fun sessionKeysMatchTheBoardsVectors() {
        val keys = RadioCrypto.sessionKeys(v.bytes("key"), v.bytes("client_nonce"), v.bytes("device_nonce"))
        assertEquals(v.json.getString("key_c2d"), Hex.encode(keys.clientToDevice))
        assertEquals(v.json.getString("key_d2c"), Hex.encode(keys.deviceToClient))
    }

    @Test fun hostFrameIsByteExact() {
        val sealed = RadioCrypto.Sealer(v.bytes("key_c2d")).seal(v.json.getString("c2d_line").toByteArray())
        assertEquals(v.json.getString("c2d_frame"), Hex.encode(sealed))
    }

    @Test fun boardFrameOpens() {
        val opener = RadioCrypto.Opener(v.bytes("key_d2c"))
        opener.expectCounter(v.json.getLong("d2c_counter"))
        assertEquals(v.json.getString("d2c_line"), String(opener.open(v.bytes("d2c_frame"))))
    }
}

class RadioSessionTest {
    private val v = RadioVectors
    private val key = v.bytes("key")
    private val hostPub = v.bytes("host_pub")
    private val devicePub = v.bytes("device_pub")
    private val creds get() = SessionCredentials(hostPub, devicePub, key)

    private class Events : RadioChannel.Listener {
        var opened: Boolean? = null
        val lines = mutableListOf<String>()
        var closed: CloseReason? = null
        override fun onOpen(secure: Boolean) { opened = secure }
        override fun onLine(line: String) { lines += line }
        override fun onClosed(reason: CloseReason, message: String) { closed = reason }
    }

    /** The board's half of the handshake, built from the same primitives (the vectors pin them to the firmware). */
    private class Board(val key: ByteArray, val hostPub: ByteArray, val devicePub: ByteArray, private val proofKey: ByteArray = key) {
        val sent = mutableListOf<ByteArray>() // wire bytes the host wrote
        var sealer: RadioCrypto.Sealer? = null
        var opener: RadioCrypto.Opener? = null
        private val deviceNonce = ByteArray(16) { (0x80 + it).toByte() }

        fun challenge(helloWire: ByteArray): ByteArray {
            val body = FrameReader().push(helloWire).single()
            assertEquals(RadioProtocol.FRAME_HELLO, body[0].toInt())
            assertArrayEquals(hostPub, body.copyOfRange(1, 33))
            val clientNonce = body.copyOfRange(33, 49)
            val proof = RadioCrypto.handshakeProof(proofKey, true, hostPub, devicePub, clientNonce, deviceNonce)
            val keys = RadioCrypto.sessionKeys(key, clientNonce, deviceNonce)
            sealer = RadioCrypto.Sealer(keys.deviceToClient)
            opener = RadioCrypto.Opener(keys.clientToDevice)
            this.clientNonce = clientNonce
            return RadioProtocol.wire(byteArrayOf(RadioProtocol.FRAME_CHALLENGE.toByte()) + deviceNonce + proof)
        }

        var clientNonce = ByteArray(16)

        fun authOk(authWire: ByteArray): Boolean {
            val body = FrameReader().push(authWire).single()
            val want = RadioCrypto.handshakeProof(key, false, hostPub, devicePub, clientNonce, deviceNonce)
            return body[0].toInt() == RadioProtocol.FRAME_AUTH && RadioCrypto.same(want, body.copyOfRange(1, 33))
        }

        fun sealed(line: String) = RadioProtocol.wire(sealer!!.seal(line.toByteArray()))
        fun reject(why: Int) = RadioProtocol.wire(byteArrayOf(RadioProtocol.FRAME_REJECT.toByte(), why.toByte()))
    }

    private class Rig(val events: Events, val board: Board, val channel: RadioChannel, val out: MutableList<ByteArray>)

    private fun rig(boardProofKey: ByteArray = key): Rig {
        val events = Events()
        val out = mutableListOf<ByteArray>()
        val board = Board(key, hostPub, devicePub, boardProofKey)
        val channel = RadioChannel(creds, { out += it }, events, FixedRandom(0x60))
        return Rig(events, board, channel, out)
    }

    private fun Rig.handshake() {
        channel.start()
        channel.onBytes(board.challenge(out[0]))
        assertTrue(board.authOk(out[1]))
        channel.onBytes(board.sealed("""{"type":"event","event":"session_open"}"""))
    }

    @Test fun handshakeOpensASecureSessionAndHidesTheConfirmation() {
        val r = rig()
        r.handshake()
        assertEquals(true, r.events.opened)
        assertTrue(r.channel.isSecure)
        assertTrue(r.events.lines.isEmpty())
        assertNull(r.events.closed)
    }

    @Test fun commandsAndReplies() {
        val r = rig()
        r.handshake()
        r.channel.writeLine("""{"v":1,"id":1,"op":"status"}""")
        val body = FrameReader().push(r.out.last()).single()
        assertEquals(RadioProtocol.FRAME_DATA, body[0].toInt())
        assertEquals("""{"v":1,"id":1,"op":"status"}""", String(r.board.opener!!.open(body)))
        // Nothing of the command is readable on the air.
        assertFalse(String(r.out.last()).contains("status"))
        r.channel.onBytes(r.board.sealed("""{"type":"resp","id":1,"ok":true}"""))
        assertEquals(listOf("""{"type":"resp","id":1,"ok":true}"""), r.events.lines)
    }

    @Test fun replyArrivingByteByByteIsReassembled() {
        val r = rig()
        r.handshake()
        r.board.sealed("""{"a":1}""").forEach { r.channel.onBytes(byteArrayOf(it)) }
        assertEquals(listOf("""{"a":1}"""), r.events.lines)
    }

    @Test fun boardThatCannotProveItselfIsRefused() {
        val r = rig(boardProofKey = ByteArray(32) { 9 })
        r.channel.start()
        r.channel.onBytes(r.board.challenge(r.out[0]))
        assertEquals(CloseReason.BadProof, r.events.closed)
        assertEquals(1, r.out.size) // no AUTH was sent
        assertFalse(r.channel.isOpen)
    }

    @Test fun boardThatDoesNotKnowUsEndsTheLinkAsNotPaired() {
        val r = rig()
        r.channel.start()
        r.channel.onBytes(r.board.reject(RadioProtocol.REJECT_NOT_PAIRED))
        assertEquals(CloseReason.NotPaired, r.events.closed)
    }

    @Test fun badProofRejectEndsTheLink() {
        val r = rig()
        r.channel.start()
        r.channel.onBytes(r.board.challenge(r.out[0]))
        r.channel.onBytes(r.board.reject(RadioProtocol.REJECT_BAD_PROOF))
        assertEquals(CloseReason.BadProof, r.events.closed)
    }

    @Test fun alteredFrameEndsTheSession() {
        val r = rig()
        r.handshake()
        val frame = r.board.sealed("""{"a":1}""")
        frame[frame.size - 1] = (frame[frame.size - 1].toInt() xor 1).toByte()
        r.channel.onBytes(frame)
        assertEquals(CloseReason.Protocol, r.events.closed)
        assertTrue(r.events.lines.isEmpty())
        assertThrows(RadioException::class.java) { r.channel.writeLine("x") }
    }

    @Test fun replayedFrameEndsTheSession() {
        val r = rig()
        r.handshake()
        val frame = r.board.sealed("""{"a":1}""")
        r.channel.onBytes(frame)
        assertEquals(1, r.events.lines.size)
        r.channel.onBytes(frame)
        assertEquals(CloseReason.Protocol, r.events.closed)
        assertEquals(1, r.events.lines.size)
    }

    @Test fun skippedCounterEndsTheSession() {
        val r = rig()
        r.handshake()
        r.board.sealed("""{"lost":1}""") // never delivered
        r.channel.onBytes(r.board.sealed("""{"a":1}"""))
        assertEquals(CloseReason.Protocol, r.events.closed)
        assertTrue(r.events.lines.isEmpty())
    }

    @Test fun plaintextOnASecureLinkEndsTheSession() {
        val r = rig()
        r.handshake()
        r.channel.onBytes(RadioProtocol.wire(byteArrayOf(RadioProtocol.FRAME_PLAIN.toByte()) + """{"type":"resp"}""".toByteArray()))
        assertEquals(CloseReason.Protocol, r.events.closed)
        assertTrue(r.events.lines.isEmpty())
    }

    @Test fun plainFrameInsteadOfSessionConfirmationEndsTheSession() {
        val r = rig()
        r.channel.start()
        r.channel.onBytes(r.board.challenge(r.out[0]))
        r.channel.onBytes(RadioProtocol.wire(byteArrayOf(RadioProtocol.FRAME_PLAIN.toByte()) + "{}".toByteArray()))
        assertEquals(CloseReason.Protocol, r.events.closed)
        assertFalse(r.channel.isSecure)
    }

    @Test fun plainModeCarriesLinesWithoutKeys() {
        val events = Events()
        val out = mutableListOf<ByteArray>()
        val channel = RadioChannel(null, { out += it }, events)
        channel.start()
        assertEquals(false, events.opened)
        assertTrue(channel.isOpen)
        assertFalse(channel.isSecure)
        channel.writeLine("""{"v":1,"id":1,"op":"info"}""")
        val body = FrameReader().push(out.single()).single()
        assertEquals(RadioProtocol.FRAME_PLAIN, body[0].toInt())
        channel.onBytes(RadioProtocol.wire(byteArrayOf(RadioProtocol.FRAME_PLAIN.toByte()) + "{\"type\":\"resp\"}\n".toByteArray()))
        assertEquals(listOf("""{"type":"resp"}"""), events.lines)
    }

    @Test fun plainModeRefusesDataFrames() {
        val events = Events()
        val channel = RadioChannel(null, {}, events)
        channel.start()
        channel.onBytes(RadioProtocol.wire(byteArrayOf(RadioProtocol.FRAME_DATA.toByte(), 0, 0, 0, 0, 1)))
        assertEquals(CloseReason.Protocol, events.closed)
    }

    @Test fun closeReportsOnce() {
        val r = rig()
        r.handshake()
        r.channel.close()
        r.channel.close(CloseReason.Remote, "again")
        assertEquals(CloseReason.Local, r.events.closed)
        assertFalse(r.channel.isOpen)
    }

    @Test fun oversizedLineIsRefusedBeforeItIsSent() {
        val r = rig()
        r.handshake()
        val before = r.out.size
        assertThrows(RadioException::class.java) { r.channel.writeLine("x".repeat(RadioProtocol.MAX_BODY)) }
        assertEquals(before, r.out.size)
    }

    @Test fun brokenLengthPrefixEndsTheLink() {
        val r = rig()
        r.channel.start()
        r.channel.onBytes(byteArrayOf(0, 0, 1))
        assertEquals(CloseReason.Protocol, r.events.closed)
    }

    @Test fun credentialsNeverPrintTheKey() {
        assertFalse(creds.toString().contains(Hex.encode(key)))
    }
}

class ChunkQueueTest {
    @Test fun splitsIntoTwentyByteChunksOneAtATime() {
        val q = ChunkQueue()
        val data = ByteArray(45) { it.toByte() }
        q.add(data)
        val got = mutableListOf<ByteArray>()
        while (true) {
            val c = q.next() ?: break
            got += c
            assertNull(q.next()) // one write in flight at a time
            q.done()
        }
        assertEquals(listOf(20, 20, 5), got.map { it.size })
        assertArrayEquals(data, got.reduce { a, b -> a + b })
    }

    @Test fun clearDropsWhatWaits() {
        val q = ChunkQueue()
        q.add(ByteArray(50))
        q.next()
        q.clear()
        assertNull(q.next())
    }
}
