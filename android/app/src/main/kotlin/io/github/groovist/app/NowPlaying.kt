// SPDX-License-Identifier: MIT
// The mini player, the now playing sheet and their controls, ported from podist's PlayerUi.kt
// and Sheet.kt (relicensed MIT with the rest of its look; see the roadmap).
package io.github.groovist.app

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitHorizontalTouchSlopOrCancellation
import androidx.compose.foundation.gestures.detectTapGestures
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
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
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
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
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.util.Locale
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.roundToInt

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
internal fun artistOf(track: QueueTrack): String = track.artist.ifEmpty { track.albumArtist }

/**
 * The now playing sheet collapsed: a one-line strip under every screen, no card, over the
 * player's blurred art. A tap opens now playing (a swipe up is the sheet's).
 */
@Composable
fun MiniPlayer(
    now: Now,
    controls: Controls,
    morph: PlayerMorph,
    onOpen: () -> Unit,
) {
    Column(Modifier.fillMaxWidth()) {
        ProgressLine(now, Modifier.fillMaxWidth().height(2.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(
                Modifier
                    .weight(1f)
                    .clickable(onClickLabel = stringResource(R.string.now_playing_open), onClick = onOpen)
                    .padding(start = Space.margin, top = 10.dp, bottom = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                // The morph draws it while the sheet moves.
                Box(Modifier.placedIn(morph) { morph.mini = it }.graphicsLayer { alpha = if (morph.drawing) 0f else 1f }) {
                    Art(now.track.title, now.track.coverPath?.let { thumbnail(it) }, MINI_ART, bevel = false)
                }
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

internal val MINI_ART = 56.dp
private val MINI_TARGET = 76.dp

/**
 * Now playing (PLY-9): the artist as a ghost title bleeding off the right edge, the art on
 * its reflection over the same art blurred and darkened, the track title (opens its
 * details) and the album (opens it), the seek bar and times, "track N of M" with the format
 * line and the signal path (open the details), and back · play/pause · forward in thin
 * rings. `⋮` at the top right offers `next album` (QUE-9), the waveform (PLY-13) and the
 * lyrics in place of the art (PLY-14).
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
    morph: PlayerMorph,
    /** The header bar's ⌄: back to the mini player. */
    close: () -> Unit,
) {
    if (now == null) {
        // The queue emptied under it: ⌄ still there to leave.
        Column {
            Row(Modifier.padding(horizontal = Space.margin / 2)) { ShrinkButton(close) }
            BasicText(stringResource(R.string.now_playing_nothing), style = Type.body, modifier = Modifier.padding(Space.margin))
        }
        return
    }
    val track = now.track
    val bitmap = track.coverPath?.let { thumbnail(it) }
    val details = produceTrackFormat(core, track.id)
    val path = signalPath(core, player) { it == track.id }
    var menu by remember { mutableStateOf(false) }
    // The `⋮` actions in the art's place, from a long press on the art or lyrics: in the thumb's reach.
    var artActions by remember { mutableStateOf(false) }
    var scrub by remember { mutableStateOf<Scrub?>(null) }
    // The waveform in place of the seek line (PLY-13), shown or hidden from `⋮` and kept.
    var waveform by remember { mutableStateOf(false) }
    LaunchedEffect(core, LocalImports.current) {
        waveform = withContext(Dispatchers.IO) { runCatching { core.setting(WAVEFORM_KEY) }.getOrNull() == SHOWN }
    }
    // Decoded in Rust once a track (a while for a long one): the line until then. One set of
    // bars for each scrub speed, finer as it zooms in (PLY-12), all from that one decode.
    val peaks by produceState<List<List<Float>>?>(null, track.id, waveform) {
        // Not the last track's while this one decodes.
        value = null
        value =
            if (waveform) {
                withContext(Dispatchers.IO) {
                    runCatching { SCRUB_SPEEDS.map { core.waveform(track.id, zoomBins(it)) } }.getOrNull()?.takeIf { it[0].isNotEmpty() }
                }
            } else {
                null
            }
    }
    // The lyrics in place of the art (PLY-14), shown or hidden from `⋮` and kept.
    var lyrics by remember { mutableStateOf(false) }
    LaunchedEffect(core, LocalImports.current) {
        lyrics = withContext(Dispatchers.IO) { runCatching { core.setting(LYRICS_KEY) }.getOrNull() == SHOWN }
    }
    val scope = rememberCoroutineScope()
    // `now playing · queue` (the user's choice): the queue is part of the player. Opens on now
    // playing every time.
    val pivot = rememberPivotState(PLAYER_PAGES, 0)
    // Off now playing's page, the art's actions close: back then closes the sheet, as it looks it should.
    val page = pivot.pivotPage(PLAYER_PAGES)
    LaunchedEffect(page) { if (page != 0) artActions = false }
    BackHandler(enabled = artActions && page == 0) { artActions = false }
    val actions: List<Pair<String, () -> Unit>> =
        listOf(
            stringResource(R.string.action_next_album) to controls.nextAlbum,
            stringResource(if (waveform) R.string.action_hide_waveform else R.string.action_show_waveform) to {
                waveform = !waveform
                // Off the main thread; quick toggles race, so the last one wins.
                scope.launch(Dispatchers.IO) {
                    settingWrites.withLock {
                        runCatching { core.setSetting(WAVEFORM_KEY, if (waveform) SHOWN else HIDDEN) }
                    }
                }
            },
            stringResource(if (lyrics) R.string.action_show_cover else R.string.action_show_lyrics) to {
                lyrics = !lyrics
                scope.launch(Dispatchers.IO) {
                    settingWrites.withLock {
                        runCatching { core.setSetting(LYRICS_KEY, if (lyrics) SHOWN else HIDDEN) }
                    }
                }
            },
        )
    val labels = listOf(stringResource(R.string.now_playing_page), stringResource(R.string.now_playing_queue))
    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            // The header bar (the user's choice): ⌄ back to the mini player at the left, `⋮` at the
            // right (later cast beside it).
            Row(Modifier.fillMaxWidth().padding(horizontal = Space.margin / 2), verticalAlignment = Alignment.CenterVertically) {
                ShrinkButton(close)
                Spacer(Modifier.weight(1f))
                MoreButton(Modifier) { menu = true }
            }
            PivotScreen(labels, pivot, Modifier.fillMaxWidth().weight(1f), header = Type.header, reflection = false) { p ->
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
                                if (lyrics) {
                                    // A long press shows the `⋮` actions in its place, as on the art. The pane
                                    // stays, hidden under them, so closing them doesn't look the lyrics up again.
                                    Box(Modifier.weight(1f).fillMaxWidth()) {
                                        LyricsPane(
                                            core,
                                            track.id,
                                            now.positionMs,
                                            Modifier
                                                .fillMaxSize()
                                                .graphicsLayer { alpha = if (artActions) 0f else 1f }
                                                .then(if (artActions) Modifier.clearAndSetSemantics {} else Modifier)
                                                .pointerInput(Unit) {
                                                    detectTapGestures(onLongPress = { artActions = true })
                                                },
                                        )
                                        if (artActions) ArtActions(actions, Modifier.matchParentSize()) { artActions = false }
                                    }
                                } else if (artActions) {
                                    ArtActions(actions, Modifier.weight(1f).fillMaxWidth()) { artActions = false }
                                } else {
                                    // Centred, standing on its reflection. A double tap plays or pauses; a long
                                    // press shows the `⋮` actions in its place.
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
                                                .pointerInput(controls) {
                                                    detectTapGestures(
                                                        onDoubleTap = { toggle(current, controls) },
                                                        onLongPress = { artActions = true },
                                                    )
                                                },
                                        ) {
                                            // The morph draws it while the sheet moves; once it's gone (the
                                            // queue page on screen) nothing flies to it.
                                            DisposableEffect(morph) { onDispose { morph.big = Rect.Zero } }
                                            Box(
                                                Modifier.placedIn(morph) { morph.big = it }.graphicsLayer {
                                                    alpha =
                                                        if (morph.drawing) 0f else 1f
                                                },
                                            ) {
                                                Art(track.album, bitmap, side)
                                            }
                                            Reflection(track.album, bitmap, side, PAGE_REFLECTION)
                                        }
                                    }
                                }
                            }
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
                                // Scrubbing: the speed in its place, right over the finger's work (PLY-12);
                                // below the bar instead while the finger is above it.
                                val line =
                                    scrub?.takeUnless { it.above }?.let { stringResource(SCRUB_LABELS[it.speed]) }
                                        ?: listOf(albumTitle(track.album), artistOf(track)).filter { it.isNotEmpty() }.joinToString(" · ")
                                BasicText(
                                    line,
                                    style = Type.item.copy(color = if (scrub?.above == false) Palette.primary else Palette.secondary),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            SeekBar(now, controls, peaks, scrub) { scrub = it }
                            // Following a scrub, to the second.
                            val position = scrub?.let { (it.at * now.durationMs).toLong() } ?: now.positionMs
                            Row(Modifier.fillMaxWidth()) {
                                BasicText(formatClock(position), style = Type.meta, modifier = Modifier.weight(1f))
                                BasicText(
                                    stringResource(
                                        R.string.now_playing_left,
                                        formatClock((now.durationMs - position).coerceAtLeast(0)),
                                    ),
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
                                val speed = scrub?.takeIf { it.above }?.let { stringResource(SCRUB_LABELS[it.speed]) }
                                BasicText(
                                    speed ?: listOfNotNull(place, details).joinToString(" · "),
                                    // The line's own size, so the controls below don't move.
                                    style = if (speed != null) Type.meta.copy(color = Palette.primary) else Type.meta,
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
        }
        if (menu) Menu(actions) { menu = false }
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

/** `⋮`: more for what's playing, or for a page (its shuffles). */
@Composable
internal fun MoreButton(
    modifier: Modifier,
    onClick: () -> Unit,
) {
    Control(stringResource(R.string.now_playing_more), Space.touch, onClick, modifier, glyph = 20.dp) {
        val r = size.width * 0.09f
        for (y in listOf(0.2f, 0.5f, 0.8f)) drawCircle(Palette.primary, radius = r, center = Offset(size.width / 2, size.height * y))
    }
}

/** ⌄: shrinks now playing back to the mini player. */
@Composable
private fun ShrinkButton(onClick: () -> Unit) {
    Control(stringResource(R.string.now_playing_shrink), Space.touch, onClick, glyph = 20.dp) {
        val stroke = 2.dp.toPx()
        val path =
            Path().apply {
                moveTo(size.width * 0.1f, size.height * 0.32f)
                lineTo(size.width * 0.5f, size.height * 0.68f)
                lineTo(size.width * 0.9f, size.height * 0.32f)
            }
        drawPath(path, Palette.primary, style = Stroke(stroke, cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
}

/**
 * A short menu dropping from the top right (or, [up], rising from the bottom right): text actions
 * on black. Each closes it. [inset] keeps it in from its parent's right edge.
 */
@Composable
internal fun Menu(
    actions: List<Pair<String, () -> Unit>>,
    inset: Dp = Space.margin / 2,
    up: Boolean = false,
    dismiss: () -> Unit,
) {
    Popup(
        alignment = if (up) Alignment.BottomEnd else Alignment.TopEnd,
        onDismissRequest = dismiss,
        properties = PopupProperties(focusable = true),
    ) {
        // As wide as its longest action.
        Column(
            Modifier
                .padding(top = if (up) 0.dp else Space.touch, bottom = if (up) Space.touch else 0.dp, end = inset)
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

/**
 * The `⋮` actions as text buttons in the art's place. Each closes them, as does a tap off them or back.
 */
@Composable
private fun ArtActions(
    actions: List<Pair<String, () -> Unit>>,
    modifier: Modifier,
    dismiss: () -> Unit,
) {
    // Centred when they fit; scrolling when the space is short (a large font or a long title).
    BoxWithConstraints(modifier.pointerInput(Unit) { detectTapGestures { dismiss() } }) {
        Column(
            Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .heightIn(min = maxHeight)
                .padding(horizontal = Space.margin),
            verticalArrangement = Arrangement.Center,
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            for ((label, act) in actions) {
                Box(
                    Modifier
                        .heightIn(min = Space.touch)
                        .semantics { role = Role.Button }
                        .tiltPressable {
                            act()
                            dismiss()
                        }.padding(horizontal = Space.margin),
                    contentAlignment = Alignment.Center,
                ) { BasicText(label, style = Type.title) }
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
    // The waveform's peaks, from 0 to 1, at each scrub speed's zoom; null for the line.
    peaks: List<List<Float>>?,
    scrub: Scrub?,
    onScrub: (Scrub?) -> Unit,
) {
    val shown = scrub?.at ?: fraction(now)
    val scrubbing by rememberUpdatedState(onScrub)
    val description = stringResource(R.string.now_playing_seek)
    // Read fresh in the gestures: they live as long as the bar.
    val duration by rememberUpdatedState(now.durationMs)
    val seek by rememberUpdatedState(controls.seekTo)
    val zoomed by rememberUpdatedState(peaks != null)

    val sound by rememberUpdatedState(controls.scrub)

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
                // Fine scrubbing (PLY-12): a sideways drag starts at the finger; sliding up or
                // down, away from the bar, slows it in steps. The bar keeps the whole drag, so
                // the sheet doesn't close under it.
                val step = SCRUB_STEP.toPx()
                val edge = SCRUB_EDGE.toPx()
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    val start = awaitHorizontalTouchSlopOrCancellation(down.id) { change, _ -> change.consume() } ?: return@awaitEachGesture
                    var at = (start.position.x / size.width).coerceIn(0f, 1f)
                    var x = start.position.x
                    scrubbing(Scrub(at, 0, at, above = false))
                    // The sound under the finger (while playing), playback held meanwhile: the
                    // finger's up ends it with a seek there, as a drag always has (a touch the
                    // system cancels too); a drag cut off (the screen closing) ends it without.
                    sound(SCRUB_START, (at * duration).toLong())
                    var ended = false
                    var sent = at
                    var speed = 0
                    var above = false
                    var tick = System.nanoTime()
                    try {
                        while (true) {
                            // Woken at least every EDGE_TICK_MS: a finger held at an end scrolls.
                            val event = withTimeoutOrNull(EDGE_TICK_MS) { awaitPointerEvent() }
                            val now = System.nanoTime()
                            val seconds = (now - tick) / 1e9f
                            tick = now
                            if (event != null) {
                                val change = event.changes.firstOrNull { it.id == start.id } ?: break
                                if (!change.pressed) {
                                    // Let go: on from here, the scrub's end carrying the seek so
                                    // they arrive together.
                                    val d = duration
                                    sound(SCRUB_END, if (d > 0) (at * d).toLong() else NO_SEEK)
                                    ended = true
                                    break
                                }
                                val dy = change.position.y - size.height / 2f
                                speed = scrubSpeed(abs(dy), step)
                                // Past the touch strip, either way: jitter on the bar doesn't
                                // move the label.
                                above =
                                    when {
                                        dy < -size.height / 2f -> true
                                        dy > size.height / 2f -> false
                                        else -> above
                                    }
                                at = scrubbed(at, change.position.x - x, size.width.toFloat(), speed)
                                x = change.position.x
                                change.consume()
                            }
                            if (zoomed) at = edgeScrolled(at, edgeDepth(x, size.width.toFloat(), edge), speed, seconds)
                            scrubbing(Scrub(at, speed, (x / size.width).coerceIn(0f, 1f), above))
                            if (at != sent) {
                                sound(SCRUB_TO, (at * duration).toLong())
                                sent = at
                            }
                        }
                    } finally {
                        scrubbing(null)
                        if (!ended) sound(SCRUB_END, NO_SEEK)
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        val color = accent
        if (peaks == null) {
            Canvas(Modifier.fillMaxWidth().height(2.dp)) {
                drawRect(Palette.ghost)
                drawRect(color, size = size.copy(width = size.width * shown))
            }
        } else {
            // Slower scrubbing zooms in to the share of the track it covers, the play position
            // under the finger, the view stopping at the track's ends (PLY-12; the user's
            // choices). Kept past the drag, for the zoom easing out.
            val span by animateFloatAsState(SCRUB_SPEEDS[scrub?.speed ?: 0], tween(ZOOM_MS), label = "zoom")
            var finger by remember { mutableFloatStateOf(0f) }
            scrub?.let { finger = it.finger }
            // The finest bars that still fill the view.
            val bars = peaks[SCRUB_SPEEDS.indexOfLast { it >= span - SPAN_SLACK }.coerceAtLeast(0)]
            // A bar a peak, centred, the played part in the accent.
            Canvas(Modifier.fillMaxWidth().height(WAVE_HEIGHT).clipToBounds()) {
                val n = bars.size
                val start = zoomStart(span, shown, finger)
                val step = size.width / (n * span)
                val min = 2.dp.toPx()
                val first = floor(start * n).toInt().coerceAtLeast(0)
                val last = ceil((start + span) * n).toInt().coerceAtMost(n)
                for (i in first until last) {
                    val h = maxOf(min, bars[i] * size.height)
                    drawRect(
                        if ((i + 0.5f) / n <= shown) color else Palette.secondary,
                        topLeft = Offset((i.toFloat() / n - start) / span * size.width + step * WAVE_GAP / 2, (size.height - h) / 2),
                        size = Size(step * (1 - WAVE_GAP), h),
                    )
                }
            }
        }
    }
}

private const val WAVEFORM_KEY = "waveform"
private const val LYRICS_KEY = "lyrics"

/** A kept toggle's values: the waveform's and the lyrics'. */
private const val SHOWN = "shown"
private const val HIDDEN = "hidden"

/** The waveform's bars across the seek bar, at full speed and at every zoom. */
private const val WAVE_BINS = 120

/** The waveform's bars over the whole track at scrub [speed]: [WAVE_BINS] in view. */
internal fun zoomBins(speed: Float): UInt = (WAVE_BINS / speed).roundToInt().toUInt()

/**
 * Where the waveform's view starts, as a share of the track, showing [span] of it: [at] under
 * the [finger] (its place across the bar, 0 to 1), but never past the track's ends. While a
 * drag moves on at one speed the view stands still and the play position moves with the
 * finger; near the start the view starts at 0, so the start is in reach before the finger
 * meets the screen's edge.
 */
internal fun zoomStart(
    span: Float,
    at: Float,
    finger: Float,
): Float = (at - finger * span).coerceIn(0f, (1f - span).coerceAtLeast(0f))

/** How long the waveform takes to zoom in or out. */
private const val ZOOM_MS = 150

/** Leeway for an eased span to count as at a speed's zoom. */
private const val SPAN_SLACK = 1e-3f
private val WAVE_HEIGHT = 40.dp

/** The share of each bar's slot left as a gap. */
private const val WAVE_GAP = 0.3f

/**
 * A scrub in progress: where it is (0 to 1), its speed's index in [SCRUB_SPEEDS], where the
 * finger is across the bar (0 to 1), and whether it's above the bar.
 */
internal data class Scrub(
    val at: Float,
    val speed: Int,
    val finger: Float,
    val above: Boolean,
)

/** Full, half, a fifth and fine (a twentieth): how far the position moves for a finger's move. */
internal val SCRUB_SPEEDS = floatArrayOf(1f, 0.5f, 0.2f, 0.05f)

private val SCRUB_LABELS =
    intArrayOf(R.string.scrub_full, R.string.scrub_half, R.string.scrub_fifth, R.string.scrub_fine)

/** How far from the bar, up or down, the finger goes for each slower speed. */
private val SCRUB_STEP = 40.dp

/** The speed for a finger [away] px from the bar's middle, up or down, one [step] each. */
internal fun scrubSpeed(
    away: Float,
    step: Float,
): Int = (away / step).toInt().coerceIn(0, SCRUB_SPEEDS.lastIndex)

/** How near an end of the bar a zoomed finger scrolls on toward it. */
private val SCRUB_EDGE = 48.dp

/** How often a finger held at an end moves the scrub on. */
private const val EDGE_TICK_MS = 16L

/**
 * How far into an end's scrolling strip a finger at [x] is, on a [width] px bar with [edge] px
 * strips: from -1 (at or past the left end) to 1 (the right), 0 outside them.
 */
internal fun edgeDepth(
    x: Float,
    width: Float,
    edge: Float,
): Float =
    when {
        x < edge -> -((edge - x) / edge).coerceAtMost(1f)
        x > width - edge -> ((x - (width - edge)) / edge).coerceAtMost(1f)
        else -> 0f
    }

/**
 * [at] after [seconds] with the finger [depth] into an end's strip at [speed]: zoomed, it
 * scrolls on toward that end, up to a view's width a second at the strip's end (so a song's
 * start is in reach from anywhere); at full speed the bar is the whole track and nothing moves.
 */
internal fun edgeScrolled(
    at: Float,
    depth: Float,
    speed: Int,
    seconds: Float,
): Float = if (speed == 0) at else (at + depth * SCRUB_SPEEDS[speed] * seconds).coerceIn(0f, 1f)

/** [at] moved by a finger's [dx] px along a [width] px bar at [speed]. */
internal fun scrubbed(
    at: Float,
    dx: Float,
    width: Float,
    speed: Int,
): Float = (at + dx / width * SCRUB_SPEEDS[speed]).coerceIn(0f, 1f)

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

internal val RING_STROKE = 2.dp

private const val PERCENT = 100f

/** The ghost title: larger than a pivot header, background more than text; faint white over the backdrop. */
private val GHOST_SIZE = 80.sp
private val GHOST = Color.White.copy(alpha = 0.16f)

internal fun DrawScope.drawPlay(color: Color = Palette.primary) {
    val p =
        Path().apply {
            moveTo(size.width * 0.15f, 0f)
            lineTo(size.width * 0.95f, size.height / 2)
            lineTo(size.width * 0.15f, size.height)
            close()
        }
    drawPath(p, color)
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
internal fun BlurredBackdrop(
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
