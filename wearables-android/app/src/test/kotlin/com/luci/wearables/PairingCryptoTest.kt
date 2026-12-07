package com.luci.wearables

import com.luci.wearables.protocol.CommandLines
import com.luci.wearables.protocol.Hex
import com.luci.wearables.protocol.PairingCrypto
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class PairingCryptoTest {
    private val v = Vectors.json
    private fun hex(name: String, size: Int) = Hex.decode(v.getString(name), size)

    @Test fun publicKeysMatchVectors() {
        assertEquals(v.getString("host_pub"), Hex.encode(PairingCrypto.publicKey(hex("host_priv", 32))))
        assertEquals(v.getString("device_pub"), Hex.encode(PairingCrypto.publicKey(hex("device_priv", 32))))
    }

    @Test fun sharedSecretAndKeyMatchVectors() {
        val shared = PairingCrypto.sharedSecret(hex("host_priv", 32), hex("device_pub", 32))
        assertEquals(v.getString("shared"), Hex.encode(shared))
        val fromDevice = PairingCrypto.sharedSecret(hex("device_priv", 32), hex("host_pub", 32))
        assertEquals(Hex.encode(shared), Hex.encode(fromDevice))
        val key = PairingCrypto.deriveKey(shared, hex("host_pub", 32), hex("device_pub", 32))
        assertEquals(v.getString("key"), Hex.encode(key))
    }

    @Test fun comparisonCodeMatchesVector() {
        assertEquals(v.getString("code"), PairingCrypto.comparisonCode(hex("host_pub", 32), hex("device_pub", 32)))
    }

    @Test fun signedSetStreamLineIsByteExact() {
        val line = CommandLines.build(
            7, "set_stream", CommandLines.Args.setStream(true, 10),
            CommandLines.Auth(hex("key", 32), hex("host_pub", 32), hex("nonce", 16)),
        )
        assertEquals(v.getString("set_stream_line"), line)
    }

    @Test fun lowOrderPeerKeyIsRefused() {
        assertThrows(IllegalArgumentException::class.java) { PairingCrypto.sharedSecret(hex("host_priv", 32), ByteArray(32)) }
    }

    @Test fun hexIsStrict() {
        assertThrows(IllegalArgumentException::class.java) { Hex.decode("AB", 1) }
        assertThrows(IllegalArgumentException::class.java) { Hex.decode("abc", 2) }
        assertEquals("00ff10", Hex.encode(Hex.decode("00ff10", 3)))
    }
}
