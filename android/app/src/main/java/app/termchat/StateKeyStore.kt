package app.termchat

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import app.termchat.engine.StateWrapper
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

/**
 * ADR-070: the one object that knows Android Keystore. It exposes only the
 * fixed byte operations Rust asks for and reports every platform failure as
 * null; neither key bytes nor provider exceptions cross the FFI boundary.
 */
class StateKeyStore(context: Context) : StateWrapper {
    companion object {
        private const val STORE = "AndroidKeyStore"
        private const val ALIAS = "termchat.state.v1"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val IV_BYTES = 12
        private const val TAG_BITS = 128
        private const val PLAINTEXT_BYTES = 176
        private const val PAYLOAD_BYTES = 204
    }

    private val lock = Any()
    private val strongBox = context.packageManager
        .hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)

    override fun wrap(aad: ByteArray, plaintext: ByteArray): ByteArray? {
        if (plaintext.size != PLAINTEXT_BYTES) return null
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, key())
            cipher.updateAAD(aad)
            val body = try {
                cipher.doFinal(plaintext)
            } finally {
                plaintext.fill(0)
            }
            val iv = cipher.iv
            if (iv.size != IV_BYTES || body.size != PLAINTEXT_BYTES + TAG_BITS / 8) {
                null
            } else {
                iv + body
            }
        } catch (_: Exception) {
            null
        }
    }

    override fun unwrap(aad: ByteArray, payload: ByteArray): ByteArray? {
        if (payload.size != PAYLOAD_BYTES) return null
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            val iv = payload.copyOfRange(0, IV_BYTES)
            val body = payload.copyOfRange(IV_BYTES, payload.size)
            // Decryption never creates a key: a missing alias is a lost state.
            val key = existing() ?: return null
            cipher.init(Cipher.DECRYPT_MODE, key, javax.crypto.spec.GCMParameterSpec(TAG_BITS, iv))
            cipher.updateAAD(aad)
            val plain = cipher.doFinal(body)
            if (plain.size != PLAINTEXT_BYTES) {
                plain.fill(0)
                null
            } else {
                val out = plain.copyOf()
                plain.fill(0)
                out
            }
        } catch (_: Exception) {
            null
        }
    }

    override fun delete() {
        try {
            store().deleteEntry(ALIAS)
        } catch (_: Exception) {
            // Best effort by design: wiping the files must not depend on the provider.
        }
    }

    private fun store(): KeyStore = KeyStore.getInstance(STORE).apply { load(null) }

    private fun existing(): SecretKey? =
        (store().getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.secretKey

    private fun key(): SecretKey = synchronized(lock) { existing() ?: generateKey() }

    private fun generateKey(): SecretKey {
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE)
        fun spec(strongBox: Boolean): KeyGenParameterSpec {
            val builder = KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setUserAuthenticationRequired(false)
                .setRandomizedEncryptionRequired(true)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                builder.setIsStrongBoxBacked(strongBox)
            }
            return builder.build()
        }

        if (strongBox && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                generator.init(spec(true))
                return generator.generateKey()
            } catch (_: StrongBoxUnavailableException) {
                // StrongBox is optional hardware; TEE/Keystore2 is the documented fallback.
            }
        }
        generator.init(spec(false))
        return generator.generateKey()
    }
}
