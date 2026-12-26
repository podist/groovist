// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.app.SearchManager
import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import android.provider.MediaStore
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import io.github.groovist.app.core.App
import io.github.groovist.app.core.PlaybackState
import io.github.groovist.app.core.PlayerState
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withTimeoutOrNull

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
        // Recreated after the process died: the Assistant's request was handled the first time.
        if (savedInstanceState != null && intent?.action == MediaStore.INTENT_ACTION_MEDIA_PLAY_FROM_SEARCH) {
            intent.action = Intent.ACTION_MAIN
        }
        val app = application as GroovistApplication
        val error = app.startupError
        val scanner = app.scanner
        setContent {
            // The look (BRW-12, BRW-13), known before the first frame: never a flash of magenta.
            val look by app.look.collectAsState()
            GroovistTheme(
                look.accent,
                { a -> app.look.update { it.copy(accent = a) } },
                look.artworkAccent,
                { on -> app.look.update { it.copy(artworkAccent = on) } },
            ) {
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

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        // Already showing: onStart won't run again.
        if (lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) playIfSearched()
    }

    override fun onStart() {
        super.onStart()
        playback.connect()
        playIfSearched()
        // On app open, at most every five minutes (LIB-3).
        (application as GroovistApplication).scanner?.scanIfDue()
    }

    /**
     * “Play X on groovist” from the Assistant (AUT-7). Once: the action goes, and a relaunch
     * from Recents (which replays the task's first intent) doesn't count.
     */
    private fun playIfSearched() {
        val intent = intent ?: return
        if (intent.action != MediaStore.INTENT_ACTION_MEDIA_PLAY_FROM_SEARCH) return
        intent.action = Intent.ACTION_MAIN
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        playback.playSearch(intent.getStringExtra(SearchManager.QUERY).orEmpty())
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

    /** An album's formats (DET-3). */
    data class AlbumDetails(
        val id: Long,
    ) : Screen

    /** A track's details (DET-1). */
    data class TrackDetails(
        val id: Long,
    ) : Screen

    data class Playlist(
        val id: Long,
    ) : Screen

    /** Library health (HLT-1), from settings. */
    data object Health : Screen

    /** Every request made (PRV-6), from settings. */
    data object RequestLog : Screen

    /** Every licence (OSS-1), from settings › about. */
    data object Licences : Screen

    /** One library's licence texts: its place in the licences list. */
    data class Licence(
        val index: Int,
    ) : Screen

    /** `update all album info` (MET-6), from settings. */
    data object FixAll : Screen

    /** `update album info` (MET-6). */
    data class Fix(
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
        if (s == "h0") return@mapNotNull Screen.Health
        if (s == "l0") return@mapNotNull Screen.RequestLog
        if (s == "y0") return@mapNotNull Screen.FixAll
        if (s == "o0") return@mapNotNull Screen.Licences
        // The queue screen, before it moved into now playing.
        if (s == "q0") return@mapNotNull null
        val id = s.drop(1).toLongOrNull() ?: return@mapNotNull null
        when (s[0]) {
            'a' -> Screen.Album(id)
            'f' -> Screen.AlbumDetails(id)
            'd' -> Screen.TrackDetails(id)
            'p' -> Screen.Playlist(id)
            'x' -> Screen.Fix(id)
            'n' -> Screen.Licence(id.toInt())
            else -> Screen.Artist(id)
        }
    }

private fun saveStack(stack: List<Screen>): String =
    stack.joinToString(" ") {
        when (it) {
            is Screen.Album -> "a${it.id}"
            is Screen.Artist -> "r${it.id}"
            Screen.Search -> "s0"
            is Screen.AlbumDetails -> "f${it.id}"
            is Screen.TrackDetails -> "d${it.id}"
            is Screen.Playlist -> "p${it.id}"
            Screen.Health -> "h0"
            Screen.RequestLog -> "l0"
            Screen.FixAll -> "y0"
            Screen.Licences -> "o0"
            is Screen.Licence -> "n${it.index}"
            is Screen.Fix -> "x${it.id}"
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
            Queueing(
                play,
                playNext = { core.playNext(it) },
                add = { core.addToQueue(it) },
                playlistNext = { core.playPlaylistNext(it) },
                playlistAdd = { core.addPlaylistToQueue(it) },
                trackNext = { core.playTrackNext(it) },
                trackAdd = { core.addTrackToQueue(it) },
            )
        }
    // Playlist edits, for every screen that makes them.
    val scope = rememberCoroutineScope()
    val playlists = remember(core) { Playlists(core, scope) }
    // First run and restore: the folders first, once, before the library.
    val setup by scanner.setup.collectAsState()
    val report by scanner.report.collectAsState()
    // A scan can find or lose playlist entries.
    val scan by scanner.state.collectAsState()
    val imports by scanner.imports.collectAsState()
    LaunchedEffect((scan as? ScanState.Done)?.generation, imports) { playlists.refresh() }
    // Kept through a scan, so open pages reload once it's done, not as it starts.
    var library by remember { mutableLongStateOf(0L) }
    LaunchedEffect(scan) { (scan as? ScanState.Done)?.let { library = it.generation } }
    var settings by rememberSaveable { mutableStateOf(false) }
    // Albums and artists opened over the library, last on top.
    var saved by rememberSaveable { mutableStateOf("") }
    val stack = parseStack(saved)
    val push = { s: Screen -> saved = saveStack(stack + s) }
    // A page opened from settings (health, the request log, update all, licences) goes over the
    // library with settings closed; back to this depth opens settings again, where it was.
    var settingsUnder by rememberSaveable { mutableIntStateOf(-1) }
    val settingsScroll = rememberSaveable(saver = ScrollState.Saver) { ScrollState(0) }
    val pop = {
        saved = saveStack(stack.dropLast(1))
        if (settingsUnder >= 0 && stack.size - 1 == settingsUnder) {
            settingsUnder = -1
            settings = true
        }
    }
    // Closed any other way (back, the cog again later), settings opens at the top next time.
    LaunchedEffect(settings) { if (!settings && settingsUnder < 0) settingsScroll.scrollTo(0) }
    // Where settings was when a page opened from it: put back once settings is tall enough again
    // (rows loaded off the main thread, like the crash reports, arrive a frame or more late).
    var settingsRestore by rememberSaveable { mutableIntStateOf(-1) }
    LaunchedEffect(settings) {
        val at = settingsRestore
        if (settings && at >= 0) {
            withTimeoutOrNull(RESTORE_WAIT_MS) { snapshotFlow { settingsScroll.maxValue }.first { it >= at } }
            settingsScroll.scrollTo(at)
            settingsRestore = -1
        }
    }
    val fromSettings = { s: Screen ->
        settingsRestore = settingsScroll.value
        settingsUnder = stack.size
        settings = false
        push(s)
    }
    // Held here so the page last open is kept while settings is over it.
    val pivot = rememberPivotState(PAGES, 0)
    BackHandler(enabled = settings) { settings = false }
    BackHandler(enabled = !settings && stack.isNotEmpty(), onBack = pop)
    // Now playing, over everything (PLY-9); back closes it first.
    var nowPlaying by rememberSaveable { mutableStateOf(false) }
    BackHandler(enabled = nowPlaying) { nowPlaying = false }
    val morph = remember { PlayerMorph() }
    // Still closing (the queue emptied under it): kept until it's down, so it slides away and
    // the next play starts from the mini player.
    val closing by remember { derivedStateOf { morph.progress.value > 0f } }
    var miniHeight by remember { mutableIntStateOf(0) }
    // Something to play: the mini player shows (only this, not every position update, here).
    val queued by remember(player) { player?.map { it?.now() != null }?.distinctUntilChanged() ?: flowOf(false) }.collectAsState(false)
    Box(
        Modifier
            .fillMaxSize()
            .background(Palette.background)
            .safeDrawingPadding(),
    ) {
        Column(Modifier.fillMaxSize()) {
            Box(Modifier.weight(1f)) {
                // Under now playing, their back handlers stand down (a selection is kept).
                CompositionLocalProvider(
                    LocalSheetOpen provides nowPlaying,
                    LocalPlaylists provides playlists,
                    LocalImports provides imports,
                    LocalLibrary provides library,
                ) {
                    Screens(
                        crashDir,
                        core,
                        scanner,
                        playing,
                        player,
                        controls,
                        queueing,
                        pivot,
                        settings,
                        stack,
                        push,
                        pop,
                        settingsScroll,
                        { settings = true },
                        { fromSettings(Screen.Health) },
                        { fromSettings(Screen.RequestLog) },
                        { fromSettings(Screen.FixAll) },
                    ) { fromSettings(Screen.Licences) }
                }
            }
            // The mini player's room, under every screen while something is queued.
            if (queued) Spacer(Modifier.height(with(LocalDensity.current) { miniHeight.toDp() }))
        }
        if (player != null && (queued || nowPlaying || closing)) {
            Player(player, controls, morph, nowPlaying, { nowPlaying = true }, { nowPlaying = false }, { miniHeight = it }) { now ->
                NowPlayingScreen(
                    core,
                    now,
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
                    queue = { shown -> QueuePane(core, player, controls, shown) },
                    morph = morph,
                    close = { nowPlaying = false },
                )
            }
        }
        // Over everything, taking every touch.
        val blocking = Modifier.fillMaxSize().pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent() } }
        // Their back handlers last, so they come before those of the screens they cover.
        val asking = setup == Setup.FIRST_RUN || setup == Setup.RESTORED
        if (asking) {
            val activity = LocalActivity.current
            BackHandler { activity?.finish() }
            Box(blocking) { FoldersScreen(scanner, setup == Setup.RESTORED) { scanner.finishSetup() } }
        }
        report?.let { r ->
            BackHandler { scanner.dismissReport() }
            Box(blocking) { MatchReportScreen(r) { scanner.dismissReport() } }
        }
    }
}

/** The player sheet, from the player's state (four times a second while playing: only this redraws). */
@Composable
private fun Player(
    player: StateFlow<PlayerState?>,
    controls: Controls,
    morph: PlayerMorph,
    open: Boolean,
    onOpen: () -> Unit,
    onClose: () -> Unit,
    onMiniHeight: (Int) -> Unit,
    content: @Composable (Now?) -> Unit,
) {
    val state by player.collectAsState()
    val now = state?.now()
    val track = now?.track
    PlayerSheet(
        open,
        onOpen,
        onClose,
        morph,
        track?.coverPath?.let { thumbnail(it) },
        track?.album.orEmpty(),
        onMiniHeight,
        mini = { if (now != null) MiniPlayer(now, controls, morph, onOpen) },
    ) { content(now) }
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
    pop: () -> Unit,
    settingsScroll: ScrollState,
    openSettings: () -> Unit,
    openHealth: () -> Unit,
    openRequestLog: () -> Unit,
    openFixAll: () -> Unit,
    openLicences: () -> Unit,
) {
    Box(Modifier.fillMaxSize()) {
        val openAlbum = { id: Long -> push(Screen.Album(id)) }
        val openArtist = { id: Long -> push(Screen.Artist(id)) }
        val openPlaylist = { id: Long -> push(Screen.Playlist(id)) }
        // Every layer stays composed, so the ones under the top keep their place (scroll,
        // sort, loaded lists); only the top one is placed.
        val covered = settings || stack.isNotEmpty()
        Box(Modifier.onlyIf(!covered)) {
            Library(pivot, core, scanner, queueing, !covered, openAlbum, openArtist, openPlaylist, { push(Screen.Search) }, openSettings)
        }
        stack.forEachIndexed { i, screen ->
            key(i, screen) {
                Box(Modifier.onlyIf(!settings && i == stack.lastIndex)) {
                    when (screen) {
                        is Screen.Album ->
                            AlbumScreen(core, screen.id, playing, queueing, openArtist, { push(Screen.Fix(screen.id)) }) {
                                push(Screen.AlbumDetails(screen.id))
                            }
                        is Screen.AlbumDetails ->
                            AlbumDetailsScreen(core, scanner, screen.id, player) { push(Screen.TrackDetails(it)) }
                        is Screen.TrackDetails -> TrackDetailsScreen(core, scanner, screen.id, player)
                        is Screen.Artist -> ArtistScreen(core, screen.id, queueing, !settings && i == stack.lastIndex, openAlbum)
                        Screen.Search -> SearchScreen(core, queueing, !settings && i == stack.lastIndex, openAlbum, openArtist)
                        is Screen.Playlist -> PlaylistScreen(core, screen.id, queueing, !settings && i == stack.lastIndex, pop)
                        Screen.Health -> HealthScreen(core, scanner, openAlbum)
                        Screen.RequestLog -> RequestLogScreen(core)
                        Screen.FixAll -> FixAllScreen(core, scanner)
                        Screen.Licences -> LicencesScreen { push(Screen.Licence(it)) }
                        is Screen.Licence -> LicenceScreen(screen.index)
                        is Screen.Fix -> FixScreen(core, scanner, screen.id, pop)
                    }
                }
            }
        }
        if (settings) SettingsScreen(crashDir, core, scanner, settingsScroll, openHealth, openRequestLog, openFixAll, openLicences)
    }
}

/** `albums · artists · playlists`, with `settings`, `search` and `⋮` along the foot. */
@Composable
private fun Library(
    state: PagerState,
    core: App,
    scanner: Scanner,
    queueing: Queueing,
    shown: Boolean,
    openAlbum: (Long) -> Unit,
    openArtist: (Long) -> Unit,
    openPlaylist: (Long) -> Unit,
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
        PivotScreen(labels, state, Modifier.weight(1f)) { page ->
            when (page.mod(PAGES)) {
                0 -> AlbumsPage(core, scanner, queueing, shown && state.pivotPage(PAGES) == 0, openAlbum)
                1 -> ArtistsPage(core, scanner, openArtist)
                else -> PlaylistsPage(openPlaylist)
            }
        }
        // Along the foot, in the thumb's reach, over every page: settings at the left; search
        // and the library's shuffles at the right.
        Row(
            Modifier.fillMaxWidth().padding(vertical = COG_GAP),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            CogButton(stringResource(R.string.settings), Modifier.padding(start = Space.margin - 12.dp), onClick = openSettings)
            Spacer(Modifier.weight(1f))
            SearchButton(stringResource(R.string.search), onClick = openSearch)
            ShuffleMenu(null, queueing, Modifier.padding(end = Space.margin / 2), up = true)
        }
    }
}

private const val PAGES = 3

/** Room above and below the foot's buttons, so they sit clear of the list and the mini player. */
private val COG_GAP = 12.dp

/** How long back to settings waits for its rows before putting the scroll back anyway. */
private const val RESTORE_WAIT_MS = 1_000L
