package dev.bridgey.android

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * The notifications showing on this phone, by Bridgey's hashed ID, and whether each can be cleared. The timeline
 * offers Open and Clear only for these. In memory only; empty while Bridgey cannot see notifications.
 */
object ShownNotifications {
    private val mutableState = MutableStateFlow<Map<String, Boolean>>(emptyMap())
    val state: StateFlow<Map<String, Boolean>> = mutableState.asStateFlow()

    fun replace(shown: Map<String, Boolean>) {
        mutableState.value = shown
    }

    fun posted(notificationId: String, clearable: Boolean) =
        mutableState.update { if (it[notificationId] == clearable) it else it + (notificationId to clearable) }

    fun removed(notificationId: String) = mutableState.update { if (notificationId in it) it - notificationId else it }
}
