package com.luci.wearables.fabric

import java.net.URI
import java.net.URLDecoder
import java.util.Base64

/** A refused invite, with a message a person can read. */
class FabricException(message: String, val code: String? = null, val status: Int = 0, cause: Throwable? = null) : Exception(message, cause)

/**
 * What a ComputeFabric pairing link tells this app: `cfpair://v1?i=...&s=...&k=...&n=...&e=...&p=...`. Ported from the
 * ComputeFabric phone app's Pairing.kt (QR and link flow only; the typed-code flow is not offered here).
 *
 * [pin] is the SHA-256 of the node certificate's public key, set when [endpoints] use the node's own TLS listener.
 * [publicEndpoints] use a certificate the system already trusts, so they carry no pin.
 */
class FabricInvite(
    val invite: String,
    val secret: String,
    val pin: ByteArray?,
    val nodeName: String,
    val endpoints: List<String>,
    val publicEndpoints: List<String>,
) {
    /** Every address to try, the pinned ones first. */
    val allEndpoints: List<String> get() = endpoints + publicEndpoints

    companion object {
        private val LINK = Regex("cfpair://v1\\?[^\\s\"'<>]+")

        /** The link inside pasted text (a whole chat line is fine), trailing punctuation dropped; null when none. */
        fun findLink(text: String?): String? = text?.let { LINK.find(it)?.value?.trimEnd('.', ',', ';', ')', ']') }

        fun fromPasted(text: String?): FabricInvite {
            val link = findLink(text) ?: throw FabricException(
                if (text.isNullOrBlank()) "There is nothing to paste. Copy the pairing link (it starts with cfpair://) first."
                else "That text has no ComputeFabric pairing link in it. The link starts with cfpair://.",
            )
            return parse(link)
        }

        fun parse(text: String): FabricInvite {
            val uri = text.trim()
            if (!uri.startsWith("cfpair://v1?")) throw FabricException("This is not a ComputeFabric pairing code.")
            if (uri.length > 2000) throw FabricException("This pairing code is too long to be one of ours.")
            val params = try {
                query(uri.substringAfter('?'))
            } catch (e: IllegalArgumentException) {
                throw FabricException("This pairing code is damaged.", cause = e)
            }
            fun one(key: String) = params.filter { it.first == key }.map { it.second }
            val invite = one("i").singleOrNull().orEmpty()
            if (!invite.matches(Regex("[0-9a-f]{16}"))) throw FabricException("This pairing code has no valid invite.")
            val secret = one("s").singleOrNull().orEmpty()
            if (!secret.matches(Regex("[A-Za-z0-9_-]{20,64}"))) throw FabricException("This pairing code has no valid secret.")
            val pin = one("k").singleOrNull()?.let {
                val bytes = try {
                    base64Url(it)
                } catch (e: IllegalArgumentException) {
                    throw FabricException("This pairing code has a damaged node fingerprint.", cause = e)
                }
                if (bytes.size != 32) throw FabricException("This pairing code has a damaged node fingerprint.")
                bytes
            }
            val endpoints = one("e").map(::endpoint)
            val publicEndpoints = one("p").map(::endpoint)
            if (endpoints.isNotEmpty() && pin == null) {
                throw FabricException("This pairing code names an address but not the node's fingerprint, so it cannot be trusted.")
            }
            if (endpoints.isEmpty() && publicEndpoints.isEmpty()) throw FabricException("This pairing code names no address.")
            if (endpoints.size + publicEndpoints.size > 16) throw FabricException("This pairing code names too many addresses.")
            val name = one("n").singleOrNull().orEmpty().take(64).filterNot { it.isISOControl() }
            return FabricInvite(invite, secret, pin, name, endpoints, publicEndpoints)
        }

        private fun endpoint(raw: String): String {
            val value = raw.trim().trimEnd('/')
            if (!value.startsWith("https://") || value.length > 200 || value.any { it.isWhitespace() || it.isISOControl() }) {
                throw FabricException("This pairing code names an address that is not a plain https address.")
            }
            return try {
                validateHttpsEndpoint(value)
            } catch (e: IllegalArgumentException) {
                throw FabricException("This pairing code names an address that is not usable.", cause = e)
            }
        }

        fun base64Url(text: String): ByteArray = Base64.getUrlDecoder().decode(text.trimEnd('='))

        fun base64Url(bytes: ByteArray): String = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)

        private fun query(text: String): List<Pair<String, String>> =
            text.split('&').filter { it.isNotEmpty() }.map {
                val eq = it.indexOf('=')
                val key = if (eq < 0) it else it.substring(0, eq)
                val value = if (eq < 0) "" else it.substring(eq + 1)
                URLDecoder.decode(key, "UTF-8") to URLDecoder.decode(value.replace("+", "%2B"), "UTF-8")
            }
    }
}

/** An https address for a node, without a path, credentials, a query or a fragment. Trailing slashes go. */
fun validateHttpsEndpoint(server: String): String {
    val parsed = try {
        URI(server.trim().trimEnd('/'))
    } catch (e: java.net.URISyntaxException) {
        throw IllegalArgumentException("Enter a valid HTTPS node address.", e)
    }
    require(
        parsed.scheme.equals("https", ignoreCase = true) &&
            !parsed.host.isNullOrBlank() &&
            parsed.userInfo == null &&
            parsed.query == null &&
            parsed.fragment == null &&
            parsed.path.isNullOrEmpty(),
    ) { "Use an HTTPS node address such as https://192.168.1.20:8443, without credentials or a path." }
    return parsed.toASCIIString().trimEnd('/')
}
