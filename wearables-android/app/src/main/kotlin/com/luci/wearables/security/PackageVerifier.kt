package com.luci.wearables.security

import android.annotation.SuppressLint
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.os.Build
import java.security.MessageDigest

/**
 * Caller/callee verification between apps on this device. Routers are identified by package name *and* the SHA-256 of
 * their signing certificate. The first verified pairing pins the certificate (trust on first use, confirmed by the owner);
 * a later mismatch — e.g. a different app installed under the same name — blocks the router until the owner re-pairs.
 */
class PackageVerifier(private val packageManager: PackageManager) {
    fun isInstalled(packageName: String): Boolean = info(packageName, 0) != null

    fun versionName(packageName: String): String? = info(packageName, 0)?.versionName

    /** Lowercase hex SHA-256 of each current signing certificate, or empty when the package is missing. */
    @SuppressLint("PackageManagerGetSignatures")
    @Suppress("DEPRECATION")
    fun signerDigests(packageName: String): Set<String> {
        val signatures = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val signing = info(packageName, PackageManager.GET_SIGNING_CERTIFICATES)?.signingInfo ?: return emptySet()
            signing.apkContentsSigners
        } else {
            info(packageName, PackageManager.GET_SIGNATURES)?.signatures
        } ?: return emptySet()
        return signatures.map { sha256(it.toByteArray()) }.toSet()
    }

    fun matchesPin(packageName: String, pin: String?): Boolean = pin != null && pin in signerDigests(packageName)

    @Suppress("DEPRECATION")
    private fun info(packageName: String, flags: Int): PackageInfo? = try {
        packageManager.getPackageInfo(packageName, flags)
    } catch (_: PackageManager.NameNotFoundException) {
        null
    }

    companion object {
        fun sha256(bytes: ByteArray): String =
            MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
    }
}
