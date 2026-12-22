// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.App
import io.github.groovist.app.core.PlaybackState
import io.github.groovist.app.core.PlayerState
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

/** The one activity: the library pivot (design notes, "Library pivot"). */
class MainActivity : ComponentActivity() {
    private val playback by lazy { Playback(this) }

    override fun onCreate(savedInstanceState: Bundle?) {
        // Edge to edge on every version, not only 15+ where it's forced, and always the dark
        // style (light icons, no light scrim): the app is black whatever the system theme.
        // safeDrawingPadding keeps content clear of the bars.
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(savedInstanceState)
        val app = application as GroovistApplication
        val error = app.startupError
        val scanner = app.scanner
        setContent {
            GroovistTheme {
                val core = app.core
                if (error != null || scanner == null || core == null) {
                    StartupError(error.orEmpty())
                } else {
                    // Only the track, not every position update (four a second while playing).
                    val playing by remember {
                        (app.player?.playerState ?: MutableStateFlow(null)).map(::playingTrack).distinctUntilChanged()
                    }.collectAsState(null)
                    Home(app.crashDir, core, scanner, playing, app.player?.playerState, playback.controls) { playback.play(it) }
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        playback.connect()
        // On app open, at most every five minutes (LIB-3).
        (application as GroovistApplication).scanner?.scanIfDue()
    }

    override fun onStop() {
        playback.release()
        super.onStop()
    }
}

/** The track playing or paused, if any: its title shows in the accent. */
private fun playingTrack(state: PlayerState?): Long? {
    if (state == null || state.state == PlaybackState.IDLE) return null
    return state.index
        ?.let { state.queue.getOrNull(it.toInt()) }
        ?.track
        ?.id
}

/** The core couldn't start: say why, in place of the library. */
@Composable
private fun StartupError(message: String) {
    Column(
        Modifier
            .fillMaxSize()
            .background(Palette.background)
            .safeDrawingPadding()
            .padding(horizontal = Space.margin, vertical = 20.dp),
    ) {
        BasicText(stringResource(R.string.startup_failed), style = Type.title)
        BasicText(message, style = Type.body.copy(color = Palette.secondary), modifier = Modifier.padding(top = Space.rowGap))
    }
}

/** A screen opened over the library: an album or an artist. */
private sealed interface Screen {
    data class Album(
        val id: Long,
    ) : Screen

    data class Artist(
        val id: Long,
    ) : Screen

    data object Search : Screen

    /** The queue (QUE-8). */
    data object Queue : Screen

    /** An album's formats (DET-3). */
    data class AlbumDetails(
        val id: Long,
    ) : Screen

    /** A track's details (DET-1). */
    data class TrackDetails(
        val id: Long,
    ) : Screen
}

/** Measures and keeps the content, but places (and so draws, hit-tests and reads out) it only if [shown]. */
private fun Modifier.onlyIf(shown: Boolean): Modifier =
    layout { measurable, constraints ->
        val placeable = measurable.measure(constraints)
        layout(placeable.width, placeable.height) { if (shown) placeable.place(0, 0) }
    }

/** The open screens, saved as `a12 r4` (album 12, then artist 4 over it). */
private fun parseStack(saved: String): List<Screen> =
    saved.split(' ').filter { it.length > 1 }.mapNotNull { s ->
        if (s == "s0") return@mapNotNull Screen.Search
        if (s == "q0") return@mapNotNull Screen.Queue
        val id = s.drop(1).toLongOrNull() ?: return@mapNotNull null
        when (s[0]) {
            'a' -> Screen.Album(id)
            'f' -> Screen.AlbumDetails(id)
            'd' -> Screen.TrackDetails(id)
            else -> Screen.Artist(id)
        }
    }

private fun saveStack(stack: List<Screen>): String =
    stack.joinToString(" ") {
        when (it) {
            is Screen.Album -> "a${it.id}"
            is Screen.Artist -> "r${it.id}"
            Screen.Search -> "s0"
            Screen.Queue -> "q0"
            is Screen.AlbumDetails -> "f${it.id}"
            is Screen.TrackDetails -> "d${it.id}"
        }
    }

/** The library, with albums, artists and settings opened over it; back returns. */
@Composable
private fun Home(
    crashDir: String,
    core: App,
    scanner: Scanner,
    playing: Long?,
    player: StateFlow<PlayerState?>?,
    controls: Controls,
    play: (PlayRequest) -> Unit,
) {
    // Play next and add to queue go straight to Rust: they don't start playback.
    val queueing =
        remember(core, play) {
            Queueing(play, playNext = { core.playNext(it) }, add = { core.addToQueue(it) })
        }
    var settings by rememberSaveable { mutableStateOf(false) }
    // Albums and artists opened over the library, last on top.
    var saved by rememberSaveable { mutableStateOf("") }
    val stack = parseStack(saved)
    val push = { s: Screen -> saved = saveStack(stack + s) }
    // Held here so the page last open is kept while settings is over it.
    val pivot = rememberPivotState(PAGES, 0)
    BackHandler(enabled = settings) { settings = false }
    BackHandler(enabled = !settings && stack.isNotEmpty()) { saved = saveStack(stack.dropLast(1)) }
    // Now playing, over everything (PLY-9); back closes it first.
    var nowPlaying by rememberSaveable { mutableStateOf(false) }
    BackHandler(enabled = nowPlaying) { nowPlaying = false }
    Box(
        Modifier
            .fillMaxSize()
            .background(Palette.background)
            .safeDrawingPadding(),
    ) {
        Column(Modifier.fillMaxSize()) {
            Box(Modifier.weight(1f)) {
                // Under now playing, their back handlers stand down (a selection is kept).
                CompositionLocalProvider(LocalSheetOpen provides nowPlaying) {
                    Screens(crashDir, core, scanner, playing, player, controls, queueing, pivot, settings, stack, push) {
                        settings = true
                    }
                }
            }
            // Under every screen while something is queued.
            if (player != null && !nowPlaying) PlayerStrip(player, controls) { nowPlaying = true }
        }
        if (player != null) {
            PlayerSheet(open = nowPlaying, onClose = { nowPlaying = false }) {
                val state by player.collectAsState()
                NowPlayingScreen(
                    core,
                    state?.now(),
                    player,
                    controls,
                    openAlbum = {
                        nowPlaying = false
                        settings = false
                        push(Screen.Album(it))
                    },
                    openTrack = {
                        nowPlaying = false
                        settings = false
                        push(Screen.TrackDetails(it))
                    },
                    openQueue = {
                        nowPlaying = false
                        settings = false
                        // Not twice on the stack: back from it goes where it was opened from.
                        if (stack.lastOrNull() != Screen.Queue) push(Screen.Queue)
                    },
                )
            }
        }
    }
}

/** The mini player, from the player's state (four times a second while playing: only this redraws). */
@Composable
private fun PlayerStrip(
    player: StateFlow<PlayerState?>,
    controls: Controls,
    open: () -> Unit,
) {
    val state by player.collectAsState()
    val now = state?.now() ?: return
    MiniPlayer(now, controls, open)
}

/** The library and the screens opened over it; only the top one is placed. */
@Composable
private fun Screens(
    crashDir: String,
    core: App,
    scanner: Scanner,
    playing: Long?,
    player: StateFlow<PlayerState?>?,
    controls: Controls,
    queueing: Queueing,
    pivot: PagerState,
    settings: Boolean,
    stack: List<Screen>,
    push: (Screen) -> Unit,
    openSettings: () -> Unit,
) {
    Box(Modifier.fillMaxSize()) {
        val openAlbum = { id: Long -> push(Screen.Album(id)) }
        val openArtist = { id: Long -> push(Screen.Artist(id)) }
        // Every layer stays composed, so the ones under the top keep their place (scroll,
        // sort, loaded lists); only the top one is placed.
        val covered = settings || stack.isNotEmpty()
        Box(Modifier.onlyIf(!covered)) {
            Library(pivot, core, scanner, queueing, !covered, openAlbum, openArtist, { push(Screen.Search) }, openSettings)
        }
        stack.forEachIndexed { i, screen ->
            key(i, screen) {
                Box(Modifier.onlyIf(!settings && i == stack.lastIndex)) {
                    when (screen) {
                        is Screen.Album ->
                            AlbumScreen(core, screen.id, playing, queueing, openArtist) {
                                push(Screen.AlbumDetails(screen.id))
                            }
                        is Screen.AlbumDetails ->
                            AlbumDetailsScreen(core, screen.id, player) { push(Screen.TrackDetails(it)) }
                        is Screen.TrackDetails -> TrackDetailsScreen(core, screen.id, player)
                        is Screen.Artist -> ArtistScreen(core, screen.id, queueing, !settings && i == stack.lastIndex, openAlbum)
                        Screen.Queue -> QueueScreen(core, player, controls, !settings && i == stack.lastIndex)
                        Screen.Search -> SearchScreen(core, !settings && i == stack.lastIndex, openAlbum, openArtist)
                    }
                }
            }
        }
        if (settings) SettingsScreen(crashDir, core, scanner)
    }
}

/**
 * `albums · artists · playlists`. `playlists` is empty until it lands. The
 * `settings` action at the foot is provisional: where it sits is settled with `search` in
 * M1's design rounds.
 */
@Composable
private fun Library(
    state: PagerState,
    core: App,
    scanner: Scanner,
    queueing: Queueing,
    shown: Boolean,
    openAlbum: (Long) -> Unit,
    openArtist: (Long) -> Unit,
    openSearch: () -> Unit,
    openSettings: () -> Unit,
) {
    val labels =
        listOf(
            stringResource(R.string.pivot_albums),
            stringResource(R.string.pivot_artists),
            stringResource(R.string.pivot_playlists),
        )
    Column(Modifier.fillMaxSize()) {
        // Pinned top left, over every page.
        SearchButton(stringResource(R.string.search), Modifier.padding(start = Space.margin - 12.dp), onClick = openSearch)
        PivotScreen(labels, state, Modifier.weight(1f)) { page ->
            when (page.mod(PAGES)) {
                0 -> AlbumsPage(core, scanner, queueing, shown && state.pivotPage(PAGES) == 0, openAlbum)
                1 -> ArtistsPage(core, scanner, openArtist)
                else -> Box(Modifier.fillMaxSize())
            }
        }
        // Bottom left, out of the content's way; `search` goes top left when it lands.
        CogButton(stringResource(R.string.settings), Modifier.padding(start = Space.margin - 12.dp), onClick = openSettings)
    }
}

private const val PAGES = 3
