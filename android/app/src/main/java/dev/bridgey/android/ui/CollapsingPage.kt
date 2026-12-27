package dev.bridgey.android.ui

import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.rememberScrollableState
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.unit.Constraints
import kotlin.math.roundToInt

/** How far a [CollapsingPage]'s header is scrolled away, in pixels. */
@Stable
internal class CollapsingHeaderState(initial: Float = 0f) {
    private var position by mutableFloatStateOf(initial)

    /** The header's height, once it is laid out. */
    private var limit = Float.MAX_VALUE

    val scrolled: Float get() = position.coerceAtMost(limit)

    fun laidOut(height: Int) { limit = height.toFloat() }

    /** Moves the header by a finger's [delta] (up is negative) and returns the part it used. */
    fun scroll(delta: Float): Float {
        val before = scrolled
        val after = (before - delta).coerceIn(0f, limit)
        position = after
        return before - after
    }

    companion object {
        val Saver = Saver<CollapsingHeaderState, Float>(save = { it.scrolled }, restore = { CollapsingHeaderState(it) })
    }
}

@Composable
internal fun rememberCollapsingHeaderState(): CollapsingHeaderState =
    rememberSaveable(saver = CollapsingHeaderState.Saver) { CollapsingHeaderState() }

/**
 * One scrolling page of a [header], a [tabs] bar that stops at the top, and a list in [body]. The header goes first
 * on the way up and comes back once the list is at its top, whether the finger is on the header, the tabs or the list.
 * The body is as tall as the page under the pinned tabs, however tall the header is. [list] is the list now in [body].
 */
@Composable
internal fun CollapsingPage(
    state: CollapsingHeaderState,
    list: LazyListState,
    header: @Composable () -> Unit,
    tabs: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    body: @Composable () -> Unit,
) {
    val connection = remember(state) {
        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset =
                if (available.y < 0f) Offset(0f, state.scroll(available.y)) else Offset.Zero
        }
    }
    // Drags on the header and the tabs, and what the list leaves over. A list scrolls forward on a positive delta.
    val scrollable = rememberScrollableState { delta ->
        if (delta < 0f) {
            val taken = state.scroll(delta)
            taken - list.dispatchRawDelta(taken - delta)
        } else {
            val taken = -list.dispatchRawDelta(-delta)
            taken + state.scroll(delta - taken)
        }
    }
    Layout(
        content = {
            Column { header() }
            Box { tabs() }
            Box { body() }
        },
        modifier = modifier.clipToBounds().nestedScroll(connection).scrollable(scrollable, Orientation.Vertical),
    ) { measurables, constraints ->
        val width = constraints.maxWidth
        val height = constraints.maxHeight
        val free = Constraints(minWidth = width, maxWidth = width)
        val head = measurables[0].measure(free)
        val bar = measurables[1].measure(free)
        val content = measurables[2].measure(Constraints.fixed(width, (height - bar.height).coerceAtLeast(0)))
        state.laidOut(head.height)
        layout(width, height) {
            val top = -state.scrolled.roundToInt()
            head.place(0, top)
            bar.place(0, top + head.height)
            content.place(0, top + head.height + bar.height)
        }
    }
}
