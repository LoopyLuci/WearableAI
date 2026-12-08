package com.luci.wearables.fabric

import org.json.JSONException
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager

/** One HTTP exchange with a node. A seam so the pairing and report logic runs in JVM tests. */
interface FabricTransport {
    class Response(val status: Int, val body: String)

    /** `POST endpoint + path` with a JSON [body]. [pin] is the node certificate pin, or null to use the system's trust. */
    fun post(endpoint: String, pin: ByteArray?, path: String, bearer: String?, body: String): Response
}

/**
 * Trust in a node's own certificate: the SHA-256 of its public key, learned from the pairing link, replaces both the
 * chain and the host name checks. A different key is an error, never a prompt. Ported from ComputeFabric's PinnedTls.
 */
object FabricPinnedTls {
    fun pinOf(certificate: X509Certificate): ByteArray = MessageDigest.getInstance("SHA-256").digest(certificate.publicKey.encoded)

    class Pinned(private val pin: ByteArray) : X509TrustManager {
        init {
            require(pin.size == 32) { "A pin is 32 bytes." }
        }

        override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
            throw CertificateException("This app is not a server.")
        }

        override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
            val leaf = chain?.firstOrNull() ?: throw CertificateException("The node sent no certificate.")
            if (!MessageDigest.isEqual(pinOf(leaf), pin)) {
                throw CertificateException("This is not the node that was paired: its certificate changed. Pair again to trust it.")
            }
            leaf.checkValidity()
        }

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }

    val AnyHost = HostnameVerifier { _, _ -> true }
}

/** HTTPS only, no redirects, bounded timeouts. */
class HttpsFabricTransport : FabricTransport {
    override fun post(endpoint: String, pin: ByteArray?, path: String, bearer: String?, body: String): FabricTransport.Response {
        require(path.startsWith("/api/v1/") && !path.contains("..")) { "The API path is invalid." }
        val base = validateHttpsEndpoint(endpoint)
        val connection = URL("$base$path").openConnection() as HttpURLConnection
        try {
            if (connection is HttpsURLConnection && pin != null) {
                val context = SSLContext.getInstance("TLS")
                context.init(null, arrayOf(FabricPinnedTls.Pinned(pin)), SecureRandom())
                connection.sslSocketFactory = context.socketFactory
                connection.hostnameVerifier = FabricPinnedTls.AnyHost
            }
            connection.requestMethod = "POST"
            connection.connectTimeout = 8_000
            connection.readTimeout = 30_000
            connection.instanceFollowRedirects = false
            connection.useCaches = false
            connection.doOutput = true
            connection.setRequestProperty("Accept", "application/json")
            connection.setRequestProperty("Content-Type", "application/json")
            bearer?.let { connection.setRequestProperty("Authorization", "Bearer $it") }
            connection.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
            val status = connection.responseCode
            val stream = if (status in 200..299) connection.inputStream else connection.errorStream
            val text = stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() }.orEmpty()
            return FabricTransport.Response(status, text)
        } finally {
            connection.disconnect()
        }
    }
}

/** Decode a node reply: the `result` of an `ok` envelope, or a [FabricException] carrying the node's error. */
fun interpretFabricReply(response: FabricTransport.Response): Any {
    val envelope = try {
        JSONObject(response.body)
    } catch (e: JSONException) {
        throw IOException("The node returned an invalid JSON response (HTTP ${response.status}).", e)
    }
    if (response.status !in 200..299 || !envelope.optBoolean("ok")) {
        val detail = envelope.optJSONObject("error")
        val code = detail?.optString("code")?.takeIf(String::isNotBlank)
        val message = detail?.optString("message")?.takeIf(String::isNotBlank)
        throw FabricException(message ?: "The node returned HTTP ${response.status}.", code, response.status)
    }
    return envelope.get("result")
}
