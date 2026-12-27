package dev.bridgey.android.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.max
import dev.bridgey.android.R
import dev.bridgey.android.ui.theme.BridgeyType

/** What Home's app bar has room for beside its buttons. */
internal data class HomeBarFit(val refresh: Boolean, val name: Boolean)

/** Clipboard history, Notification history and Settings always show. */
private const val FIXED_BUTTONS = 3
private val ButtonWidth = 48.dp

/** The edges (20 and 8 dp), the mark and the gap after it (30 and 10 dp), and air before the first button. */
private val BarBasics = 28.dp + 40.dp + 4.dp

/** Refresh gives way first, because pulling down does the same; then the name, because the mark says it. */
internal fun homeBarFit(width: Dp, name: Dp): HomeBarFit {
    val left = width - BarBasics - name - ButtonWidth * FIXED_BUTTONS
    return HomeBarFit(refresh = left >= ButtonWidth, name = left >= 0.dp)
}

@Composable
internal fun rememberHomeBarFit(): HomeBarFit {
    val width = LocalConfiguration.current.screenWidthDp.dp
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val brand = stringResource(R.string.brand_name)
    val by = stringResource(R.string.brand_by)
    val brandStyle = BridgeyType.brand
    val byStyle = BridgeyType.brandSub
    return remember(width, density, brand, by, brandStyle, byStyle) {
        with(density) {
            homeBarFit(width, max(measurer.measure(brand, brandStyle).size.width.toDp(), measurer.measure(by, byStyle).size.width.toDp()))
        }
    }
}
