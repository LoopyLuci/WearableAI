package com.luci.wearables.ui

import java.net.URI
import java.net.URLDecoder

/** A parsed `wearableai://open/<screen>[?device=<id>]` link. Unknown screens fall back to the home screen. */
data class DeepLink(val destination: Destination, val deviceId: String?) {
    companion object {
        const val SCHEME = "wearableai"
        const val HOST = "open"

        /** Returns null when [uri] is not a wearableai://open link at all. */
        fun parse(uri: String?): DeepLink? {
            if (uri.isNullOrBlank()) return null
            val parsed = try {
                URI(uri.trim())
            } catch (_: Exception) {
                return null
            }
            if (!SCHEME.equals(parsed.scheme, ignoreCase = true) || !HOST.equals(parsed.host, ignoreCase = true)) return null
            val screen = parsed.path.orEmpty().trim('/').substringBefore('/').lowercase()
            val destination = Destination.entries.firstOrNull { it.name.lowercase() == screen } ?: Destination.Device
            val device = parsed.rawQuery.orEmpty().split('&')
                .map { it.split('=', limit = 2) }
                .firstOrNull { it[0] == "device" && it.size == 2 && it[1].isNotEmpty() }
                ?.let { URLDecoder.decode(it[1], "UTF-8") }
            return DeepLink(destination, device)
        }
    }
}
