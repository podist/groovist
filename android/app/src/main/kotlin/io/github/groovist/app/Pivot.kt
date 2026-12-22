// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.database.ContentObserver
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.Placeable
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.roundToInt

/**
 * Whether the system's "remove animations" is on (then crossfades only, no tilt);
 * follows the setting while shown.
 */
@Composable
fun animationsOff(): Boolean {
    val resolver = LocalContext.current.contentResolver

    fun read() = Settings.Global.getFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
    var off by remember(resolver) { mutableStateOf(read()) }
    DisposableEffect(resolver) {
        val observer =
            object : ContentObserver(Handler(Looper.getMainLooper())) {
                override fun onChange(selfChange: Boolean) {
                    off = read()
                }
            }
        resolver.registerContentObserver(Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE), false, observer)
        onDispose { resolver.unregisterContentObserver(observer) }
    }
    return off
}

/** A pivot's pages loop: far more virtual pages than anyone swipes, from the middle. */
private const val LOOPS = 1000

/** A pager state for a looping pivot of [count] pages, opening on [page]. */
@Composable
fun rememberPivotState(
    count: Int,
    page: Int,
): PagerState = rememberPagerState(initialPage = count * (LOOPS / 2) + page) { count * LOOPS }

/** The pivot page [state] is on, in `0 until count`. */
fun PagerState.pivotPage(count: Int): Int = currentPage.mod(count)

/**
 * A pivot: a row of lowercase [labels] over swipeable pages, made with
 * [rememberPivotState]. It loops like Windows Phone's pivot: the other labels always
 * follow the current one, so they can be seen and tapped from any page (a tap moves forward
 * to it), and swiping on from the last page comes back to the first. The header follows the
 * swipe from label to label, so it travels less than the content (the parallax).
 */
@Composable
fun PivotScreen(
    labels: List<String>,
    state: PagerState,
    modifier: Modifier = Modifier,
    page: @Composable (Int) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val still = animationsOff()
    val n = labels.size
    Column(modifier) {
        PivotHeader(labels, state) { label ->
            val target = state.currentPage + (label - state.currentPage.mod(n)).mod(n)
            scope.launch { if (still) state.scrollToPage(target) else state.animateScrollToPage(target) }
        }
        HeaderReflection(labels, state)
        HorizontalPager(state, Modifier.fillMaxWidth().weight(1f), key = { it }) { page(it.mod(n)) }
    }
}

/**
 * The pivot's header, looping. Three copies of the labels: the page before, the current one
 * and the next, each run of [labels] holding every label once. Placed in layout, so a swipe
 * only re-places them.
 */
@Composable
private fun PivotHeader(
    labels: List<String>,
    state: PagerState,
    select: (Int) -> Unit,
) {
    val n = labels.size
    val gap = with(LocalDensity.current) { 24.dp.roundToPx() }
    val margin = with(LocalDensity.current) { Space.margin.roundToPx() }
    val current = state.pivotPage(n)
    Layout(
        content = {
            repeat(COPIES) { copy ->
                // Copy 1 holds the current page's label and those after it; the others are
                // the loop's repeats, hidden from accessibility services.
                val main = copy == 1
                labels.forEachIndexed { i, label ->
                    BasicText(
                        label,
                        style = Type.display.copy(color = if (main && i == current) Palette.primary else Palette.secondary),
                        maxLines = 1,
                        softWrap = false,
                        // Semantics cleared before clickable, so the repeats' click action is
                        // hidden too (after it, only the text would be).
                        modifier =
                            Modifier
                                .then(if (main) Modifier else Modifier.clearAndSetSemantics {})
                                .clickable { select(i) },
                    )
                }
            }
        },
        modifier = Modifier.fillMaxWidth().clipToBounds(),
    ) { measurables, constraints ->
        val placeables = measurables.map { it.measure(Constraints()) }
        layout(constraints.maxWidth, placeables.maxOf { it.height }) {
            placeLabels(placeables, state, n, gap, margin) { p, x, _ -> p.placeRelative(x, 0) }
        }
    }
}

/**
 * Places the header's labels, looping: slot j shows the label `j - n` pages from the one
 * at the margin, using copy j / n. [place] gets each one, its x, and its distance from the
 * margin in pages (0 there, 1 a whole swipe away).
 */
private fun placeLabels(
    placeables: List<Placeable>,
    state: PagerState,
    n: Int,
    gap: Int,
    margin: Int,
    place: (Placeable, Int, Float) -> Unit,
) {
    val step = { label: Int -> placeables[label].width + gap }
    val at = state.currentPage + state.currentPageOffsetFraction
    val first = floor(at).toInt()
    // Label `first` starts at the margin at fraction 0 and slides one label's width left
    // by fraction 1, when the next one arrives there.
    val start = margin - (step(first.mod(n)) * (at - first)).roundToInt()
    val xs = IntArray(COPIES * n)
    xs[n] = start
    for (j in n + 1 until COPIES * n) xs[j] = xs[j - 1] + step((first + j - 1 - n).mod(n))
    for (j in n - 1 downTo 0) xs[j] = xs[j + 1] - step((first + j - n).mod(n))
    for (j in 0 until COPIES * n) {
        val label = (first + j - n).mod(n)
        // In pages from where the pager is: 0 at the margin, 1 a whole swipe away, whatever
        // the labels' widths.
        val distance = abs(first + j - n - at)
        place(placeables[(j / n) * n + label], xs[j], distance)
    }
}

private const val COPIES = 3

/**
 * Space under the header (tall phones put the first rows out of reach), filled
 * with the current page's label standing on its floor: mirrored, faint and fading out, like
 * the artwork's reflection. Decoration only.
 */
@Composable
private fun HeaderReflection(
    labels: List<String>,
    state: PagerState,
) {
    val n = labels.size
    val gap = with(LocalDensity.current) { 24.dp.roundToPx() }
    val margin = with(LocalDensity.current) { Space.margin.roundToPx() }
    // Placed like the header's labels, so each reflection slides with its label: the one
    // at the margin shows, fading as it leaves while the next fades in.
    Layout(
        content = {
            repeat(COPIES) {
                labels.forEach { label ->
                    BasicText(
                        label,
                        style = Type.display,
                        maxLines = 1,
                        softWrap = false,
                        // Mirrored in its own box: the bottom of the letters comes first.
                        modifier = Modifier.graphicsLayer { scaleY = -1f },
                    )
                }
            }
        },
        modifier =
            Modifier
                .fillMaxWidth()
                .height(HEADER_SPACE)
                .clipToBounds()
                .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
                .drawWithContent {
                    drawContent()
                    // A short fade: only the letters' feet show, not legible upside-down words.
                    drawRect(
                        Brush.verticalGradient(
                            listOf(Color.Black.copy(alpha = HEADER_REFLECTION), Color.Transparent),
                            endY = size.height * HEADER_FADE,
                        ),
                        blendMode = BlendMode.DstIn,
                    )
                }.clearAndSetSemantics {},
    ) { measurables, constraints ->
        val placeables = measurables.map { it.measure(Constraints()) }
        layout(constraints.maxWidth, constraints.maxHeight) {
            placeLabels(placeables, state, n, gap, margin) { p, x, distance ->
                val alpha = (1f - distance).coerceIn(0f, 1f)
                if (alpha > 0f) p.placeRelativeWithLayer(x, 0) { this.alpha = alpha }
            }
        }
    }
}

/** The space under the header, and how strong its reflection starts. */
private val HEADER_SPACE = 96.dp
private const val HEADER_REFLECTION = 0.14f

/** How far down the space the reflection fades out: short, so it isn't legible. */
private const val HEADER_FADE = 0.4f

/**
 * Tilt on press, as Windows Phone's: the item goes in (to 0.97; a small one, text, to 0.92),
 * dims to 60% and tilts toward the touch point (at most 6°), within 50 ms. A quick tap
 * holds that for 90 ms before [onClick], so it's seen before the screen changes; it then
 * eases back over 120 ms. None of it when animations are off.
 */
fun Modifier.tiltPressable(
    onClickLabel: String? = null,
    // A long press too (selecting), with the same tilt.
    onLongClick: (() -> Unit)? = null,
    onClick: () -> Unit,
): Modifier =
    composed {
        val source = remember { MutableInteractionSource() }
        var pressed by remember { mutableStateOf(false) }
        var at by remember { mutableStateOf(Offset.Zero) }
        // When the press began (uptime): a quick tap is held to [MIN_PRESS_MS].
        var pressedAt by remember { mutableLongStateOf(0L) }
        val off = animationsOff()
        val scope = rememberCoroutineScope()

        fun held(): Long = if (off) 0L else (MIN_PRESS_MS - (SystemClock.uptimeMillis() - pressedAt)).coerceAtLeast(0L)
        LaunchedEffect(source) {
            source.interactions.collect {
                when (it) {
                    is PressInteraction.Press -> {
                        at = it.pressPosition
                        pressedAt = SystemClock.uptimeMillis()
                        pressed = true
                    }
                    is PressInteraction.Release -> {
                        val wait = held()
                        scope.launch {
                            delay(wait)
                            pressed = false
                        }
                    }
                    is PressInteraction.Cancel -> pressed = false
                }
            }
        }
        val amount by animateFloatAsState(
            if (pressed && !off) 1f else 0f,
            tween(if (pressed) PRESS_IN_MS else TILT_MS),
            label = "tilt",
        )
        var size by remember { mutableStateOf(IntSize.Zero) }
        val small = with(LocalDensity.current) { SMALL_ITEM.roundToPx() }
        this
            .onSizeChanged { size = it }
            .graphicsLayer {
                val pressedScale = if (size.height in 1 until small) PRESSED_SCALE_SMALL else PRESSED_SCALE
                val scale = 1f - (1f - pressedScale) * amount
                scaleX = scale
                scaleY = scale
                alpha = 1f - (1f - PRESSED_ALPHA) * amount
                if (size.width > 0 && size.height > 0) {
                    // -1..1 from the center; the pressed side goes in.
                    val dx = (at.x / size.width - 0.5f) * 2f
                    val dy = (at.y / size.height - 0.5f) * 2f
                    rotationY = dx * MAX_TILT * amount
                    rotationX = -dy * MAX_TILT * amount
                }
                cameraDistance = CAMERA * density
            }.combinedClickable(
                interactionSource = source,
                indication = null,
                onClickLabel = onClickLabel,
                onLongClick = onLongClick,
                onClick = {
                    // After the press has shown (at once for TalkBack, which doesn't press).
                    val wait = held()
                    if (wait == 0L) {
                        onClick()
                    } else {
                        scope.launch {
                            delay(wait)
                            onClick()
                        }
                    }
                },
            )
    }

private const val TILT_MS = 120
private const val PRESS_IN_MS = 50
private const val MIN_PRESS_MS = 90L
private const val PRESSED_ALPHA = 0.6f

/** Shorter than an action row: text, which goes in further to show. */
private val SMALL_ITEM = 64.dp
private const val PRESSED_SCALE_SMALL = 0.92f
private const val PRESSED_SCALE = 0.97f
private const val MAX_TILT = 6f
private const val CAMERA = 12f
