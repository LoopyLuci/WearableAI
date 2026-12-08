package com.luci.wearables.fabric

import com.luci.wearables.protocol.Hex
import org.json.JSONObject
import java.io.IOException
import java.security.MessageDigest

/**
 * Pair this app as a ComputeFabric client from a pairing link (the redeem step of the ComputeFabric phone app's
 * PairingFlow.withQr). Each address in the link is tried, pinned ones first; the first to answer decides: a node that
 * answers with an error means the link is wrong, used or expired, and another address will not help.
 */
class FabricPairing(
    private val store: FabricStore,
    private val deviceName: String,
    private val transport: FabricTransport = HttpsFabricTransport(),
) {
    fun pair(invite: FabricInvite): FabricLink {
        var last: Exception? = null
        for (endpoint in invite.allEndpoints) {
            val pin = if (endpoint in invite.endpoints) invite.pin else null
            try {
                val response = transport.post(endpoint, pin, "/api/v1/clients/pair", null, redeemBody(invite, pin).toString())
                val reply = interpretFabricReply(response) as? JSONObject ?: throw IOException("The node sent an unexpected pairing reply.")
                return link(reply, invite)
            } catch (e: FabricException) {
                throw FabricException(e.message ?: "The node refused this pairing code.", e.code, e.status, e)
            } catch (e: IOException) {
                last = e
            }
        }
        throw FabricException("No address in the pairing code could be reached. Is this phone on the node's network? ${last?.message.orEmpty()}".trim(), cause = last)
    }

    private fun redeemBody(invite: FabricInvite, pin: ByteArray?): JSONObject {
        val publicKey = store.publicKey()
        val proof = store.sign(proofMessage(invite.invite, pin, publicKey))
        val device = JSONObject().put("name", deviceName).put("kind", "phone").put("platform", "android").put("public_key", Hex.encode(publicKey))
        return JSONObject().put("secret", invite.secret).put("device", device).put("proof", Hex.encode(proof)).put("invite", invite.invite)
    }

    private fun link(reply: JSONObject, invite: FabricInvite): FabricLink {
        if (reply.optString("status") != "paired") throw FabricException("The node did not pair this phone: ${reply.optString("status")}.")
        val token = reply.optString("token").takeIf(String::isNotEmpty) ?: throw FabricException("The node paired but sent no token.")
        val replyPin = reply.optString("pin").takeIf(String::isNotEmpty)
        if (invite.pin != null && replyPin != null && !MessageDigest.isEqual(FabricInvite.base64Url(replyPin), invite.pin)) {
            throw FabricException("The node reports a different certificate than the one this phone trusted. Nothing was saved.")
        }
        val node = reply.optJSONObject("node")
        val link = FabricLink(
            nodeId = node?.optString("id").orEmpty().ifEmpty { reply.optString("token_id") },
            nodeName = node?.optString("name").orEmpty().ifEmpty { invite.nodeName }.ifEmpty { "Node" },
            endpoints = invite.endpoints, pin = invite.pin, publicEndpoints = invite.publicEndpoints,
            token = token, tokenId = reply.optString("token_id"), role = reply.optString("role", "viewer"),
        )
        store.saveLink(link)
        return link
    }

    companion object {
        private val PROOF_DOMAIN = "ComputeFabric client pairing proof v1\u0000".toByteArray(Charsets.UTF_8)

        /** What the device signs to redeem an invite: a domain, the invite id, a zero byte, the pin it saw and its own key. */
        fun proofMessage(inviteId: String, pin: ByteArray?, publicKey: ByteArray): ByteArray {
            val seen = pin ?: ByteArray(32)
            require(seen.size == 32 && publicKey.size == 32) { "A pin and a public key are 32 bytes." }
            return PROOF_DOMAIN + inviteId.toByteArray(Charsets.UTF_8) + byteArrayOf(0) + seen + publicKey
        }
    }
}
