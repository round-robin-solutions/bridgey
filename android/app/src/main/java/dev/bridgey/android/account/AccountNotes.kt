package dev.bridgey.android.account

import org.json.JSONObject

/** Two things to remember between starts, beside the list and deleted with it. Losing them only costs a question or a reminder. */
class AccountNotes(private val store: AccountStore) {
    private val notes: JSONObject by lazy { runCatching { store.read(FILE)?.let(::JSONObject) }.getOrNull() ?: JSONObject() }

    /** When the person was last shown, or reminded of, a recovery key that is not written down. */
    var reminded: Long
        @Synchronized get() = notes.optLong("reminded")
        set(value) = put("reminded", value)

    /** The box at the service is still the one of the list this phone started again from, and makes way for the new one. */
    var oldBox: Boolean
        @Synchronized get() = notes.optBoolean("oldBox")
        set(value) = put("oldBox", value)

    @Synchronized private fun put(name: String, value: Any) {
        notes.put(name, value)
        runCatching { store.write(FILE, notes.toString()) }
    }

    private companion object {
        const val FILE = "notes"
    }
}
