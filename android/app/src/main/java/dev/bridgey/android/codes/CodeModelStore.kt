package dev.bridgey.android.codes

import android.app.ActivityManager
import android.content.Context
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import dev.bridgey.android.BridgeyApplication
import dev.bridgey.android.BuildConfig
import java.io.Closeable
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext

/*
 * The code model on this phone (docs/mesh-and-codes.md, "The phone as a reader"): one download, chosen by the person,
 * over Wi-Fi unless they allow mobile data. The file is the one the Mac and the bridgey command use, pinned here with
 * its size and SHA-256 like there, so write access to the release alone cannot swap it. A new model ships with a new
 * build. It lives in no-backup storage, and Delete frees it.
 */

/** One model file: what is downloaded, and what it must be. */
data class CodeModelSpec(val version: Int, val url: String, val size: Long, val sha256: String, val termsVersion: String) {
    val fileName: String get() = "bridgey-otp-v$version.gguf"
}

/** The only model this build uses, the same as rust/cli/src/detect.rs and CodeModel.swift. */
val CODE_MODEL = CodeModelSpec(
    version = 1,
    url = "https://github.com/round-robin-solutions/bridgey/releases/download/models/bridgey-otp-v1.gguf",
    size = 253_115_744L,
    sha256 = "69fe14b205ecaebbd1fa5d167f48a25c687b493341ff92476ca163a2ea12390f",
    termsVersion = "gemma-2026-04-01+pup-2024-02-21+bridgey-1",
)

const val GEMMA_TERMS_URL = "https://ai.google.dev/gemma/terms"
const val GEMMA_PROHIBITED_USE_URL = "https://ai.google.dev/gemma/prohibited_use_policy"
const val BRIDGEY_MODEL_TERMS_URL = "https://github.com/round-robin-solutions/bridgey/blob/rr/main/licences/BRIDGEY-MODEL-TERMS.txt"

/** Space kept free on top of the model, as on the Mac. */
const val CODE_MODEL_SPACE_MARGIN = 100_000_000L

enum class CodeModelError { NO_SPACE, DAMAGED, SERVER, DISK }

/** What Settings shows for Read codes on this phone. */
sealed interface CodeModelState {
    /** This build or processor cannot run the model. */
    data object NotBuilt : CodeModelState
    /** Less memory than [CODE_MODEL_MIN_TOTAL_BYTES]. */
    data object PhoneTooSmall : CodeModelState
    data object Missing : CodeModelState
    /** Asked for, and waiting for the network: Wi-Fi, or any connection when [mobileData]. */
    data class Waiting(val mobileData: Boolean) : CodeModelState
    data class Downloading(val received: Long) : CodeModelState
    data object Checking : CodeModelState
    data object Ready : CodeModelState
    data class Failed(val error: CodeModelError) : CodeModelState
    /** Reading ended the app [CODE_MODEL_MAX_CRASHES] times: not used until it is deleted and downloaded again. */
    data object Stopped : CodeModelState
}

/** One answer from the server. [contentRange] is its Content-Range header. */
class ModelResponse(val status: Int, val contentRange: String?, val body: InputStream, private val onClose: () -> Unit = {}) : Closeable {
    override fun close() {
        runCatching { body.close() }
        onClose()
    }
}

/** A GET of the bytes from [from] on. Throws IOException when there is no connection. */
fun interface ModelTransport {
    fun get(url: String, from: Long): ModelResponse
}

enum class ModelTransfer { DONE, CANCELLED, OFFLINE, NO_SPACE, DAMAGED, SERVER, DISK }

/** Where the model is kept, and the download into it: resumed after a break, and used only once its SHA-256 matches. */
class CodeModelFiles(
    private val directory: File,
    private val spec: CodeModelSpec,
    private val transport: ModelTransport,
    private val freeSpace: (File) -> Long = File::getUsableSpace,
) {
    private val model = File(directory, spec.fileName)
    private val part = File(directory, spec.fileName + ".part")

    /** The checked model, or null. Only a file whose hash matched ever has this name. */
    fun installed(): File? = model.takeIf { it.isFile && it.length() == spec.size }

    fun received(): Long = part.length()

    fun delete() {
        directory.listFiles()?.forEach { it.delete() }
    }

    /** Blocking. [stopped] is asked between pieces; what arrived is kept, so the next run carries on from there. */
    fun download(stopped: () -> Boolean, progress: (Long) -> Unit, checking: () -> Unit): ModelTransfer {
        if (installed() != null) return ModelTransfer.DONE
        if (!directory.isDirectory && !directory.mkdirs()) return ModelTransfer.DISK
        // A file damaged on the way is fetched once more before Bridgey says so, as on the Mac.
        repeat(2) {
            fetch(stopped, progress)?.let { return it }
            checking()
            val hash = try { sha256(part, stopped) } catch (_: IOException) { return ModelTransfer.DISK } ?: return ModelTransfer.CANCELLED
            if (hash == spec.sha256) {
                // Older versions go once the new one is in place.
                if (!part.renameTo(model)) return ModelTransfer.DISK
                directory.listFiles()?.filter { it != model }?.forEach { it.delete() }
                return ModelTransfer.DONE
            }
            part.delete()
        }
        return ModelTransfer.DAMAGED
    }

    /** Null once the whole file has arrived. */
    private fun fetch(stopped: () -> Boolean, progress: (Long) -> Unit): ModelTransfer? {
        if (part.length() > spec.size) part.delete()
        val have = part.length()
        if (have == spec.size) return null
        if (freeSpace(directory) < spec.size - have + CODE_MODEL_SPACE_MARGIN) return ModelTransfer.NO_SPACE
        val response = try { transport.get(spec.url, have) } catch (_: IOException) { return ModelTransfer.OFFLINE }
        return response.use { receive(it, have, stopped, progress) }
    }

    private fun receive(response: ModelResponse, resumeFrom: Long, stopped: () -> Boolean, progress: (Long) -> Unit): ModelTransfer? {
        val resumed = resumeFrom > 0 && response.status == 206 && response.contentRange?.startsWith("bytes $resumeFrom-") == true
        if (!resumed && response.status != 200) {
            // A refused resume starts again next time, so a partial file can never wedge the download.
            part.delete()
            return ModelTransfer.SERVER
        }
        // A 200 is the whole file again: this server does not resume.
        var have = if (resumed) resumeFrom else 0L
        val file = try { FileOutputStream(part, resumed) } catch (_: IOException) { return ModelTransfer.DISK }
        file.use {
            val buffer = ByteArray(64 * 1024)
            while (have < spec.size) {
                if (stopped()) return ModelTransfer.CANCELLED
                val count = try { response.body.read(buffer) } catch (_: IOException) { return ModelTransfer.OFFLINE }
                if (count < 0) return ModelTransfer.OFFLINE
                if (have + count > spec.size) {
                    part.delete()
                    return ModelTransfer.SERVER
                }
                try { file.write(buffer, 0, count) } catch (_: IOException) { return ModelTransfer.DISK }
                have += count
                progress(have)
            }
        }
        return null
    }

    private fun sha256(file: File, stopped: () -> Boolean): String? {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buffer = ByteArray(1 shl 20)
            while (true) {
                if (stopped()) return null
                val count = input.read(buffer)
                if (count < 0) break
                digest.update(buffer, 0, count)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it.toInt() and 0xff) }
    }
}

/** HTTPS only, no cache; GitHub answers with a redirect to its file host, which keeps the Range header. */
internal class HttpModelTransport : ModelTransport {
    override fun get(url: String, from: Long): ModelResponse {
        val connection = URL(url).openConnection() as HttpURLConnection
        try {
            connection.connectTimeout = TIMEOUT_MS
            connection.readTimeout = TIMEOUT_MS
            connection.useCaches = false
            connection.instanceFollowRedirects = true
            connection.setRequestProperty("User-Agent", "BridgeyRR-Android/${BuildConfig.VERSION_NAME}")
            // Compressed on the way, the byte count would not be the file's.
            connection.setRequestProperty("Accept-Encoding", "identity")
            if (from > 0) connection.setRequestProperty("Range", "bytes=$from-")
            val status = connection.responseCode
            if (connection.url.protocol != "https") throw IOException("Redirected away from HTTPS")
            val body = (if (status in 200..299) connection.inputStream else connection.errorStream) ?: ByteArray(0).inputStream()
            return ModelResponse(status, connection.getHeaderField("Content-Range"), body, connection::disconnect)
        } catch (error: IOException) {
            connection.disconnect()
            throw error
        }
    }

    private companion object {
        const val TIMEOUT_MS = 30_000
    }
}

/** The model on this phone: its state for Settings, the download's start, cancel and delete, and the crash marker. */
class CodeModelStore(private val context: Context) : ModelReadMarker {
    private val preferences = context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
    private val files = CodeModelFiles(File(context.noBackupFilesDir, DIRECTORY), CODE_MODEL, HttpModelTransport())
    private val transferring = Any()
    private val mutableState = MutableStateFlow<CodeModelState>(CodeModelState.Missing)
    val state: StateFlow<CodeModelState> = mutableState.asStateFlow()

    /** The person asked for the model and it is not here yet. */
    private var wanted: Boolean
        get() = preferences.getBoolean(KEY_WANTED, false)
        set(value) = preferences.edit().putBoolean(KEY_WANTED, value).apply()

    private val mobileData: Boolean get() = preferences.getBoolean(KEY_MOBILE_DATA, false)

    init {
        // The mark is still there: the last model read never ended, because the app did.
        if (preferences.getBoolean(KEY_READING, false)) {
            preferences.edit().putInt(KEY_CRASHES, preferences.getInt(KEY_CRASHES, 0) + 1).remove(KEY_READING).commit()
        }
    }

    /** The first state, found once: it loads the reader to ask what it can do. */
    private val firstState by lazy { mutableState.value = current() }

    /** Off the main thread, once the app runs: finds the state and carries on a download. */
    fun start() {
        firstState
        if (mutableState.value is CodeModelState.Waiting) enqueue(ExistingWorkPolicy.KEEP)
    }

    fun memory(): CodeMemory {
        val info = ActivityManager.MemoryInfo()
        context.getSystemService(ActivityManager::class.java).getMemoryInfo(info)
        return CodeMemory(info.totalMem, info.availMem, info.threshold, info.lowMemory)
    }

    private fun current(): CodeModelState = when {
        !RustCodes.hasModelRunner -> CodeModelState.NotBuilt
        !codeModelFits(memory().totalBytes) -> CodeModelState.PhoneTooSmall
        files.installed() != null -> if (preferences.getInt(KEY_CRASHES, 0) >= CODE_MODEL_MAX_CRASHES) CodeModelState.Stopped else CodeModelState.Ready
        wanted -> CodeModelState.Waiting(mobileData)
        else -> CodeModelState.Missing
    }

    /** The model to read with, or null. Off the main thread: a message can arrive before [start] has run. */
    fun path(): String? {
        firstState
        return if (state.value == CodeModelState.Ready) files.installed()?.path else null
    }

    /** Download, after the terms were accepted in the dialog. [allowMobileData] is the person's choice there. */
    fun download(allowMobileData: Boolean) {
        preferences.edit()
            .putBoolean(KEY_WANTED, true).putBoolean(KEY_MOBILE_DATA, allowMobileData)
            .putLong(KEY_ACCEPTED_AT, System.currentTimeMillis()).putString(KEY_ACCEPTED_TERMS, CODE_MODEL.termsVersion)
            .putInt(KEY_ACCEPTED_MODEL, CODE_MODEL.version)
            .apply()
        mutableState.value = CodeModelState.Waiting(allowMobileData)
        enqueue(ExistingWorkPolicy.REPLACE)
    }

    /** Stops the download and deletes what arrived; also Delete for a model that is here. */
    fun delete() {
        wanted = false
        WorkManager.getInstance(context).cancelUniqueWork(WORK)
        RustCodes.call("""{"op":"unload"}""")
        files.delete()
        preferences.edit().remove(KEY_CRASHES).remove(KEY_READING).apply()
        mutableState.value = current()
    }

    private fun enqueue(policy: ExistingWorkPolicy) {
        val network = if (mobileData) NetworkType.CONNECTED else NetworkType.UNMETERED
        val request = OneTimeWorkRequestBuilder<CodeModelWorker>()
            .setConstraints(Constraints.Builder().setRequiredNetworkType(network).build())
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
            .build()
        WorkManager.getInstance(context).enqueueUniqueWork(WORK, policy, request)
    }

    /** One run of the worker, one at a time (a replaced run may still be ending). False: run again later. */
    internal fun transfer(attempt: Int, stopped: () -> Boolean): Boolean = synchronized(transferring) { transferNow(attempt, stopped) }

    private fun transferNow(attempt: Int, stopped: () -> Boolean): Boolean {
        firstState
        if (!wanted) return true
        val over = { stopped() || !wanted }
        var shown = 0L
        mutableState.value = CodeModelState.Downloading(files.received())
        val result = files.download(
            over,
            progress = { received ->
                // One step a percent is enough for Settings.
                if (received - shown >= CODE_MODEL.size / 100 && !over()) {
                    shown = received
                    mutableState.value = CodeModelState.Downloading(received)
                }
            },
            checking = { mutableState.value = CodeModelState.Checking },
        )
        val error = when (result) {
            ModelTransfer.DONE -> null
            // Cancelled by the person, or stopped by Android until the network is back.
            ModelTransfer.CANCELLED, ModelTransfer.OFFLINE -> {
                mutableState.value = current()
                return !wanted
            }
            ModelTransfer.SERVER -> if (attempt < SERVER_ATTEMPTS) {
                mutableState.value = current()
                return false
            } else {
                CodeModelError.SERVER
            }
            ModelTransfer.NO_SPACE -> CodeModelError.NO_SPACE
            ModelTransfer.DAMAGED -> CodeModelError.DAMAGED
            ModelTransfer.DISK -> CodeModelError.DISK
        }
        // Deleted while the last step ran: nothing stays.
        if (!wanted) {
            files.delete()
            mutableState.value = current()
            return true
        }
        wanted = false
        if (error == null) preferences.edit().remove(KEY_CRASHES).apply()
        mutableState.value = if (error == null) current() else CodeModelState.Failed(error)
        return true
    }

    // Written before the read starts, so it is still there if the read ends the app.
    @android.annotation.SuppressLint("ApplySharedPref")
    override fun begin() {
        preferences.edit().putBoolean(KEY_READING, true).commit()
    }

    override fun end() {
        preferences.edit().remove(KEY_READING).remove(KEY_CRASHES).apply()
    }

    companion object {
        const val PREFERENCES = "bridgey.code_model"
        const val DIRECTORY = "code-model"
        private const val WORK = "bridgey.code_model"
        private const val SERVER_ATTEMPTS = 3
        private const val KEY_WANTED = "wanted"
        private const val KEY_MOBILE_DATA = "mobile_data"
        private const val KEY_READING = "reading"
        private const val KEY_CRASHES = "crashes"
        private const val KEY_ACCEPTED_AT = "accepted.at"
        private const val KEY_ACCEPTED_TERMS = "accepted.terms"
        private const val KEY_ACCEPTED_MODEL = "accepted.model"
    }
}

/** The download, run by Android while the network it needs is there, and again after a restart. */
class CodeModelWorker(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result {
        val store = (applicationContext as? BridgeyApplication)?.codeModelOrNull ?: return Result.failure()
        val finished = withContext(Dispatchers.IO) { store.transfer(runAttemptCount) { isStopped } }
        return if (finished) Result.success() else Result.retry()
    }
}
