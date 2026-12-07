package com.luci.wearables.protocol

/**
 * Builds v1 command lines byte-for-byte as Studio and the Python reference do. The MAC covers every byte before
 * `,"mac":"`, so the member order and compact formatting here are part of the contract. [argsJson] must be a compact JSON
 * object built by [Args]; host text is never interpolated.
 */
object CommandLines {
    const val MAX_LINE_BYTES = 512
    val STREAM_RATES = listOf(5, 10, 20, 50)

    /** Operations that need no pairing key. */
    val UNAUTHENTICATED = setOf("ping", "info", "status", "challenge", "pair_cancel", "reset_pairings", "pair_begin", "reset_confirm", "cal_get")

    class Auth(val key: ByteArray, val hostPub: ByteArray, val nonce: ByteArray) {
        init {
            require(key.size == 32 && hostPub.size == 32 && nonce.size == 16)
        }
    }

    fun build(id: Int, op: String, argsJson: String? = null, auth: Auth? = null): String {
        require(id in 1..Int.MAX_VALUE) { "Command ids are 1..2^31-1." }
        require(OP.matches(op)) { "Unknown operation shape." }
        val prefix = StringBuilder(160).append("{\"v\":1,\"id\":").append(id).append(",\"op\":\"").append(op).append('"')
        if (argsJson != null) prefix.append(",\"args\":").append(argsJson)
        val line = if (auth == null) {
            prefix.append('}').toString()
        } else {
            prefix.append(",\"host\":\"").append(Hex.encode(auth.hostPub))
                .append("\",\"nonce\":\"").append(Hex.encode(auth.nonce)).append('"')
            val text = prefix.toString()
            "$text,\"mac\":\"${Hex.encode(PairingCrypto.commandMac(auth.key, text))}\"}"
        }
        require(line.toByteArray(Charsets.UTF_8).size <= MAX_LINE_BYTES) { "Command line is too long." }
        return line
    }

    object Args {
        fun pairBegin(hostPub: ByteArray) = "{\"host_pub\":\"${Hex.encode(hostPub)}\"}"
        fun setStream(enabled: Boolean, rateHz: Int): String {
            require(rateHz in STREAM_RATES) { "Sample rate must be 5, 10, 20 or 50 Hz." }
            return "{\"enabled\":$enabled,\"rate_hz\":$rateHz}"
        }
        fun resetConfirm(resetNonce: ByteArray) = "{\"reset_nonce\":\"${Hex.encode(resetNonce)}\"}"
        fun confirmMode(mode: ConfirmMode) = "{\"mode\":\"${mode.wire}\"}"
    }

    private val OP = Regex("[a-z_]{2,24}")
}

enum class ConfirmMode(val wire: String) {
    Host("host"),
    FaceDown("face_down");

    companion object {
        fun fromWire(value: String?): ConfirmMode? = entries.firstOrNull { it.wire == value }
    }
}
