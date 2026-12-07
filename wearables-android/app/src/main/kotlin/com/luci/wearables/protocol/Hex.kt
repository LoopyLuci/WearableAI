package com.luci.wearables.protocol

object Hex {
    private const val DIGITS = "0123456789abcdef"

    fun encode(bytes: ByteArray): String {
        val out = CharArray(bytes.size * 2)
        bytes.forEachIndexed { index, byte ->
            val value = byte.toInt() and 0xFF
            out[index * 2] = DIGITS[value ushr 4]
            out[index * 2 + 1] = DIGITS[value and 0x0F]
        }
        return String(out)
    }

    /** Strict: exactly [size] bytes of lowercase hex, as the firmware writes and expects. */
    fun decode(text: String, size: Int): ByteArray {
        require(text.length == size * 2) { "Expected ${size * 2} hex characters." }
        return ByteArray(size) { index ->
            val high = DIGITS.indexOf(text[index * 2])
            val low = DIGITS.indexOf(text[index * 2 + 1])
            require(high >= 0 && low >= 0) { "Expected lowercase hex." }
            ((high shl 4) or low).toByte()
        }
    }
}
