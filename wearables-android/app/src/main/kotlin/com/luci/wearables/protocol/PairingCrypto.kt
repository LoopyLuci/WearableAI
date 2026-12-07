package com.luci.wearables.protocol

import org.bouncycastle.crypto.digests.Blake2bDigest
import org.bouncycastle.math.ec.rfc7748.X25519
import java.security.MessageDigest
import java.security.SecureRandom

/**
 * The v1 pairing and command-MAC primitives (command-protocol.md, "Authentication"). Reviewed implementations only:
 * BouncyCastle's RFC 7748 X25519 and BLAKE2b. The derivations match the firmware (Monocypher), the Python reference and
 * Studio (Rust); the shared vectors in arp-2040/tests/vectors/command_protocol_v1.json are checked by the unit tests.
 */
object PairingCrypto {
    private val PAIR_KEY_LABEL = "arp2040-pair-v1".toByteArray(Charsets.US_ASCII)
    private val PAIR_CODE_LABEL = "arp2040-pair-code-v1".toByteArray(Charsets.US_ASCII)
    private val CMD_MAC_LABEL = "arp2040-cmd-v1\n".toByteArray(Charsets.US_ASCII)
    const val KEY_SIZE = 32

    fun generatePrivateKey(random: SecureRandom = SecureRandom()): ByteArray =
        ByteArray(KEY_SIZE).also { X25519.generatePrivateKey(random, it) }

    fun publicKey(privateKey: ByteArray): ByteArray {
        require(privateKey.size == KEY_SIZE)
        return ByteArray(KEY_SIZE).also { X25519.generatePublicKey(privateKey, 0, it, 0) }
    }

    /** X25519 shared secret; throws when the peer key is low-order (all-zero result), which the firmware also refuses. */
    fun sharedSecret(privateKey: ByteArray, peerPublic: ByteArray): ByteArray {
        require(privateKey.size == KEY_SIZE && peerPublic.size == KEY_SIZE)
        val shared = ByteArray(KEY_SIZE)
        require(X25519.calculateAgreement(privateKey, 0, peerPublic, 0, shared, 0)) { "The device offered an invalid public key." }
        return shared
    }

    /** `K = BLAKE2b-256(key = shared, "arp2040-pair-v1" ‖ host_pub ‖ device_pub)`. */
    fun deriveKey(shared: ByteArray, hostPub: ByteArray, devicePub: ByteArray): ByteArray =
        keyedBlake2b(shared, PAIR_KEY_LABEL, hostPub, devicePub)

    /** `BLAKE2b-256("arp2040-pair-code-v1" ‖ host_pub ‖ device_pub)[0..4]` big-endian mod 10^6, zero-padded to 6 digits. */
    fun comparisonCode(hostPub: ByteArray, devicePub: ByteArray): String {
        val digest = Blake2bDigest(256)
        listOf(PAIR_CODE_LABEL, hostPub, devicePub).forEach { digest.update(it, 0, it.size) }
        val out = ByteArray(32).also { digest.doFinal(it, 0) }
        val value = ((out[0].toLong() and 0xFF) shl 24) or ((out[1].toLong() and 0xFF) shl 16) or
            ((out[2].toLong() and 0xFF) shl 8) or (out[3].toLong() and 0xFF)
        return (value % 1_000_000).toString().padStart(6, '0')
    }

    /** `mac = BLAKE2b-256(key = K, "arp2040-cmd-v1\n" ‖ prefix)`. */
    fun commandMac(key: ByteArray, prefix: String): ByteArray =
        keyedBlake2b(key, CMD_MAC_LABEL, prefix.toByteArray(Charsets.UTF_8))

    fun constantTimeEquals(a: String, b: String): Boolean =
        MessageDigest.isEqual(a.toByteArray(Charsets.UTF_8), b.toByteArray(Charsets.UTF_8))

    private fun keyedBlake2b(key: ByteArray, vararg parts: ByteArray): ByteArray {
        val digest = Blake2bDigest(key, 32, null, null)
        parts.forEach { digest.update(it, 0, it.size) }
        return ByteArray(32).also { digest.doFinal(it, 0) }
    }
}
