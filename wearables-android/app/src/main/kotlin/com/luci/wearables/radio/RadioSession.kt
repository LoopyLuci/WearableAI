package com.luci.wearables.radio

import org.bouncycastle.crypto.InvalidCipherTextException
import org.bouncycastle.crypto.digests.Blake2bDigest
import org.bouncycastle.crypto.modes.ChaCha20Poly1305
import org.bouncycastle.crypto.params.AEADParameters
import org.bouncycastle.crypto.params.KeyParameter
import java.io.IOException
import java.security.MessageDigest
import java.security.SecureRandom

/**
 * The board's radio session v1 (arp-2040 docs, "Radio protocol"): the same framed protocol over Bluetooth LE here and over Wi-Fi in
 * ComputeFabric. The link is a byte stream of frames `len:u16le | type:u8 | payload`. An unpaired peer may use `PLAIN` frames (one JSON
 * command line each) for `info` and the start of pairing only. A paired host proves the pairing key in a mutual challenge/response
 * (keyed BLAKE2b-256), after which every frame is `DATA`: `counter:u32le | ChaCha20-Poly1305 ciphertext | tag`, one counter per
 * direction that must advance by exactly one. A frame that fails to verify, repeats, skips or arrives in the clear ends the session.
 * The derivations are checked against the board's own vectors (arp-2040/tests/vectors/radio_session_v1.json).
 */
object RadioProtocol {
    /** The GATT service the board advertises; the host writes frame bytes to [RX_UUID] and the board notifies them from [TX_UUID]. */
    const val SERVICE_UUID = "e8560fd5-873b-40ef-964d-f29db32adaf9"
    const val RX_UUID = "3a4f6e42-1be9-4c58-ac5a-53020a7b252f"
    const val TX_UUID = "816ad432-1f57-4a6c-be31-cc30780eb0e3"
    const val NAME_PREFIX = "WAI-"

    /** A write or notification carries 20 bytes at the default ATT MTU. */
    const val CHUNK = 20
    const val MAX_BODY = 900
    const val TAG_BYTES = 16
    const val DATA_HEADER = 5

    const val FRAME_PLAIN = 0x01
    const val FRAME_HELLO = 0x10
    const val FRAME_CHALLENGE = 0x11
    const val FRAME_AUTH = 0x12
    const val FRAME_REJECT = 0x13
    const val FRAME_DATA = 0x20

    const val REJECT_NOT_PAIRED = 1
    const val REJECT_BAD_PROOF = 2
    const val REJECT_BAD_FRAME = 3

    /** The wire bytes of one frame: the length prefix and the body. */
    fun wire(body: ByteArray): ByteArray {
        require(body.isNotEmpty() && body.size <= MAX_BODY) { "A frame body is 1 to $MAX_BODY bytes." }
        return ByteArray(2 + body.size).also {
            it[0] = body.size.toByte()
            it[1] = (body.size ushr 8).toByte()
            body.copyInto(it, 2)
        }
    }
}

/** What went wrong with a frame; the session ends. */
class RadioException(message: String) : IOException(message)

object RadioCrypto {
    private val DEVICE_PROOF = "arp2040-radio-dev-v1\n".toByteArray(Charsets.US_ASCII)
    private val HOST_PROOF = "arp2040-radio-host-v1\n".toByteArray(Charsets.US_ASCII)
    private val C2D = "arp2040-radio-c2d-v1\n".toByteArray(Charsets.US_ASCII)
    private val D2C = "arp2040-radio-d2c-v1\n".toByteArray(Charsets.US_ASCII)

    class SessionKeys(val clientToDevice: ByteArray, val deviceToClient: ByteArray)

    private fun keyed(key: ByteArray, vararg parts: ByteArray): ByteArray {
        val digest = Blake2bDigest(key, 32, null, null)
        parts.forEach { digest.update(it, 0, it.size) }
        return ByteArray(32).also { digest.doFinal(it, 0) }
    }

    /** `BLAKE2b-256(key = K, label ‖ host_pub ‖ device_pub ‖ client_nonce ‖ device_nonce)`. The board proves itself first. */
    fun handshakeProof(
        key: ByteArray,
        deviceSide: Boolean,
        hostPub: ByteArray,
        devicePub: ByteArray,
        clientNonce: ByteArray,
        deviceNonce: ByteArray,
    ): ByteArray = keyed(key, if (deviceSide) DEVICE_PROOF else HOST_PROOF, hostPub, devicePub, clientNonce, deviceNonce)

    /** The two directions' keys: `BLAKE2b-256(key = K, label ‖ client_nonce ‖ device_nonce)`. */
    fun sessionKeys(key: ByteArray, clientNonce: ByteArray, deviceNonce: ByteArray) =
        SessionKeys(keyed(key, C2D, clientNonce, deviceNonce), keyed(key, D2C, clientNonce, deviceNonce))

    private fun nonce(counter: Long): ByteArray =
        ByteArray(12).also {
            it[0] = counter.toByte()
            it[1] = (counter ushr 8).toByte()
            it[2] = (counter ushr 16).toByte()
            it[3] = (counter ushr 24).toByte()
        }

    private fun cipher(forEncryption: Boolean, key: ByteArray, counter: Long, aad: ByteArray) =
        // A new instance per frame: BouncyCastle refuses a second encryption under one key and nonce on the same object.
        ChaCha20Poly1305().also {
            it.init(forEncryption, AEADParameters(KeyParameter(key), RadioProtocol.TAG_BYTES * 8, nonce(counter), aad))
        }

    /** Seals frames in one direction. The counter advances by one per frame and is never reused. */
    class Sealer(private val key: ByteArray) {
        private var counter = 0L

        fun seal(plain: ByteArray): ByteArray {
            if (RadioProtocol.DATA_HEADER + plain.size + RadioProtocol.TAG_BYTES > RadioProtocol.MAX_BODY) {
                throw RadioException("The line is too long for a radio frame.")
            }
            if (counter >= 0xFFFF_FFFFL) throw RadioException("The session has run out of frames.")
            val header = ByteArray(RadioProtocol.DATA_HEADER)
            header[0] = RadioProtocol.FRAME_DATA.toByte()
            for (i in 0 until 4) header[1 + i] = (counter ushr (8 * i)).toByte()
            val c = cipher(true, key, counter, header)
            val out = ByteArray(c.getOutputSize(plain.size))
            var n = c.processBytes(plain, 0, plain.size, out, 0)
            n += c.doFinal(out, n)
            counter++
            return header + out.copyOf(n)
        }
    }

    /** Opens frames in one direction and insists on the next counter. */
    class Opener(private val key: ByteArray) {
        private var expected = 0L

        fun open(body: ByteArray): ByteArray {
            if (body.size < RadioProtocol.DATA_HEADER + RadioProtocol.TAG_BYTES || body[0].toInt() != RadioProtocol.FRAME_DATA) {
                throw RadioException("Not a data frame.")
            }
            var counter = 0L
            for (i in 0 until 4) counter = counter or ((body[1 + i].toLong() and 0xFF) shl (8 * i))
            val c = cipher(false, key, counter, body.copyOfRange(0, RadioProtocol.DATA_HEADER))
            val input = body.copyOfRange(RadioProtocol.DATA_HEADER, body.size)
            val out = ByteArray(c.getOutputSize(input.size))
            val plain = try {
                var n = c.processBytes(input, 0, input.size, out, 0)
                n += c.doFinal(out, n)
                out.copyOf(n)
            } catch (_: InvalidCipherTextException) {
                throw RadioException("A radio frame did not verify.")
            }
            if (counter != expected) throw RadioException("A radio frame was replayed or out of order.")
            expected++
            return plain
        }

        /** Test seam: continue from the counter of a recorded frame. */
        internal fun expectCounter(value: Long) {
            expected = value
        }
    }

    fun same(a: ByteArray, b: ByteArray): Boolean = MessageDigest.isEqual(a, b)
}

/** Splits a byte stream into frame bodies. A zero or oversized length means the stream is broken. */
class FrameReader {
    private var buffer = ByteArray(0)

    fun push(bytes: ByteArray, count: Int = bytes.size): List<ByteArray> {
        buffer += bytes.copyOf(count)
        val out = ArrayList<ByteArray>()
        while (buffer.size >= 2) {
            val n = (buffer[0].toInt() and 0xFF) or ((buffer[1].toInt() and 0xFF) shl 8)
            if (n == 0 || n > RadioProtocol.MAX_BODY) throw RadioException("The radio stream is out of step.")
            if (buffer.size < 2 + n) break
            out += buffer.copyOfRange(2, 2 + n)
            buffer = buffer.copyOfRange(2 + n, buffer.size)
        }
        return out
    }
}

/** What the host holds to open a session: its public key, the board's, and the pairing key. Never printed. */
class SessionCredentials(val hostPublic: ByteArray, val devicePublic: ByteArray, val key: ByteArray) {
    init {
        require(hostPublic.size == 32 && devicePublic.size == 32 && key.size == 32)
    }

    override fun toString() = "SessionCredentials()"
}

enum class CloseReason {
    /** The board does not hold this host's pairing: it restarted, or pairing was reset. The link can be reopened plain. */
    NotPaired,

    /** The board's proof or the host's did not verify. */
    BadProof,

    /** A frame that must not occur. */
    Protocol,

    /** The board ended the session. */
    Remote,

    /** This side closed it. */
    Local,
}

/**
 * One session over a byte link: plain when no [credentials] are given (the board allows `info` and the start of pairing), otherwise
 * the authenticated, encrypted session. Pure logic: the caller moves bytes ([onBytes] in, [output] out), so it is tested without a
 * radio. Calls into the listener happen on the caller's thread.
 */
class RadioChannel(
    private val credentials: SessionCredentials?,
    private val output: (ByteArray) -> Unit,
    private val listener: Listener,
    private val random: SecureRandom = SecureRandom(),
) {
    interface Listener {
        /** The link is usable: [secure] says whether the session was authenticated. */
        fun onOpen(secure: Boolean)
        fun onLine(line: String)
        fun onClosed(reason: CloseReason, message: String)
    }

    private enum class State { New, AwaitChallenge, AwaitSession, Plain, Secure, Closed }

    private var state = State.New
    private val frames = FrameReader()
    private var clientNonce = ByteArray(16)
    private var sealer: RadioCrypto.Sealer? = null
    private var opener: RadioCrypto.Opener? = null

    val isSecure: Boolean
        @Synchronized get() = state == State.Secure
    val isOpen: Boolean
        @Synchronized get() = state == State.Plain || state == State.Secure

    @Synchronized
    fun start() {
        check(state == State.New) { "Already started." }
        val c = credentials
        if (c == null) {
            state = State.Plain
            listener.onOpen(false)
            return
        }
        random.nextBytes(clientNonce)
        state = State.AwaitChallenge
        output(RadioProtocol.wire(byteArrayOf(RadioProtocol.FRAME_HELLO.toByte()) + c.hostPublic + clientNonce))
    }

    @Synchronized
    fun onBytes(bytes: ByteArray, count: Int = bytes.size) {
        if (state == State.Closed) return
        try {
            for (body in frames.push(bytes, count)) {
                if (state == State.Closed) return
                handle(body)
            }
        } catch (error: RadioException) {
            close(CloseReason.Protocol, error.message.orEmpty())
        }
    }

    @Synchronized
    fun writeLine(line: String) {
        val data = line.toByteArray(Charsets.UTF_8)
        val body = when (state) {
            State.Secure -> sealer!!.seal(data)
            State.Plain -> {
                if (1 + data.size > RadioProtocol.MAX_BODY) throw RadioException("The line is too long for a radio frame.")
                byteArrayOf(RadioProtocol.FRAME_PLAIN.toByte()) + data
            }
            else -> throw RadioException("The radio link is not open.")
        }
        output(RadioProtocol.wire(body))
    }

    /** The link went away or was closed from this side. Reports once. */
    @Synchronized
    fun close(reason: CloseReason = CloseReason.Local, message: String = "Closed.") {
        if (state == State.Closed) return
        state = State.Closed
        sealer = null
        opener = null
        listener.onClosed(reason, message)
    }

    private fun handle(body: ByteArray) {
        val type = body[0].toInt() and 0xFF
        if (type == RadioProtocol.FRAME_REJECT && state != State.Plain) {
            val why = if (body.size > 1) body[1].toInt() else 0
            when {
                state == State.AwaitChallenge && why == RadioProtocol.REJECT_NOT_PAIRED ->
                    close(CloseReason.NotPaired, "The board does not know this tablet: it restarted, or pairing was reset.")
                why == RadioProtocol.REJECT_BAD_PROOF ->
                    close(CloseReason.BadProof, "The board did not accept this tablet's proof: its pairing is a different one.")
                else -> close(CloseReason.Remote, "The board closed the radio link.")
            }
            return
        }
        when (state) {
            State.AwaitChallenge -> onChallenge(body)
            State.AwaitSession -> {
                val line = open(body)
                state = State.Secure
                listener.onOpen(true)
                // The session_open event is the board's confirmation; it is not for the app.
                if (!line.contains("session_open")) listener.onLine(line)
            }
            State.Secure -> listener.onLine(open(body))
            State.Plain -> when (type) {
                RadioProtocol.FRAME_PLAIN -> listener.onLine(String(body, 1, body.size - 1, Charsets.UTF_8).trimEnd('\r', '\n'))
                RadioProtocol.FRAME_REJECT -> close(CloseReason.Remote, "The board closed the radio link.")
                else -> throw RadioException("The board sent a frame it must not.")
            }
            State.New, State.Closed -> Unit
        }
    }

    private fun open(body: ByteArray): String {
        if (body[0].toInt() != RadioProtocol.FRAME_DATA) {
            // Anything else on a secure link, plaintext included, is an attack or a broken board.
            throw RadioException("The board sent a frame it must not.")
        }
        return String(opener!!.open(body), Charsets.UTF_8).trimEnd('\r', '\n')
    }

    private fun onChallenge(body: ByteArray) {
        val c = credentials!!
        if (body.size != 49 || body[0].toInt() != RadioProtocol.FRAME_CHALLENGE) throw RadioException("The board sent no challenge.")
        val deviceNonce = body.copyOfRange(1, 17)
        val want = RadioCrypto.handshakeProof(c.key, true, c.hostPublic, c.devicePublic, clientNonce, deviceNonce)
        if (!RadioCrypto.same(want, body.copyOfRange(17, 49))) {
            close(CloseReason.BadProof, "The radio peer could not prove it is the paired board.")
            return
        }
        val proof = RadioCrypto.handshakeProof(c.key, false, c.hostPublic, c.devicePublic, clientNonce, deviceNonce)
        val keys = RadioCrypto.sessionKeys(c.key, clientNonce, deviceNonce)
        sealer = RadioCrypto.Sealer(keys.clientToDevice)
        opener = RadioCrypto.Opener(keys.deviceToClient)
        state = State.AwaitSession
        output(RadioProtocol.wire(byteArrayOf(RadioProtocol.FRAME_AUTH.toByte()) + proof))
    }
}
