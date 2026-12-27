package dev.bridgey.android.ui

import androidx.compose.ui.platform.AndroidUiDispatcher
import kotlin.coroutines.ContinuationInterceptor

/**
 * Compose's main dispatcher lives as long as the test process. Robolectric empties the main looper after each test, so a
 * test that ends while the dispatcher has posted itself leaves it waiting for a message that never comes, and no later
 * LaunchedEffect in that process runs. Tests that need one start from here. The queued work stays: Compose's own
 * snapshot observer may be in it, and it runs with the next dispatch.
 */
internal fun resetComposeDispatcher() {
    val dispatcher = AndroidUiDispatcher.Main[ContinuationInterceptor]!!
    for (name in listOf("scheduledTrampolineDispatch", "scheduledFrameDispatch")) {
        dispatcher.javaClass.getDeclaredField(name).apply { isAccessible = true }.setBoolean(dispatcher, false)
    }
}
