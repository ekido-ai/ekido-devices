package xyz.ekido.app

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** What the app remembers. The device's key is stored encrypted, with a key that never leaves the phone's own Keystore. */
class Store(context: Context) {
    private val prefs = context.getSharedPreferences("ekido", Context.MODE_PRIVATE)

    var deviceId: String?
        get() = prefs.getString("device", null)
        set(value) = prefs.edit().putString("device", value).apply()

    var paused: Boolean
        get() = prefs.getBoolean("paused", false)
        set(value) = prefs.edit().putBoolean("paused", value).apply()

    /** Seconds to add to this phone's clock to get the server's. */
    var clockOffset: Long
        get() = prefs.getLong("clock", 0)
        set(value) = prefs.edit().putLong("clock", value).apply()

    fun seed(): ByteArray {
        prefs.getString("seed", null)?.let { return decrypt(Base64.decode(it, Base64.NO_WRAP)) }
        val seed = checkNotNull(Core.newSeed()) { "no random numbers" }
        prefs.edit().putString("seed", Base64.encodeToString(encrypt(seed), Base64.NO_WRAP)).commit()
        return seed
    }

    private fun wrappingKey(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply { init(spec) }.generateKey()
    }

    private fun encrypt(plain: ByteArray): ByteArray {
        val cipher = Cipher.getInstance(CIPHER).apply { init(Cipher.ENCRYPT_MODE, wrappingKey()) }
        return cipher.iv + cipher.doFinal(plain)
    }

    private fun decrypt(sealed: ByteArray): ByteArray {
        val cipher = Cipher.getInstance(CIPHER)
        cipher.init(Cipher.DECRYPT_MODE, wrappingKey(), GCMParameterSpec(128, sealed, 0, IV))
        return cipher.doFinal(sealed, IV, sealed.size - IV)
    }

    private companion object {
        const val ALIAS = "ekido-device-key"
        const val CIPHER = "AES/GCM/NoPadding"
        const val IV = 12
    }
}
