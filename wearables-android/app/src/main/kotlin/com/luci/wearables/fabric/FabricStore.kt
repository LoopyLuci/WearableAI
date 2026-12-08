package com.luci.wearables.fabric

import com.luci.wearables.protocol.Hex
import com.luci.wearables.security.KeyValueStore
import com.luci.wearables.security.SecretBox
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.json.JSONArray
import org.json.JSONObject
import java.security.SecureRandom

/** The node this app is paired with as a ComputeFabric client. The token is a secret: it is stored sealed and never shown. */
class FabricLink(
    val nodeId: String,
    val nodeName: String,
    val endpoints: List<String>,
    val pin: ByteArray?,
    val publicEndpoints: List<String>,
    val token: String,
    val tokenId: String,
    val role: String,
) {
    val allEndpoints: List<String> get() = endpoints + publicEndpoints

    fun toJson(): String = JSONObject()
        .put("node_id", nodeId).put("node_name", nodeName)
        .put("endpoints", JSONArray(endpoints)).put("public_endpoints", JSONArray(publicEndpoints))
        .put("pin", pin?.let(FabricInvite::base64Url))
        .put("token", token).put("token_id", tokenId).put("role", role)
        .toString()

    companion object {
        fun fromJson(text: String): FabricLink {
            val o = JSONObject(text)
            fun list(key: String) = o.optJSONArray(key)?.let { a -> (0 until a.length()).map { a.getString(it) } } ?: emptyList()
            return FabricLink(
                o.getString("node_id"), o.optString("node_name"), list("endpoints"),
                o.optString("pin").takeIf { it.isNotEmpty() }?.let(FabricInvite::base64Url), list("public_endpoints"),
                o.getString("token"), o.optString("token_id"), o.optString("role", "viewer"),
            )
        }
    }
}

/**
 * This app's identity toward ComputeFabric nodes (an Ed25519 key, made on first use and sealed) and the saved link.
 * Separate from the board's X25519 host identity in DevicePairingStore.
 */
class FabricStore(private val store: KeyValueStore, private val box: SecretBox) {
    private val lock = Any()

    private fun key(): Ed25519PrivateKeyParameters = synchronized(lock) {
        val seed = store.get(IDENTITY)?.let { runCatching { box.open(it) }.getOrNull() }?.takeIf { it.size == 32 }
            ?: ByteArray(32).also {
                SecureRandom().nextBytes(it)
                store.put(IDENTITY, box.seal(it))
            }
        Ed25519PrivateKeyParameters(seed, 0)
    }

    fun publicKey(): ByteArray = key().generatePublicKey().encoded

    fun sign(message: ByteArray): ByteArray {
        val signer = Ed25519Signer()
        signer.init(true, key())
        signer.update(message, 0, message.size)
        return signer.generateSignature()
    }

    /** A stable id for this phone's boards in reports: derived from the public key, so it names no person or place. */
    fun deviceId(): String = "arp2040-" + Hex.encode(publicKey()).take(8)

    fun link(): FabricLink? = synchronized(lock) {
        store.get(LINK)?.let { runCatching { FabricLink.fromJson(String(box.open(it), Charsets.UTF_8)) }.getOrNull() }
    }

    fun saveLink(link: FabricLink) = synchronized(lock) { store.put(LINK, box.seal(link.toJson().toByteArray(Charsets.UTF_8))) }

    /** Forget the node. The node's own token record stays until an admin revokes it there. */
    fun forgetLink() = synchronized(lock) { store.put(LINK, null) }

    private companion object {
        const val IDENTITY = "fabric_identity"
        const val LINK = "fabric_link"
    }
}
