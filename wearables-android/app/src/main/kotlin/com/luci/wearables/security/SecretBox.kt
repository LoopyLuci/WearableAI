package com.luci.wearables.security

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Seals small secrets (pairing keys, router API keys). Production uses the Android Keystore; tests use [Plain]. */
interface SecretBox {
    fun seal(plain: ByteArray): String
    fun open(sealed: String): ByteArray

    /** For JVM tests only. */
    object Plain : SecretBox {
        override fun seal(plain: ByteArray): String = java.util.Base64.getEncoder().encodeToString(plain)
        override fun open(sealed: String): ByteArray = java.util.Base64.getDecoder().decode(sealed)
    }
}

/**
 * AES-256-GCM with a non-exportable key in the Android Keystore (hardware-backed where the device has it). The key never
 * leaves the Keystore, so a copied preferences file is useless on another device.
 */
class KeystoreSecretBox(private val alias: String = "wearables.secrets.v1") : SecretBox {
    private fun key(): SecretKey {
        val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
        (store.getKey(alias, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
        generator.init(
            KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }

    override fun seal(plain: ByteArray): String {
        val cipher = Cipher.getInstance(TRANSFORM)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val iv = cipher.iv
        val body = cipher.doFinal(plain)
        return Base64.encodeToString(byteArrayOf(iv.size.toByte()) + iv + body, Base64.NO_WRAP)
    }

    override fun open(sealed: String): ByteArray {
        val raw = Base64.decode(sealed, Base64.NO_WRAP)
        val ivSize = raw[0].toInt()
        require(ivSize in 12..16 && raw.size > 1 + ivSize)
        val cipher = Cipher.getInstance(TRANSFORM)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, raw, 1, ivSize))
        return cipher.doFinal(raw, 1 + ivSize, raw.size - 1 - ivSize)
    }

    private companion object {
        const val PROVIDER = "AndroidKeyStore"
        const val TRANSFORM = "AES/GCM/NoPadding"
    }
}
