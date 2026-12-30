package dev.bridgey.android.codes

import dev.bridgey.android.BridgeyLogging
import dev.bridgey.android.LogCategory
import dev.bridgey.android.agents.CodeSource
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject

/*
 * This phone reads a code message itself (docs/mesh-and-codes.md, "The phone as a reader"): the shared Rust reader's
 * rules first, which need no download, and the code model only for a message the rules are not certain about. Nothing
 * here sends anything anywhere. Message text and codes are never logged.
 */

/** The shared reader (rust/codes) as one JSON call. Tests use a fake. Null when this build has no library. */
fun interface CodeLibrary {
    fun call(request: String): String?
}

/** `libbridgey_codes.so` through JNI. Loading fails softly: a build without it reads nothing on the phone. */
internal object RustCodes : CodeLibrary {
    val isLoaded: Boolean by lazy {
        runCatching { System.loadLibrary("bridgey_codes") }
            .onFailure { BridgeyLogging.w(LogCategory.NOTIFICATIONS, "CODES reader library not loaded", it) }
            .isSuccess
    }

    /** This build can run the code model on this phone's processor (the rules alone run on every one). */
    val hasModelRunner: Boolean by lazy {
        call("""{"op":"runner"}""")?.let { runCatching { JSONObject(it).optBoolean("runner") }.getOrNull() } == true
    }

    override fun call(request: String): String? = if (isLoaded) runCatching { nativeCall(request) }.getOrNull() else null

    @JvmStatic external fun nativeCall(request: String): String?
}

/** What reading one message on this phone gave. */
sealed interface PhoneRead {
    /** A code that is in the message as written. [byModel] is false when the rules were certain. */
    data class Found(val code: String, val byModel: Boolean) : PhoneRead

    /** The message was read and has no code: no other device needs to see it. */
    data object NoCode : PhoneRead

    /** Nothing on this phone could tell, so another reader may be asked. */
    data class Unread(val reason: Reason) : PhoneRead

    enum class Reason { NO_LIBRARY, NO_MODEL, LOW_MEMORY, FAILED }
}

/** This phone's memory now, as ActivityManager reports it. */
data class CodeMemory(val totalBytes: Long, val availableBytes: Long, val thresholdBytes: Long, val low: Boolean)

/**
 * The smallest phone the model is offered on: 4 GB, which phones report as 3.5 to 3.8 GB. The model takes about 310 MB
 * while it reads (measured), too much of a smaller phone.
 */
const val CODE_MODEL_MIN_TOTAL_BYTES = 3_400_000_000L

/** Room left above Android's own low-memory line before the model is loaded: its 310 MB, and some to spare. */
const val CODE_MODEL_HEADROOM_BYTES = 500_000_000L

/** One read with the model, loading included. The shared reader takes at most 10 seconds. */
const val CODE_MODEL_BUDGET_MS = 8_000L

fun codeModelFits(totalBytes: Long): Boolean = totalBytes >= CODE_MODEL_MIN_TOTAL_BYTES

/** Whether the model may be loaded now: a large enough phone, not low on memory, with room to spare. */
fun codeModelMayLoad(memory: CodeMemory): Boolean =
    codeModelFits(memory.totalBytes) && !memory.low && memory.availableBytes - memory.thresholdBytes >= CODE_MODEL_HEADROOM_BYTES

/**
 * Marks a model read while it runs. A read that ends the whole app (a damaged file, a processor the model does not run
 * on) would end it again at the next code message, so the installed model is not used after [CODE_MODEL_MAX_CRASHES].
 */
interface ModelReadMarker {
    fun begin()
    fun end()
}

const val CODE_MODEL_MAX_CRASHES = 2

class PhoneCodeReader(
    private val library: CodeLibrary,
    /** The downloaded, checked model, or null when there is none to use. */
    private val modelPath: () -> String?,
    private val memory: () -> CodeMemory,
    private val marker: ModelReadMarker,
) {
    private val oneAtATime = Mutex()
    private val waiting = AtomicInteger()

    /** Reads [text], which was joined ([joinCodeDigitBoxes]) and passed the gate. Blocking work: call it off the main thread. */
    suspend fun read(text: String, sender: String, source: CodeSource): PhoneRead {
        val rules = ask(JSONObject().put("op", "rules").put("text", text).put("channel", source.wire))
            ?: return PhoneRead.Unread(PhoneRead.Reason.NO_LIBRARY)
        when (rules.optString("outcome")) {
            "found" -> guarded(rules, text)?.let { return PhoneRead.Found(it, byModel = false) }
            "skip" -> return PhoneRead.NoCode
        }
        if (modelPath() == null) return PhoneRead.Unread(PhoneRead.Reason.NO_MODEL)
        waiting.incrementAndGet()
        return try {
            // The last message in the queue frees the model's memory.
            oneAtATime.withLock { readWithModel(text, sender, source, unload = waiting.get() == 1) }
        } finally {
            waiting.decrementAndGet()
        }
    }

    private fun readWithModel(text: String, sender: String, source: CodeSource, unload: Boolean): PhoneRead {
        // Asked again here: the model may have been deleted, and the memory used, while this message waited.
        val path = modelPath() ?: return freed(PhoneRead.Reason.NO_MODEL)
        if (!codeModelMayLoad(memory())) return freed(PhoneRead.Reason.LOW_MEMORY)
        marker.begin()
        val answer = try {
            ask(
                JSONObject().put("op", "read").put("modelPath", path).put("text", text).put("sender", sender)
                    .put("channel", source.wire).put("budgetMs", CODE_MODEL_BUDGET_MS).put("unload", unload),
            )
        } finally {
            marker.end()
        }
        return when (answer?.optString("outcome")) {
            "found" -> guarded(answer, text)?.let { PhoneRead.Found(it, byModel = true) } ?: PhoneRead.NoCode
            "none" -> PhoneRead.NoCode
            else -> PhoneRead.Unread(PhoneRead.Reason.FAILED)
        }
    }

    /** A model loaded for the message before this one is not needed any more. */
    private fun freed(reason: PhoneRead.Reason): PhoneRead {
        ask(JSONObject().put("op", "unload"))
        return PhoneRead.Unread(reason)
    }

    /** The reader's guard already ran; the phone runs its own on whatever will be shown, as for a server's answer. */
    private fun guarded(answer: JSONObject, text: String): String? = CodeGuard.accept(answer.opt("code") as? String, codeGuardText(text))

    private fun ask(request: JSONObject): JSONObject? =
        library.call(request.toString())?.let { runCatching { JSONObject(it) }.getOrNull() }?.takeIf { it.optBoolean("ok") }
}
