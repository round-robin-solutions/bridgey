package dev.bridgey.android.display

import kotlin.math.floor

/** One step of a pinch or a drag: [factor] around the fingers' centre, which moved by ([dx], [dy]) to the focus. View pixels. */
data class ZoomStep(val factor: Double, val focusX: Double, val focusY: Double, val dx: Double, val dy: Double)

/**
 * How far the viewer is zoomed into the picture: [scale] times the fitted picture, its top left moved by ([x], [y])
 * view pixels. The picture is drawn at [rect] and touches are mapped with the same rectangle, so a tap lands on what
 * is under the finger at any zoom. Pure, so it is tested without a screen.
 */
data class DisplayZoom(val scale: Double = 1.0, val x: Double = 0.0, val y: Double = 0.0) {
    /** Where the whole picture is; partly outside the view while zoomed in. */
    fun rect(fitted: ContentRect): ContentRect =
        ContentRect(fitted.left + x, fitted.top + y, fitted.width * scale, fitted.height * scale)

    /** After one [step]: what was under the fingers stays under them, and the picture never leaves a gap it could fill. */
    fun step(step: ZoomStep, fitted: ContentRect, viewWidth: Double, viewHeight: Double): DisplayZoom {
        if (!step.factor.isFinite() || step.factor <= 0) return this
        val next = (scale * step.factor).coerceIn(1.0, MAX_SCALE)
        val k = next / scale
        val now = rect(fitted)
        val left = step.focusX - (step.focusX - step.dx - now.left) * k
        val top = step.focusY - (step.focusY - step.dy - now.top) * k
        return DisplayZoom(next, left - fitted.left, top - fitted.top).within(fitted, viewWidth, viewHeight)
    }

    /** The same zoom kept inside the view: centred on a side that fits, edge to edge on a side that does not. */
    fun within(fitted: ContentRect, viewWidth: Double, viewHeight: Double): DisplayZoom {
        if (scale <= 1.0) return DisplayZoom()
        val now = rect(fitted)
        return copy(x = inside(now.left, now.width, viewWidth) - fitted.left, y = inside(now.top, now.height, viewHeight) - fitted.top)
    }

    private fun inside(start: Double, side: Double, view: Double): Double =
        if (side <= view) (view - side) / 2 else start.coerceIn(view - side, 0.0)

    companion object {
        const val MAX_SCALE = 6.0
    }
}

/** On whole pixels, as the picture is laid out: a rounding error of the fitted picture would grow with the zoom. */
fun ContentRect.onPixels(): ContentRect = ContentRect(floor(left), floor(top), floor(width), floor(height))
