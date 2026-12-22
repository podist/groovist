// SPDX-License-Identifier: MIT
// The mini player, the now playing sheet and their controls, ported from podist's PlayerUi.kt
// and Sheet.kt (relicensed MIT with the rest of its look; see the roadmap).
package io.github.groovist.app

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import androidx.core.graphics.scale
import io.github.groovist.app.core.App
import io.github.groovist.app.core.PlaybackState
import io.github.groovist.app.core.PlayerState
import io.github.groovist.app.core.QueueTrack
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.util.Locale

/** What the player views show: the current track and where it is. */
data class Now(
    val track: QueueTrack,
    val playing: Boolean,
    val positionMs: Long,
    val durationMs: Long,
    /** Its place in its block, from 1: "track [number] of [of]". */
    val number: Int,
    val of: Int?,
)

/** The current track, or null with nothing queued. */
internal fun PlayerState.now(): Now? {
    val item = index?.let { queue.getOrNull(it.toInt()) } ?: return null
    return Now(
        track = item.track,
        playing = state == PlaybackState.PLAYING || state == PlaybackState.BUFFERING,
        positionMs = positionMs?.toLong() ?: 0L,
        durationMs = (durationMs ?: item.track.durationMs).toLong(),
        number = item.index.toInt() + 1,
        of = blockTracks?.toInt(),
    )
}

/** The track's artist; the album's when it has none. */
private fun artistOf(track: QueueTrack): String = track.artist.ifEmpty { track.albumArtist }

/** A one-line strip under every screen, no card. A tap or a swipe up opens now playing. */
@Composable
fun MiniPlayer(
    now: Now,
    controls: Controls,
    onOpen: () -> Unit,
) {
    val open by rememberUpdatedState(onOpen)
    Column(
        Modifier
            .fillMaxWidth()
            .background(Palette.background)
            .pointerInput(Unit) {
                var up = 0f
                detectVerticalDragGestures(onDragStart = { up = 0f }, onDragEnd = { if (up > MINI_SWIPE.toPx()) open() }) { change, dy ->
                    change.consume()
                    up -= dy
                }
            },
    ) {
        ProgressLine(now, Modifier.fillMaxWidth().height(2.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(
                Modifier
                    .weight(1f)
                    .clickable(onClickLabel = stringResource(R.string.now_playing_open), onClick = onOpen)
                    .padding(start = Space.margin, top = 10.dp, bottom = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Art(now.track.title, now.track.coverPath?.let { thumbnail(it) }, MINI_ART, bevel = false)
                Column(Modifier.padding(start = Space.rowGap)) {
                    BasicText(now.track.title, style = Type.item, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    BasicText(
                        listOf(artistOf(now.track), formatClock(now.positionMs)).filter { it.isNotEmpty() }.joinToString(" · "),
                        style = Type.meta,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            PlayPause(now, controls, target = MINI_TARGET, glyph = 32.dp)
        }
    }
}

private val MINI_ART = 56.dp
private val MINI_TARGET = 76.dp

/** How far up a swipe on the mini player goes to open now playing. */
private val MINI_SWIPE = 24.dp

/** Now playing slides up over the screen it was opened from; a drag or fling down closes it. */
@Composable
fun PlayerSheet(
    open: Boolean,
    onClose: () -> Unit,
    content: @Composable () -> Unit,
) {
    // 0 open, 1 closed (fully below).
    val offset = remember { Animatable(1f) }
    var shown by remember { mutableStateOf(false) }
    val still = animationsOff()
    val close by rememberUpdatedState(onClose)
    val isOpen by rememberUpdatedState(open)
    LaunchedEffect(open) {
        if (open) {
            shown = true
            if (still) offset.snapTo(0f) else offset.animateTo(0f, tween(SLIDE_MS))
        } else {
            // Gone at the end, also if something cut the slide short.
            try {
                if (still) offset.snapTo(1f) else offset.animateTo(1f, tween(SLIDE_MS))
            } finally {
                shown = false
            }
        }
    }
    if (!shown) return
    val scope = rememberCoroutineScope()
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val height by rememberUpdatedState(with(LocalDensity.current) { maxHeight.toPx() }.coerceAtLeast(1f))
        val flingSpeed = with(LocalDensity.current) { FLING.toPx() }

        fun settle(closing: Boolean) {
            if (closing) {
                close()
            } else {
                scope.launch { if (still) offset.snapTo(0f) else offset.animateTo(0f, tween(SLIDE_MS)) }
            }
        }
        // A list inside (the queue) takes vertical drags first: pulled down past its top, the
        // sheet follows, and pushed back up, the sheet goes up before the list scrolls.
        val nested =
            remember {
                object : NestedScrollConnection {
                    fun drag(dy: Float): Offset {
                        if (!isOpen) return Offset.Zero
                        val before = offset.value
                        val after = (before + dy / height).coerceIn(0f, 1f)
                        scope.launch { offset.snapTo(after) }
                        return Offset(0f, (after - before) * height)
                    }

                    override fun onPreScroll(
                        available: Offset,
                        source: NestedScrollSource,
                    ) = if (available.y < 0 &&
                        offset.value > 0f &&
                        source == NestedScrollSource.UserInput
                    ) {
                        drag(available.y)
                    } else {
                        Offset.Zero
                    }

                    override fun onPostScroll(
                        consumed: Offset,
                        available: Offset,
                        source: NestedScrollSource,
                    ) = if (available.y > 0 && source == NestedScrollSource.UserInput) drag(available.y) else Offset.Zero

                    override suspend fun onPreFling(available: Velocity): Velocity {
                        // Pulled down: settle, and the list doesn't fling.
                        if (!isOpen || offset.value == 0f) return Velocity.Zero
                        settle(offset.value > CLOSE_AT || available.y > flingSpeed)
                        return available
                    }
                }
            }
        Box(
            Modifier
                .fillMaxSize()
                .graphicsLayer { translationY = offset.value * height }
                .nestedScroll(nested)
                // Takes every touch, so none reaches the screen underneath. It only watches,
                // consuming nothing, so its controls work as before.
                .pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent() } }
                .pointerInput(Unit) {
                    val velocity = VelocityTracker()
                    detectVerticalDragGestures(
                        onDragStart = { velocity.resetTracking() },
                        // Closing already: a drag doesn't hold it.
                        onDragEnd = {
                            if (isOpen) settle(offset.value > CLOSE_AT || velocity.calculateVelocity().y > flingSpeed)
                        },
                        onDragCancel = { if (isOpen) settle(false) },
                    ) { change, dy ->
                        if (!isOpen) return@detectVerticalDragGestures
                        change.consume()
                        velocity.addPosition(change.uptimeMillis, change.position)
                        scope.launch { offset.snapTo((offset.value + dy / height).coerceIn(0f, 1f)) }
                    }
                }.background(Palette.background),
        ) { content() }
    }
}

private const val SLIDE_MS = 250

/** Let go below this fraction of the way down: it closes. */
private const val CLOSE_AT = 0.25f

/** Let go moving down at least this fast (per second): a fling, it closes. */
private val FLING = 500.dp

/**
 * Now playing (PLY-9): the artist as a ghost title bleeding off the right edge, the art on
 * its reflection over the same art blurred and darkened, the track title (opens its
 * details) and the album (opens it), the seek bar and times, "track N of M" with the format
 * line and the signal path (open the details), and back · play/pause · forward in thin
 * rings. `⋮` at the top right offers `next album` (QUE-9).
 */
@Composable
fun NowPlayingScreen(
    core: App,
    now: Now?,
    player: StateFlow<PlayerState?>?,
    controls: Controls,
    openAlbum: (Long) -> Unit,
    openTrack: (Long) -> Unit,
    /** The queue pane (QUE-8): shown while it's the page on screen. */
    queue: @Composable (shown: Boolean) -> Unit,
) {
    if (now == null) {
        BasicText(stringResource(R.string.now_playing_nothing), style = Type.body, modifier = Modifier.padding(Space.margin))
        return
    }
    val track = now.track
    val bitmap = track.coverPath?.let { thumbnail(it) }
    val details = produceTrackFormat(core, track.id)
    val path = signalPath(core, player) { it == track.id }
    var menu by remember { mutableStateOf(false) }
    // `now playing · queue` (the user's choice): the queue is part of the player. Opens on now
    // playing every time.
    val pivot = rememberPivotState(PLAYER_PAGES, 0)
    val labels = listOf(stringResource(R.string.now_playing_page), stringResource(R.string.now_playing_queue))
    Box(Modifier.fillMaxSize()) {
        BlurredBackdrop(bitmap, Modifier.fillMaxSize())
        PivotScreen(labels, pivot, Modifier.fillMaxSize(), header = Type.header, reflection = false) { p ->
            if (p.mod(PLAYER_PAGES) == 1) {
                queue(pivot.pivotPage(PLAYER_PAGES) == 1)
            } else {
                Column(Modifier.fillMaxSize().padding(bottom = 20.dp)) {
                    // The top gives way first: everything below keeps its size, so the art shrinks
                    // (and the ghost clips) before a long title or a large font pushes the controls
                    // off the screen.
                    Box(Modifier.weight(1f).clipToBounds()) {
                        Column(Modifier.fillMaxSize()) {
                            // Decoration: the artist is read out below.
                            BasicText(
                                artistOf(track).lowercase(),
                                style = Type.display.copy(color = GHOST, fontSize = GHOST_SIZE),
                                maxLines = 1,
                                softWrap = false,
                                overflow = TextOverflow.Clip,
                                modifier = Modifier.padding(start = Space.margin).clearAndSetSemantics {},
                            )
                            // Centred, standing on its reflection. A double tap plays or pauses.
                            val current by rememberUpdatedState(now)
                            BoxWithConstraints(
                                Modifier
                                    .weight(1f)
                                    .fillMaxWidth()
                                    .padding(horizontal = Space.margin),
                                contentAlignment = Alignment.Center,
                            ) {
                                val side =
                                    minOf(maxWidth, reflectedSide(maxHeight)).coerceAtLeast(0.dp)
                                Column(
                                    Modifier
                                        .clearAndSetSemantics {}
                                        .pointerInput(controls) { detectTapGestures(onDoubleTap = { toggle(current, controls) }) },
                                ) {
                                    Art(track.album, bitmap, side)
                                    Reflection(track.album, bitmap, side, PAGE_REFLECTION)
                                }
                            }
                        }
                        MoreButton(Modifier.align(Alignment.TopEnd)) { menu = true }
                    }
                    Column(Modifier.padding(horizontal = Space.margin)) {
                        BasicText(
                            track.title,
                            style = Type.title,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                            modifier =
                                Modifier
                                    .fillMaxWidth()
                                    .semantics { role = Role.Button }
                                    .tiltPressable { openTrack(track.id) }
                                    .padding(top = 8.dp, bottom = 6.dp),
                        )
                        Box(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = Space.touch)
                                .semantics { role = Role.Button }
                                .tiltPressable { openAlbum(track.albumId) },
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            BasicText(
                                listOf(albumTitle(track.album), artistOf(track)).filter { it.isNotEmpty() }.joinToString(" · "),
                                style = Type.item.copy(color = Palette.secondary),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        SeekBar(now, controls)
                        Row(Modifier.fillMaxWidth()) {
                            BasicText(formatClock(now.positionMs), style = Type.meta, modifier = Modifier.weight(1f))
                            BasicText(
                                stringResource(R.string.now_playing_left, formatClock((now.durationMs - now.positionMs).coerceAtLeast(0))),
                                style = Type.meta.copy(textAlign = TextAlign.End),
                                modifier = Modifier.weight(1f),
                            )
                        }
                        // "track 3 of 11 · FLAC · 24-bit · 96 kHz", then the signal path: both open the
                        // track's details (DET-6, DET-4).
                        Column(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = Space.touch)
                                .semantics { role = Role.Button }
                                .tiltPressable { openTrack(track.id) }
                                .padding(vertical = 6.dp),
                            verticalArrangement = Arrangement.Center,
                        ) {
                            val place = now.of?.let { stringResource(R.string.now_playing_track_of, now.number, it) }
                            BasicText(
                                listOfNotNull(place, details).joinToString(" · "),
                                style = Type.meta,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            path?.let { signalLine(it) }?.let {
                                BasicText(it, style = Type.meta, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                        Spacer(Modifier.height(8.dp))
                        // The controls row spans the width, targets touching, no dead zones.
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Control(
                                stringResource(R.string.now_playing_previous),
                                88.dp,
                                controls.previous,
                                Modifier.weight(1f),
                                glyph = 24.dp,
                                ring = 60.dp,
                            ) {
                                drawSkip(back = true)
                            }
                            PlayPause(now, controls, target = 96.dp, glyph = 30.dp, ring = 84.dp)
                            Control(
                                stringResource(R.string.now_playing_next),
                                88.dp,
                                controls.next,
                                Modifier.weight(1f),
                                glyph = 24.dp,
                                ring = 60.dp,
                            ) {
                                drawSkip(back = false)
                            }
                        }
                    }
                }
            }
        }
        if (menu) {
            Menu(listOf(stringResource(R.string.action_next_album) to controls.nextAlbum)) { menu = false }
        }
    }
}

/** The track's format line ("FLAC · 24-bit · 96 kHz"), read off the main thread; null until then or unknown. */
@Composable
private fun produceTrackFormat(
    core: App,
    id: Long,
): String? {
    val format by produceState<io.github.groovist.app.core.AudioFormat?>(null, id) {
        value = withContext(Dispatchers.IO) { runCatching { core.trackDetails(id)?.format }.getOrNull() }
    }
    return format?.let { formatText(it.codec, it.bitDepth, it.sampleRate) }
}

/** `⋮`: more for what's playing. */
@Composable
private fun MoreButton(
    modifier: Modifier,
    onClick: () -> Unit,
) {
    Control(stringResource(R.string.now_playing_more), Space.touch, onClick, modifier, glyph = 20.dp) {
        val r = size.width * 0.09f
        for (y in listOf(0.2f, 0.5f, 0.8f)) drawCircle(Palette.primary, radius = r, center = Offset(size.width / 2, size.height * y))
    }
}

/** A short menu dropping from the top right: text actions on black. Each closes it. */
@Composable
private fun Menu(
    actions: List<Pair<String, () -> Unit>>,
    dismiss: () -> Unit,
) {
    Popup(alignment = Alignment.TopEnd, onDismissRequest = dismiss, properties = PopupProperties(focusable = true)) {
        // As wide as its longest action.
        Column(
            Modifier
                .padding(top = Space.touch, end = Space.margin / 2)
                .width(IntrinsicSize.Max)
                .widthIn(min = MENU_WIDTH)
                .background(Palette.background)
                .border(1.dp, Palette.ghost),
        ) {
            for ((label, act) in actions) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = Space.touch)
                        .semantics { role = Role.Button }
                        .tiltPressable {
                            act()
                            dismiss()
                        }.padding(horizontal = Space.margin),
                    contentAlignment = Alignment.CenterStart,
                ) { BasicText(label, style = Type.item) }
            }
        }
    }
}

private val MENU_WIDTH = 180.dp

private const val PLAYER_PAGES = 2

/** The progress line: 2 dp, accent over a dark track. */
@Composable
private fun ProgressLine(
    now: Now,
    modifier: Modifier,
) {
    val fraction = fraction(now)
    val color = accent
    Canvas(modifier) {
        drawRect(Palette.ghost)
        drawRect(color, size = size.copy(width = size.width * fraction))
    }
}

/** The progress line with a 48 dp touch strip: tap or drag to seek. */
@Composable
private fun SeekBar(
    now: Now,
    controls: Controls,
) {
    var dragged by remember { mutableStateOf<Float?>(null) }
    val shown = dragged ?: fraction(now)
    val description = stringResource(R.string.now_playing_seek)
    // Read fresh in the gestures: they live as long as the bar.
    val duration by rememberUpdatedState(now.durationMs)
    val seek by rememberUpdatedState(controls.seekTo)

    fun seekTo(fraction: Float) {
        val d = duration
        if (d > 0) seek((fraction * d).toLong())
    }
    Box(
        Modifier
            .fillMaxWidth()
            .height(48.dp)
            // TalkBack: where it is, and swipe up/down (or set) to move.
            .semantics {
                contentDescription = description
                if (duration > 0) {
                    // Whole percent: fewer updates for TalkBack to announce while it plays.
                    progressBarRangeInfo = ProgressBarRangeInfo(Math.round(shown * PERCENT) / PERCENT, 0f..1f, steps = 0)
                    setProgress { target ->
                        seekTo(target.coerceIn(0f, 1f))
                        true
                    }
                }
            }.pointerInput(Unit) {
                detectTapGestures { offset -> seekTo(offset.x / size.width) }
            }.pointerInput(Unit) {
                try {
                    detectHorizontalDragGestures(
                        onDragEnd = {
                            dragged?.let(::seekTo)
                            dragged = null
                        },
                        onDragCancel = { dragged = null },
                    ) { change, _ ->
                        dragged = (change.position.x / size.width).coerceIn(0f, 1f)
                    }
                } finally {
                    dragged = null
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        val color = accent
        Canvas(Modifier.fillMaxWidth().height(2.dp)) {
            drawRect(Palette.ghost)
            drawRect(color, size = size.copy(width = size.width * shown))
        }
    }
}

@Composable
private fun PlayPause(
    now: Now,
    controls: Controls,
    target: Dp,
    glyph: Dp,
    ring: Dp? = null,
) {
    val label = stringResource(if (now.playing) R.string.now_playing_pause else R.string.now_playing_play)
    Control(label, target, { toggle(now, controls) }, glyph = glyph, ring = ring) {
        if (now.playing) drawPause() else drawPlay()
    }
}

private fun toggle(
    now: Now,
    controls: Controls,
) = if (now.playing) controls.pause() else controls.play()

/** A glyph in a touch target; with [ring], inside a thin circle (Zune's controls). */
@Composable
private fun Control(
    label: String,
    target: Dp,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    glyph: Dp = target * 0.55f,
    ring: Dp? = null,
    draw: DrawScope.() -> Unit,
) {
    Box(
        modifier
            .widthIn(min = target)
            .height(target)
            .clickable(onClickLabel = label, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        if (ring != null) {
            Canvas(Modifier.size(ring)) {
                val stroke = RING_STROKE.toPx()
                drawCircle(Palette.primary, radius = (size.minDimension - stroke) / 2, style = Stroke(stroke))
            }
        }
        Canvas(Modifier.size(glyph), onDraw = draw)
    }
}

private val RING_STROKE = 2.dp

private const val PERCENT = 100f

/** The ghost title: larger than a pivot header, background more than text; faint white over the backdrop. */
private val GHOST_SIZE = 80.sp
private val GHOST = Color.White.copy(alpha = 0.16f)

private fun DrawScope.drawPlay() {
    val p =
        Path().apply {
            moveTo(size.width * 0.15f, 0f)
            lineTo(size.width * 0.95f, size.height / 2)
            lineTo(size.width * 0.15f, size.height)
            close()
        }
    drawPath(p, Palette.primary)
}

private fun DrawScope.drawPause() {
    val bar = size.width * 0.28f
    drawRect(Palette.primary, topLeft = Offset(size.width * 0.12f, 0f), size = size.copy(width = bar))
    drawRect(Palette.primary, topLeft = Offset(size.width * 0.60f, 0f), size = size.copy(width = bar))
}

/** Two arrowheads pointing back or forward. */
private fun DrawScope.drawSkip(back: Boolean) {
    fun head(from: Float) {
        val w = size.width / 2
        val x0 = if (back) from + w else from
        val x1 = if (back) from else from + w
        drawPath(
            Path().apply {
                moveTo(x0, size.height * 0.15f)
                lineTo(x1, size.height / 2)
                lineTo(x0, size.height * 0.85f)
                close()
            },
            Palette.primary,
        )
    }
    head(0f)
    head(size.width / 2)
}

private fun fraction(now: Now): Float = if (now.durationMs <= 0) 0f else (now.positionMs.toFloat() / now.durationMs).coerceIn(0f, 1f)

/** `m:ss` or `h:mm:ss`. */
fun formatClock(ms: Long): String {
    val total = (ms.coerceAtLeast(0) / 1000)
    val h = total / 3600
    val m = total % 3600 / 60
    val s = total % 60
    return if (h > 0) String.format(Locale.ROOT, "%d:%02d:%02d", h, m, s) else String.format(Locale.ROOT, "%d:%02d", m, s)
}

/**
 * [bitmap] blurred for a backdrop: halved step by step (bilinear filtering averages each 2x2
 * block, so every source pixel counts) down to a few pixels, then drawn large with bilinear
 * filtering. Off the main thread.
 */
@Composable
private fun rememberBlurred(bitmap: ImageBitmap?): ImageBitmap? =
    produceState<ImageBitmap?>(null, bitmap) {
        value =
            bitmap?.let {
                withContext(Dispatchers.Default) {
                    var b = it.asAndroidBitmap()
                    while (maxOf(b.width, b.height) > BLUR_EDGE * 2) {
                        b = b.scale((b.width / 2).coerceAtLeast(1), (b.height / 2).coerceAtLeast(1))
                    }
                    val long = maxOf(b.width, b.height)
                    b.scale((b.width * BLUR_EDGE / long).coerceAtLeast(1), (b.height * BLUR_EDGE / long).coerceAtLeast(1)).asImageBitmap()
                }
            }
    }.value

private const val BLUR_EDGE = 10

/** The art blurred across the whole screen, darkened, and darker still toward the controls so text stays readable. */
@Composable
private fun BlurredBackdrop(
    bitmap: ImageBitmap?,
    modifier: Modifier,
) {
    val blurred = rememberBlurred(bitmap) ?: return
    Box(modifier) {
        Image(blurred, null, Modifier.matchParentSize(), contentScale = ContentScale.Crop, filterQuality = FilterQuality.Low)
        Canvas(Modifier.matchParentSize()) {
            drawRect(Color.Black.copy(alpha = BACKDROP_DIM))
            drawRect(Brush.verticalGradient(listOf(Color.Transparent, Color.Black), startY = size.height * 0.45f))
        }
    }
}

private const val BACKDROP_DIM = 0.55f
