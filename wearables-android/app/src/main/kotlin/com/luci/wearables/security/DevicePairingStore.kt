package com.luci.wearables.security

import com.luci.wearables.protocol.PairingCrypto
import com.luci.wearables.protocol.PairingKeys

/** One X25519 host identity per installation and one sealed pairing key per board identity (`device_pub`). */
class DevicePairingStore(
    private val store: KeyValueStore,
    private val box: SecretBox,
    private val clock: () -> Long = System::currentTimeMillis,
) : PairingKeys {
    private val lock = Any()

    override fun hostPrivateKey(): ByteArray = synchronized(lock) {
        store.get(IDENTITY)?.let { sealed ->
            runCatching { box.open(sealed) }.getOrNull()?.takeIf { it.size == 32 }?.let { return it }
        }
        val created = PairingCrypto.generatePrivateKey()
        store.put(IDENTITY, box.seal(created))
        created
    }

    override fun keyFor(devicePub: String): ByteArray? =
        store.get(PAIR_PREFIX + devicePub)?.let { runCatching { box.open(it) }.getOrNull() }?.takeIf { it.size == 32 }

    override fun save(devicePub: String, key: ByteArray) {
        require(key.size == 32)
        store.put(PAIR_PREFIX + devicePub, box.seal(key))
        store.put(TIME_PREFIX + devicePub, clock().toString())
    }

    override fun forget(devicePub: String) {
        store.put(PAIR_PREFIX + devicePub, null)
        store.put(TIME_PREFIX + devicePub, null)
    }

    /** Which board identity (`device_pub`) sits at a Bluetooth address, so a link to it can open as the encrypted session. */
    fun radioBoard(address: String): String? = store.get(RADIO_PREFIX + address)

    fun rememberRadioBoard(address: String, devicePub: String) = store.put(RADIO_PREFIX + address, devicePub)

    fun forgetRadioBoard(address: String) = store.put(RADIO_PREFIX + address, null)

    data class Summary(val devicePub: String, val pairedAtMs: Long)

    fun pairings(): List<Summary> = store.keys().filter { it.startsWith(PAIR_PREFIX) }.map { key ->
        val pub = key.removePrefix(PAIR_PREFIX)
        Summary(pub, store.get(TIME_PREFIX + pub)?.toLongOrNull() ?: 0L)
    }.sortedByDescending { it.pairedAtMs }

    /** A fresh host identity: every board must be paired again. */
    fun rotateIdentity() = synchronized(lock) {
        store.keys().filter { it.startsWith(PAIR_PREFIX) || it.startsWith(TIME_PREFIX) || it.startsWith(RADIO_PREFIX) }.forEach { store.put(it, null) }
        store.put(IDENTITY, null)
    }

    private companion object {
        const val IDENTITY = "host_identity"
        const val PAIR_PREFIX = "pair."
        const val TIME_PREFIX = "paired_at."
        const val RADIO_PREFIX = "radio."
    }
}
