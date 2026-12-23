// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/**
 * The player's one surface, shared by the sheet, the mini player and now playing: how far
 * open it is (0 the mini player, 1 now playing), and where the two covers sit in it, so the
 * cover can fly from one to the other as it opens and closes.
 */
@Stable
class PlayerMorph {
    internal val progress = Animatable(0f)
    internal var sheet: LayoutCoordinates? = null
    internal var mini by mutableStateOf(Rect.Zero)
    internal var big by mutableStateOf(Rect.Zero)

    /** Moving, with both covers placed: the one in flight is drawn and the two in place hidden. */
    val drawing: Boolean
        get() = progress.value > 0f && progress.value < 1f && mini != Rect.Zero && big != Rect.Zero
}

/** Reports where this sits in [morph]'s sheet. */
internal fun Modifier.placedIn(
    morph: PlayerMorph,
    set: (Rect) -> Unit,
): Modifier =
    onGloballyPositioned { c ->
        morph.sheet?.takeIf { it.isAttached }?.let { set(it.localBoundingBoxOf(c, clipBounds = false)) }
    }

/**
 * The player, over every screen (PLY-9): collapsed, the mini player along the bottom; open,
 * now playing. Both stand on the same blurred art, the sheet rising from the mini player's
 * place. Opening, the mini player fades, the cover grows from its thumbnail to its place,
 * and now playing fades in; closing runs it backwards. A tap on the mini player or a swipe
 * up opens it; ⌄, back, or a drag or fling down closes it.
 */
@Composable
fun PlayerSheet(
    open: Boolean,
    onOpen: () -> Unit,
    onClose: () -> Unit,
    morph: PlayerMorph,
    cover: ImageBitmap?,
    coverTitle: String,
    onMiniHeight: (Int) -> Unit,
    mini: @Composable () -> Unit,
    content: @Composable () -> Unit,
) {
    val progress = morph.progress
    val still = animationsOff()
    val scope = rememberCoroutineScope()
    val isOpen by rememberUpdatedState(open)
    val opened by rememberUpdatedState(onOpen)
    val closed by rememberUpdatedState(onClose)
    LaunchedEffect(open) {
        val target = if (open) 1f else 0f
        if (still) progress.snapTo(target) else progress.animateTo(target, tween(SLIDE_MS))
    }
    var miniHeight by remember { mutableStateOf(0) }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // How far the sheet travels: from the mini player's top to the screen's.
        val range by rememberUpdatedState((constraints.maxHeight - miniHeight).toFloat().coerceAtLeast(1f))
        val flingSpeed = with(LocalDensity.current) { FLING.toPx() }

        fun settle(toOpen: Boolean) {
            if (toOpen != isOpen) {
                if (toOpen) opened() else closed()
            } else {
                scope.launch {
                    val target = if (toOpen) 1f else 0f
                    if (still) progress.snapTo(target) else progress.animateTo(target, tween(SLIDE_MS))
                }
            }
        }

        // Moves the sheet with a finger (down is positive); returns how much of [dy] it took.
        fun drag(dy: Float): Float {
            val before = progress.value
            val after = (before - dy / range).coerceIn(0f, 1f)
            scope.launch(start = CoroutineStart.UNDISPATCHED) { progress.snapTo(after) }
            return (before - after) * range
        }

        // Let go: a fling decides; otherwise it closes once pulled a quarter of the way down,
        // and opens once raised a quarter of the way up.
        fun release(vy: Float) =
            settle(
                when {
                    vy < -flingSpeed -> true
                    vy > flingSpeed -> false
                    isOpen -> progress.value > 1f - CLOSE_AT
                    else -> progress.value > CLOSE_AT
                },
            )

        // A list inside (the queue) takes vertical drags first: pulled down past its top, the
        // sheet follows, and pushed back up, the sheet goes up before the list scrolls.
        val nested =
            remember {
                object : NestedScrollConnection {
                    override fun onPreScroll(
                        available: Offset,
                        source: NestedScrollSource,
                    ) = if (available.y < 0 && progress.value < 1f && source == NestedScrollSource.UserInput) {
                        Offset(0f, drag(available.y))
                    } else {
                        Offset.Zero
                    }

                    override fun onPostScroll(
                        consumed: Offset,
                        available: Offset,
                        source: NestedScrollSource,
                    ) = if (available.y > 0 && source == NestedScrollSource.UserInput) Offset(0f, drag(available.y)) else Offset.Zero

                    override suspend fun onPreFling(available: Velocity): Velocity {
                        // Pulled down: settle, and the list doesn't fling.
                        if (progress.value == 1f) return Velocity.Zero
                        release(available.y)
                        return available
                    }
                }
            }
        val showMini by remember { derivedStateOf { progress.value < MINI_GONE } }
        val showContent by remember { derivedStateOf { progress.value > 0f || isOpen } }
        Box(
            Modifier
                .fillMaxSize()
                .graphicsLayer { translationY = (1f - progress.value) * range }
                .onGloballyPositioned { morph.sheet = it }
                .nestedScroll(nested)
                // Takes every touch, so none reaches the screen underneath. It only watches,
                // consuming nothing, so its controls work as before.
                .pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent() } }
                .pointerInput(Unit) {
                    val velocity = VelocityTracker()
                    detectVerticalDragGestures(
                        onDragStart = { velocity.resetTracking() },
                        onDragEnd = { release(velocity.calculateVelocity().y) },
                        onDragCancel = { settle(isOpen) },
                    ) { change, dy ->
                        change.consume()
                        velocity.addPosition(change.uptimeMillis, change.position)
                        drag(dy)
                    }
                }.background(Palette.background),
        ) {
            BlurredBackdrop(cover, Modifier.fillMaxSize())
            if (showContent) {
                Box(
                    Modifier
                        .fillMaxSize()
                        .graphicsLayer { alpha = ((progress.value - CONTENT_FROM) / (1f - CONTENT_FROM)).coerceIn(0f, 1f) },
                ) { content() }
            }
            if (showMini) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .onSizeChanged {
                            miniHeight = it.height
                            onMiniHeight(it.height)
                        }.graphicsLayer { alpha = (1f - progress.value / MINI_GONE).coerceIn(0f, 1f) },
                ) { mini() }
            }
            if (morph.drawing) {
                // The cover in flight, from the thumbnail's place to now playing's.
                val at = lerp(morph.mini, morph.big, progress.value)
                val side = with(LocalDensity.current) { at.width.toDp() }
                Box(Modifier.offset { IntOffset(at.left.roundToInt(), at.top.roundToInt()) }) {
                    Art(coverTitle, cover, side, bevel = progress.value > 0.5f)
                }
            }
        }
    }
}

private const val SLIDE_MS = 300

/** Let go this fraction of the way from where it started: it goes on to the other end. */
private const val CLOSE_AT = 0.25f

/** Let go moving at least this fast (per second): a fling, it goes that way. */
private val FLING = 500.dp

/** The mini player is gone by this far open. */
private const val MINI_GONE = 0.3f

/** Now playing fades in from this far open. */
private const val CONTENT_FROM = 0.35f
