package dev.bridgey.android.account

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.io.IOException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Small secrets on disk. */
interface AccountStore {
    /** Null when there is none. Throws when it is there and cannot be opened: the caller keeps it and starts nothing new. */
    fun read(name: String): String?

    /** Throws when it did not reach the disk. */
    fun write(name: String, text: String)
    fun delete(name: String)
}

/**
 * The list and box key ([STATE]) and the sign-in ([SESSION], [SIGN_IN]), each sealed with a key that never leaves the
 * Android Keystore, in the directory Android never backs up. Never logged.
 */
class KeystoreAccountStore(private val directory: File) : AccountStore {
    private var closed = false

    /** Erase everything is under way: nothing is written back after its files are deleted. */
    @Synchronized fun close() {
        closed = true
    }

    private fun key(create: Boolean): SecretKey? {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        if (!create) return null
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply {
            init(
                KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
        }.generateKey()
    }

    private fun file(name: String) = AtomicFile(File(directory, name))

    @Synchronized override fun read(name: String): String? {
        val file = file(name)
        val sealed = try {
            file.readFully()
        } catch (missing: java.io.FileNotFoundException) {
            if (file.baseFile.exists()) throw missing
            return null
        }
        if (sealed.size <= NONCE_BYTES) throw IOException("unreadable")
        val key = key(create = false) ?: throw IOException("no key")
        val cipher = Cipher.getInstance(CIPHER)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 0, NONCE_BYTES))
        cipher.updateAAD(name.toByteArray())
        return cipher.doFinal(sealed, NONCE_BYTES, sealed.size - NONCE_BYTES).toString(Charsets.UTF_8)
    }

    @Synchronized override fun write(name: String, text: String) {
        if (closed) throw IOException("closed")
        if (!directory.isDirectory && !directory.mkdirs()) throw IOException("no directory")
        val cipher = Cipher.getInstance(CIPHER)
        // The provider picks the nonce: the Keystore accepts no other.
        cipher.init(Cipher.ENCRYPT_MODE, key(create = true))
        cipher.updateAAD(name.toByteArray())
        val sealed = cipher.iv + cipher.doFinal(text.toByteArray(Charsets.UTF_8))
        val file = file(name)
        val out = file.startWrite()
        try {
            out.write(sealed)
            file.finishWrite(out)
        } catch (error: IOException) {
            file.failWrite(out)
            throw error
        }
    }

    @Synchronized override fun delete(name: String) = file(name).delete()

    companion object {
        const val DIRECTORY = "account"
        const val ALIAS = dev.bridgey.android.setup.LocalDataReset.ACCOUNT_WRAP_ALIAS
        const val STATE = "state"

        /** The refresh token, and what the account page says about the sign-in. */
        const val SESSION = "session"

        /** A Google sign-in that left for the browser. */
        const val SIGN_IN = "sign-in"
        private const val CIPHER = "AES/GCM/NoPadding"
        private const val NONCE_BYTES = 12
    }
}
