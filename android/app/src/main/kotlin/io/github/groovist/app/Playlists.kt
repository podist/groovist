// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.PlaylistEntry
import io.github.groovist.app.core.PlaylistItem
import io.github.groovist.app.core.PlaylistPage
import io.github.groovist.app.core.PlaylistRow
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Playlist edits (PLS-1, PLS-3), off the main thread and one at a time, in the order asked:
 * a new playlist exists before what's added to it. [version] moves after each, so the
 * playlist views load again.
 */
@Stable
class Playlists(
    private val core: App,
    private val scope: CoroutineScope,
) {
    var version by mutableIntStateOf(0)
        private set

    /** The library changed (a scan): entries may have come or gone. */
    fun refresh() {
        version++
    }

    /** Every playlist, by name; none if they can't be read. Blocking: call it off the main thread. */
    fun rows(): List<PlaylistRow> =
        try {
            core.playlists()
        } catch (_: AppException) {
            emptyList()
        }

    @OptIn(ExperimentalCoroutinesApi::class)
    private val writes = Dispatchers.IO.limitedParallelism(1)

    /** A new playlist named [name]; [then] gets its id. */
    fun create(
        name: String,
        then: (Long) -> Unit = {},
    ) = edit({ core.createPlaylist(name) }, then)

    fun rename(
        id: Long,
        name: String,
    ) = edit({ core.renamePlaylist(id, name) })

    fun delete(id: Long) = edit({ core.deletePlaylist(id) })

    /** [items] at the end of playlist [id]. */
    fun add(
        id: Long,
        items: List<PlaylistItem>,
    ) = edit({ core.addToPlaylist(id, items) })

    /** A new playlist named [name], holding [items]. */
    fun createWith(
        name: String,
        items: List<PlaylistItem>,
    ) = edit({ core.addToPlaylist(core.createPlaylist(name), items) })

    fun remove(
        id: Long,
        entries: List<Long>,
    ) = edit({ core.removePlaylistEntries(id, entries) })

    fun move(
        id: Long,
        entries: List<Long>,
        up: Boolean,
    ) = edit({ core.movePlaylistEntries(id, entries, up) })

    private fun <T> edit(
        write: () -> T,
        then: (T) -> Unit = {},
    ) {
        scope.launch {
            // A failure (the disk full) leaves the playlists as they were.
            val done = withContext(writes) { runCatching(write).getOrNull() }
            version++
            if (done != null) then(done)
        }
    }
}

/** The app's [Playlists], for every screen that adds to them. */
internal val LocalPlaylists = staticCompositionLocalOf<Playlists?> { null }

/**
 * The last finished scan or regroup's generation: pages showing library data (an album, an
 * artist, details) load again when it changes, as after a tag edit.
 */
internal val LocalLibrary = compositionLocalOf { 0L }

/** How many imports have run (BAK-6): a setting read once is read again when it changes. */
internal val LocalImports = compositionLocalOf { 0 }

/** A playlist row's mosaic, and an entry's cover. */
private val PLAYLIST_ART = 56.dp

/** `playlists`: every playlist by name, then `new playlist` 40 dp below the list (PLS-1). */
@Composable
fun PlaylistsPage(open: (Long) -> Unit) {
    val playlists = LocalPlaylists.current ?: return
    val rows by produceState<List<PlaylistRow>?>(null, playlists.version) {
        value = withContext(Dispatchers.IO) { playlists.rows() }
    }
    val list = rows ?: return
    var naming by remember { mutableStateOf(false) }
    if (naming) {
        NameDialog(stringResource(R.string.playlist_new), "", { naming = false }) { name ->
            naming = false
            playlists.create(name, open)
        }
    }
    LazyColumn(Modifier.fillMaxSize()) {
        for (row in list) {
            item(key = row.id) { PlaylistRowView(row) { open(row.id) } }
        }
        item(key = "new") {
            Action(
                stringResource(R.string.playlist_new),
                Modifier.padding(start = Space.margin, top = if (list.isEmpty()) 0.dp else Space.sectionGap),
            ) { naming = true }
        }
        item(key = "end") { Spacer(Modifier.height(Space.sectionGap)) }
    }
}

/** The mosaic, the name at 24 sp, “N items · length” in grey. */
@Composable
private fun PlaylistRowView(
    row: PlaylistRow,
    open: () -> Unit,
) {
    val items = pluralStringResource(R.plurals.playlist_items, row.items.toInt(), row.items.toInt())
    val caption = listOf(items, length(row.durationMs)).joinToString(" · ")
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = Space.touch)
            .clearAndSetSemantics {
                contentDescription = "${row.name}, $caption"
                role = Role.Button
                onClick {
                    open()
                    true
                }
            }.tiltPressable(onClick = open)
            .padding(horizontal = Space.margin, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Mosaic(row.name, row.coverPaths, PLAYLIST_ART)
        Column(Modifier.padding(start = Space.rowGap)) {
            BasicText(row.name, style = Type.listTitle, maxLines = 2, overflow = TextOverflow.Ellipsis)
            BasicText(caption, style = Type.meta, maxLines = 1, modifier = Modifier.padding(top = 4.dp))
        }
    }
}

/** `play` at a playlist's head: a ringed play glyph, as now playing's, and the label, in the accent. */
@Composable
private fun PlayAction(onClick: () -> Unit) {
    val color = accent
    Row(
        Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { role = Role.Button }
            .tiltPressable(onClick = onClick)
            .padding(horizontal = Space.margin, vertical = Space.rowGap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(PLAY_RING), contentAlignment = Alignment.Center) {
            Canvas(Modifier.fillMaxSize()) {
                val stroke = RING_STROKE.toPx()
                drawCircle(color, radius = (size.minDimension - stroke) / 2, style = Stroke(stroke))
            }
            Canvas(Modifier.size(PLAY_RING * 0.36f).offset(x = 2.dp)) { drawPlay(color) }
        }
        BasicText(
            stringResource(R.string.action_play),
            style = Type.action.copy(color = color),
            modifier = Modifier.padding(start = Space.rowGap),
        )
    }
}

private val PLAY_RING = 64.dp

/** A 2×2 mosaic of up to four covers; one cover fills it, none shows the name's outline. */
@Composable
internal fun Mosaic(
    name: String,
    covers: List<String>,
    size: Dp,
) {
    if (covers.size <= 1) {
        Art(name, covers.firstOrNull()?.let { thumbnail(it) }, size)
        return
    }
    val cell = size / 2
    Column(Modifier.size(size)) {
        for (r in 0 until 2) {
            Row {
                for (c in 0 until 2) {
                    val path = covers.getOrNull(r * 2 + c)
                    val bitmap = path?.let { thumbnail(it) }
                    if (bitmap != null) {
                        Art(name, bitmap, cell, bevel = false)
                    } else {
                        Box(Modifier.size(cell).background(Palette.ghost))
                    }
                }
            }
        }
    }
}

private sealed interface LoadedPlaylist {
    data object Loading : LoadedPlaylist

    data object Gone : LoadedPlaylist

    data class Page(
        val page: PlaylistPage,
    ) : LoadedPlaylist
}

/**
 * A playlist: its name as a ghost title with `⋮` (both shuffles, `play next`, `add to queue`,
 * `rename`, `delete`), `play`, then its entries. A tap plays from an entry; a long press
 * selects entries for `move up`, `move down` and `remove` (PLS-3).
 */
@Composable
fun PlaylistScreen(
    core: App,
    id: Long,
    queueing: Queueing,
    shown: Boolean,
    gone: () -> Unit,
) {
    val playlists = LocalPlaylists.current ?: return
    val loaded by produceState<LoadedPlaylist>(LoadedPlaylist.Loading, id, playlists.version) {
        value =
            withContext(Dispatchers.IO) {
                try {
                    core.playlistPage(id)?.let { LoadedPlaylist.Page(it) } ?: LoadedPlaylist.Gone
                } catch (_: AppException) {
                    LoadedPlaylist.Gone
                }
            }
    }
    when (val l = loaded) {
        LoadedPlaylist.Loading -> Unit
        LoadedPlaylist.Gone ->
            BasicText(
                stringResource(R.string.playlist_gone),
                style = Type.body.copy(color = Palette.secondary),
                modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.sectionGap),
            )
        is LoadedPlaylist.Page -> Playlist(l.page, queueing, playlists, shown, gone)
    }
}

@Composable
private fun Playlist(
    page: PlaylistPage,
    queueing: Queueing,
    playlists: Playlists,
    shown: Boolean,
    gone: () -> Unit,
) {
    // Selected entries, in selection order; none once the page isn't shown.
    var selected by remember { mutableStateOf(emptyList<Long>()) }
    LaunchedEffect(shown) { if (!shown) selected = emptyList() }
    // Entries removed elsewhere leave the selection.
    LaunchedEffect(page) { selected = selected.filter { s -> page.entries.any { it.id == s } } }
    BackHandler(enabled = shown && selected.isNotEmpty() && !LocalSheetOpen.current) { selected = emptyList() }
    var renaming by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    if (renaming) {
        NameDialog(stringResource(R.string.playlist_rename), page.name, { renaming = false }) { name ->
            renaming = false
            playlists.rename(page.id, name)
        }
    }
    if (deleting) {
        ConfirmDialog(
            stringResource(R.string.playlist_delete_confirm, page.name),
            stringResource(R.string.playlist_delete),
            { deleting = false },
        ) {
            deleting = false
            playlists.delete(page.id)
            gone()
        }
    }
    val playable = page.entries.any { !it.missing }
    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            Box(Modifier.fillMaxWidth()) {
                BasicText(
                    page.name,
                    style = Type.display.copy(color = Palette.ghost),
                    maxLines = 1,
                    softWrap = false,
                    modifier = Modifier.padding(start = Space.margin).semantics { heading() },
                )
                MoreMenu(
                    listOf(
                        stringResource(R.string.shuffle_albums) to {
                            queueing.play(PlayRequest.PlaylistShuffle(songs = false, page.id))
                        },
                        stringResource(R.string.shuffle_songs) to {
                            queueing.play(PlayRequest.PlaylistShuffle(songs = true, page.id))
                        },
                        stringResource(R.string.action_play_next) to { queueing.playlistNext(page.id) },
                        stringResource(R.string.action_add_to_queue) to { queueing.playlistAdd(page.id) },
                        stringResource(R.string.playlist_rename) to { renaming = true },
                        stringResource(R.string.playlist_delete) to { deleting = true },
                    ),
                    Modifier.align(Alignment.TopEnd).padding(end = Space.margin / 2),
                )
            }
            LazyColumn(Modifier.fillMaxSize()) {
                item(key = "head") {
                    if (playable) {
                        PlayAction { queueing.play(PlayRequest.Playlist(page.id, null)) }
                    } else {
                        BasicText(
                            stringResource(R.string.playlist_empty),
                            style = Type.body.copy(color = Palette.secondary),
                            modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.rowGap),
                        )
                    }
                }
                val selecting = selected.isNotEmpty()
                for (entry in page.entries) {
                    item(key = entry.id) {
                        val toggle = { selected = selected.toggled(entry.id) }
                        EntryRow(entry, entry.id in selected, selecting, toggle) {
                            when {
                                selecting -> toggle()
                                !entry.missing -> queueing.play(PlayRequest.Playlist(page.id, entry.id))
                            }
                        }
                    }
                }
                // Room at the foot for the selection's actions over it.
                item(key = "end") { Spacer(Modifier.height(Space.sectionGap + if (selecting) Space.actionRow else 0.dp)) }
            }
        }
        if (selected.isNotEmpty()) {
            SelectionBar(
                Modifier.align(Alignment.BottomCenter),
                listOf(
                    stringResource(R.string.action_move_up) to { playlists.move(page.id, selected, up = true) },
                    stringResource(R.string.action_move_down) to { playlists.move(page.id, selected, up = false) },
                    stringResource(R.string.action_remove) to {
                        playlists.remove(page.id, selected)
                        selected = emptyList()
                    },
                    stringResource(R.string.action_cancel) to { selected = emptyList() },
                ),
            )
        }
    }
}

/**
 * An entry: an album as an album row (“year · N tracks · length”), a track with
 * “artist · album · length”; a missing one greyed, with “file not found” (PLS-4).
 */
@Composable
private fun EntryRow(
    entry: PlaylistEntry,
    picked: Boolean,
    selecting: Boolean,
    toggle: () -> Unit,
    open: () -> Unit,
) {
    val title = if (entry.isAlbum) albumTitle(entry.title) else entry.title
    val caption =
        when {
            entry.missing -> listOf(entry.artist, stringResource(R.string.entry_missing))
            entry.isAlbum ->
                listOf(
                    entry.year?.toString(),
                    pluralStringResource(R.plurals.album_tracks, entry.trackCount.toInt(), entry.trackCount.toInt()),
                    length(entry.durationMs),
                )
            else -> listOf(entry.artist, entry.album?.let { albumTitle(it) }, trackLength(entry.durationMs))
        }.filterNot { it.isNullOrEmpty() }.joinToString(" · ")
    val selectedText = stringResource(R.string.state_selected)
    val selectLabel = stringResource(R.string.action_select)
    val color =
        when {
            picked -> accent
            entry.missing -> Palette.secondary
            else -> Palette.primary
        }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = Space.touch)
            .clearAndSetSemantics {
                contentDescription = "$title, $caption"
                role = Role.Button
                if (picked) stateDescription = selectedText
                onClick {
                    open()
                    true
                }
                if (!selecting) {
                    onLongClick(selectLabel) {
                        toggle()
                        true
                    }
                }
            }.tiltPressable(onLongClick = toggle, onClick = open)
            .padding(horizontal = Space.margin, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Art(title, entry.coverPath?.let { thumbnail(it) }, PLAYLIST_ART)
        Column(Modifier.padding(start = Space.rowGap)) {
            BasicText(
                title,
                style = Type.listTitle.copy(color = color),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            BasicText(caption, style = Type.meta, maxLines = 2, modifier = Modifier.padding(top = 4.dp))
        }
    }
}

/**
 * `add to playlist` (PLS-3): a list picker of `new playlist`, then every playlist. Picking one
 * adds [items] to it; `new playlist` names one first.
 */
@Composable
fun AddToPlaylist(
    items: List<PlaylistItem>,
    dismiss: () -> Unit,
) {
    val playlists = LocalPlaylists.current ?: return
    val rows by produceState<List<PlaylistRow>?>(null) {
        value = withContext(Dispatchers.IO) { playlists.rows() }
    }
    val list = rows ?: return
    var naming by remember { mutableStateOf(false) }
    if (naming) {
        NameDialog(stringResource(R.string.playlist_new), "", dismiss) { name ->
            playlists.createWith(name, items)
            dismiss()
        }
        return
    }
    FullScreen(dismiss) {
        ListPicker(
            stringResource(R.string.action_add_to_playlist),
            listOf(stringResource(R.string.playlist_new)) + list.map { it.name },
            -1,
            { i ->
                if (i == 0) {
                    naming = true
                } else {
                    playlists.add(list[i - 1].id, items)
                    dismiss()
                }
            },
            dismiss,
        )
    }
}

/** A name for a playlist: [title], a line field holding [initial], then `save` and `cancel`. */
@Composable
private fun NameDialog(
    title: String,
    initial: String,
    dismiss: () -> Unit,
    save: (String) -> Unit,
) {
    var name by remember { mutableStateOf(initial) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val done = { if (name.isNotBlank()) save(name.trim()) }
    FullScreen(dismiss) {
        Column(
            Modifier
                .fillMaxSize()
                .background(Palette.background)
                .padding(horizontal = Space.margin, vertical = 20.dp),
        ) {
            BasicText(title, style = Type.title, modifier = Modifier.padding(bottom = Space.rowGap))
            LineField(
                name,
                { name = it },
                title,
                Modifier.focusRequester(focus),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { done() }),
            )
            Spacer(Modifier.height(Space.rowGap))
            Action(stringResource(R.string.action_save), onClick = done)
            Action(stringResource(R.string.action_cancel), onClick = dismiss)
        }
    }
}

/** A question with one action, [yes], and `cancel`. */
@Composable
private fun ConfirmDialog(
    question: String,
    yes: String,
    dismiss: () -> Unit,
    confirm: () -> Unit,
) {
    FullScreen(dismiss) {
        Column(
            Modifier
                .fillMaxSize()
                .background(Palette.background)
                .padding(horizontal = Space.margin, vertical = 20.dp),
        ) {
            BasicText(question, style = Type.title, modifier = Modifier.padding(bottom = Space.rowGap))
            Action(yes, onClick = confirm)
            Action(stringResource(R.string.action_cancel), onClick = dismiss)
        }
    }
}

/** [content] over the whole screen, wherever it's called from; back dismisses it. */
@Composable
internal fun FullScreen(
    dismiss: () -> Unit,
    content: @Composable () -> Unit,
) {
    Dialog(
        onDismissRequest = dismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        Box(Modifier.fillMaxSize().background(Palette.background).safeDrawingPadding()) { content() }
    }
}
