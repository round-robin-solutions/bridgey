package dev.bridgey.android.ui

import androidx.compose.ui.platform.AndroidUiDispatcher
import kotlin.coroutines.ContinuationInterceptor

/**
 * Compose's main dispatcher lives as long as the test process. Robolectric empties the main looper after each test, so a
 * test that ends while the dispatcher has posted itself leaves it waiting for a message that never comes, and no later
 * LaunchedEffect in that process runs. Tests that need one start from here.
 */
internal fun resetComposeDispatcher() {
    val dispatcher = AndroidUiDispatcher.Main[ContinuationInterceptor]!!
    fun field(name: String) = dispatcher.javaClass.getDeclaredField(name).apply { isAccessible = true }
    (field("toRunTrampolined").get(dispatcher) as MutableCollection<*>).clear()
    field("scheduledTrampolineDispatch").setBoolean(dispatcher, false)
    field("scheduledFrameDispatch").setBoolean(dispatcher, false)
}
