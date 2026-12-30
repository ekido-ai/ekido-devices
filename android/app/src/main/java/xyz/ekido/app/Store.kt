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

    /** The device id that was added to an account. It is done once: a phone its owner removed on the site doesn't add itself again, and
     *  somebody else who signs in here doesn't take it over. Joining again gives a new id, and so a new start. */
    var added: String?
        get() = prefs.getString("added", null)
        set(value) = prefs.edit().putString("added", value).apply()

    var paused: Boolean
        get() = prefs.getBoolean("paused", false)
        set(value) = prefs.edit().putBoolean("paused", value).apply()

    /** Seconds to add to this phone's clock to get the server's. */
    var clockOffset: Long
        get() = prefs.getLong("clock", 0)
        set(value) = prefs.edit().putLong("clock", value).apply()

    /** The signed-in account's session. Encrypted like the device's key. */
    var session: String?
        get() = runCatching { prefs.getString("session", null)?.let { String(decrypt(Base64.decode(it, Base64.NO_WRAP))) } }.getOrNull()
        set(value) = prefs.edit().putString("session", value?.let { Base64.encodeToString(encrypt(it.toByteArray()), Base64.NO_WRAP) }).apply()

    /** A key this app made to ask one team's models. Encrypted too. */
    fun modelKey(team: String, mode: String): String? =
        runCatching { prefs.getString("key.$team.$mode", null)?.let { String(decrypt(Base64.decode(it, Base64.NO_WRAP))) } }.getOrNull()

    fun setModelKey(team: String, mode: String, key: String?) =
        prefs.edit().putString("key.$team.$mode", key?.let { Base64.encodeToString(encrypt(it.toByteArray()), Base64.NO_WRAP) }).apply()

    /** Everything that belongs to the account. What the phone needs to earn stays. */
    fun forgetAccount() {
        val edit = prefs.edit()
        prefs.all.keys.filter { it == "session" || it == "asked" || it == "asked_at" || it.startsWith("key.") }.forEach { edit.remove(it) }
        edit.apply()
    }

    /** The email a sign-in link was asked for on this phone, for as long as such a link works. */
    var asked: String?
        get() = prefs.getString("asked", null)?.takeIf { System.currentTimeMillis() - prefs.getLong("asked_at", 0) in 0..15 * 60_000 }
        set(value) = prefs.edit().putString("asked", value).putLong("asked_at", System.currentTimeMillis()).apply()

    var welcomed: Boolean
        get() = prefs.getBoolean("welcomed", false)
        set(value) = prefs.edit().putBoolean("welcomed", value).apply()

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
