package dev.bridgey.android.history

import android.content.ContentValues
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteDatabaseCorruptException
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import java.io.File
import java.nio.ByteBuffer
import java.security.KeyStore
import java.security.SecureRandom
import java.security.UnrecoverableKeyException
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/** The key the rows are sealed with. */
internal interface HistoryKeys {
    /** Null when there is none, or it can never be opened again. */
    fun load(): ByteArray?
    fun create(): ByteArray
    fun delete()
}

/**
 * A random key in [file], wrapped by a key that never leaves the Android Keystore (as ConnectStore keeps its secrets).
 * One Keystore call opens it; a call for each of thousands of rows would take many seconds.
 */
internal class KeystoreHistoryKeys(private val file: File) : HistoryKeys {
    private fun keyStore() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    override fun load(): ByteArray? {
        val sealed = file.takeIf { it.isFile }?.readBytes()?.takeIf { it.size == HistoryCipher.sealedSize(KEY_BYTES) } ?: return null
        // Anything else that goes wrong is the Keystore not answering now, and is thrown: the history stays.
        return try {
            (keyStore().getKey(ALIAS, null) as? SecretKey)?.let { HistoryCipher.open(it, sealed, 0) }
        } catch (gone: UnrecoverableKeyException) {
            // The Keystore names a cause when it only failed to answer, and none when the key can never be used again.
            if (gone.cause != null) throw gone
            null
        } catch (_: KeyPermanentlyInvalidatedException) {
            null
        } catch (_: AEADBadTagException) {
            null
        }
    }

    override fun create(): ByteArray {
        val wrapping = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply {
            init(
                KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
        }.generateKey()
        val key = ByteArray(KEY_BYTES).also(SecureRandom()::nextBytes)
        file.parentFile?.mkdirs()
        file.writeBytes(HistoryCipher.seal(wrapping, key, 0))
        return key
    }

    override fun delete() {
        file.delete()
        runCatching { keyStore().deleteEntry(ALIAS) }
    }

    companion object {
        const val ALIAS = "bridgey.notification_history.wrap.v1"
        private const val KEY_BYTES = 32
    }
}

/** AES-256-GCM: a fresh 12-byte nonce, then the sealed bytes. [at] is bound to them, so a row's time cannot be swapped. */
internal object HistoryCipher {
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val NONCE_BYTES = 12
    private const val TAG_BYTES = 16

    fun sealedSize(plain: Int) = NONCE_BYTES + plain + TAG_BYTES

    fun seal(key: SecretKey, plain: ByteArray, at: Long): ByteArray {
        // The provider picks the nonce: the Keystore accepts no other.
        val cipher = Cipher.getInstance(TRANSFORMATION).apply { init(Cipher.ENCRYPT_MODE, key) }
        cipher.updateAAD(bytes(at))
        return cipher.iv + cipher.doFinal(plain)
    }

    fun open(key: SecretKey, sealed: ByteArray, at: Long): ByteArray {
        val cipher = Cipher.getInstance(TRANSFORMATION).apply { init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BYTES * 8, sealed, 0, NONCE_BYTES)) }
        cipher.updateAAD(bytes(at))
        return cipher.doFinal(sealed, NONCE_BYTES, sealed.size - NONCE_BYTES)
    }

    private fun bytes(at: Long): ByteArray = ByteBuffer.allocate(Long.SIZE_BYTES).putLong(at).array()
}

/**
 * The rows on disk: a small SQLite file in the app's no-backup folder with each row's number, time and sealed contents.
 * App names and words are never in the clear, so search and grouping run over the opened rows in memory
 * (ui/NotificationHistoryModel.kt). One thread only.
 *
 * Damaged data or a lost key starts an empty history. A disk that is full, or a Keystore that does not answer now, loses
 * the write and nothing else.
 */
internal class HistoryStore(private val directory: File, private val keys: HistoryKeys) {
    private class Open(val database: SQLiteDatabase, val key: SecretKey)

    private val file = File(directory, FILE_NAME)
    private var open: Open? = null

    val exists: Boolean get() = file.isFile

    /** Newest first. */
    fun load(now: Long, limit: Int = HistoryLimits.MAX_ENTRIES): List<HistoryEntry> = use(create = false, otherwise = emptyList()) { (database, key) ->
        val entries = ArrayList<HistoryEntry>()
        database.rawQuery("SELECT id, at, data FROM entries WHERE at BETWEEN ${oldest(now)} AND ${newest(now)} ORDER BY at DESC, id DESC LIMIT $limit", null).use { rows ->
            while (rows.moveToNext()) {
                val id = rows.getLong(0)
                val at = rows.getLong(1)
                val plain = runCatching { HistoryCipher.open(key, rows.getBlob(2), at) }.getOrNull() ?: continue
                HistoryCodec.decode(id, at, plain)?.let(entries::add)
            }
        }
        entries
    }

    /** The highest number ever used here. */
    fun lastId(): Long = use(create = false, otherwise = 0L) { (database, _) -> number(database, "SELECT COALESCE(MAX(id), 0) FROM entries") }

    fun count(): Int = use(create = false, otherwise = 0) { (database, _) -> number(database, "SELECT COUNT(*) FROM entries").toInt() }

    /** Adds [entries]; one with a number already here replaces it. */
    fun write(entries: Collection<HistoryEntry>) {
        if (entries.isEmpty()) return
        use(create = true, otherwise = Unit) { (database, key) ->
            transaction(database) {
                entries.forEach { entry ->
                    val row = ContentValues(3).apply {
                        put("id", entry.id)
                        put("at", entry.at)
                        put("data", HistoryCipher.seal(key, HistoryCodec.encode(entry), entry.at))
                    }
                    database.insertWithOnConflict("entries", null, row, SQLiteDatabase.CONFLICT_REPLACE)
                }
            }
        }
    }

    fun delete(ids: Collection<Long>) {
        if (ids.isEmpty()) return
        use(create = false, otherwise = Unit) { (database, _) ->
            transaction(database) { ids.chunked(500).forEach { database.execSQL("DELETE FROM entries WHERE id IN (${it.joinToString(",")})") } }
        }
    }

    /** Drops what is past its 7 days, then the oldest beyond the two bounds. */
    fun prune(now: Long, maxEntries: Int = HistoryLimits.MAX_ENTRIES, maxBytes: Long = HistoryLimits.MAX_BYTES) = use(create = false, otherwise = Unit) { (database, _) ->
        transaction(database) {
            database.execSQL("DELETE FROM entries WHERE at < ${oldest(now)} OR at > ${newest(now)}")
            database.execSQL("DELETE FROM entries WHERE id IN (SELECT id FROM entries ORDER BY at DESC, id DESC LIMIT -1 OFFSET $maxEntries)")
            while (number(database, "SELECT COALESCE(SUM(LENGTH(data)), 0) FROM entries") > maxBytes) {
                database.execSQL("DELETE FROM entries WHERE id IN (SELECT id FROM entries ORDER BY at, id LIMIT 50)")
            }
        }
    }

    /** Everything goes, the key with it. */
    fun clear() {
        close()
        runCatching { SQLiteDatabase.deleteDatabase(file) }
        keys.delete()
        directory.deleteRecursively()
    }

    fun close() {
        open?.let { runCatching { it.database.close() } }
        open = null
    }

    private fun oldest(now: Long) = now - HistoryLimits.MAX_AGE_MILLIS
    private fun newest(now: Long) = now + HistoryLimits.FUTURE_TOLERANCE_MILLIS

    private fun number(database: SQLiteDatabase, sql: String): Long = database.rawQuery(sql, null).use { if (it.moveToFirst()) it.getLong(0) else 0L }

    private inline fun transaction(database: SQLiteDatabase, work: () -> Unit) {
        database.beginTransaction()
        try {
            work()
            database.setTransactionSuccessful()
        } finally {
            database.endTransaction()
        }
    }

    private operator fun Open.component1() = database
    private operator fun Open.component2() = key

    private fun <T> use(create: Boolean, otherwise: T, work: (Open) -> T): T {
        repeat(2) {
            try {
                return work(opened(create) ?: return otherwise)
            } catch (_: SQLiteDatabaseCorruptException) {
                clear()
            } catch (_: Exception) {
                close()
                return otherwise
            }
        }
        return otherwise
    }

    private fun opened(create: Boolean): Open? {
        // Reset deletes the folder under an open file.
        if (!file.isFile) close()
        open?.let { return it }
        if (!file.isFile && !create) return null
        val key = keys.load() ?: run {
            clear()
            if (!create) return null
            keys.create()
        }
        directory.mkdirs()
        val database = SQLiteDatabase.openOrCreateDatabase(file, null)
        val opened = Open(database, SecretKeySpec(key, "AES"))
        open = opened
        if (database.version !in 0..SCHEMA) throw SQLiteDatabaseCorruptException("unknown version")
        database.execSQL("CREATE TABLE IF NOT EXISTS entries (id INTEGER PRIMARY KEY, at INTEGER NOT NULL, data BLOB NOT NULL)")
        database.execSQL("CREATE INDEX IF NOT EXISTS entries_at ON entries (at)")
        if (database.version != SCHEMA) database.version = SCHEMA
        return opened
    }

    companion object {
        /** In the no-backup folder; Reset deletes the whole folder. */
        const val DIRECTORY = "notification-history"
        const val FILE_NAME = "history.db"
        const val KEY_FILE_NAME = "key"
        private const val SCHEMA = 1
    }
}
