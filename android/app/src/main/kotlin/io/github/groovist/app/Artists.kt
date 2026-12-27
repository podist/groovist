// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AlbumHeader
import io.github.groovist.app.core.AlbumTile
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.ArtistPage
import io.github.groovist.app.core.ArtistRow
import io.github.groovist.app.core.ReleaseGroup
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** The artist row's image (design notes "Artist row image"). */
private val ROW_IMAGE = 56.dp

/** An album row's cover on the artist page. */
private val ALBUM_ROW_ART = 140.dp

/** The remembered order of artist pages. */
private const val ARTIST_ORDER_KEY = "artist_order"

/** `artists`: album artists by sort name, under letter headers (BRW-5). */
@Composable
fun ArtistsPage(
    core: App,
    scanner: Scanner,
    openArtist: (Long) -> Unit,
) {
    val scan by scanner.state.collectAsState()
    val done = scan as? ScanState.Done
    val photos by artistPhotos.collectAsState()
    val artists by produceState<List<ArtistRow>?>(null, done, photos) {
        value =
            withContext(Dispatchers.IO) {
                try {
                    core.artists()
                } catch (_: AppException) {
                    emptyList()
                }
            }
    }
    val list = artists ?: return
    if (list.isEmpty()) {
        BasicText(
            stringResource(R.string.albums_empty),
            style = Type.body.copy(color = Palette.secondary),
            modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.rowGap),
        )
        return
    }
    val symbol = stringResource(R.string.header_symbol)
    val letterOf = { a: ArtistRow -> (a.header as? AlbumHeader.Letter)?.letter ?: symbol }
    // Where each letter's header sits in the list.
    val at = mutableMapOf<String, Int>()
    var index = 0
    for (artist in list) {
        if (at.putIfAbsent(letterOf(artist), index) == null) index++
        index++
    }
    val state = rememberLazyListState()
    val scope = rememberCoroutineScope()
    var jumping by remember { mutableStateOf(false) }
    if (jumping) {
        JumpList(letterCells(symbol, at.keys), at.keys, 4, { jumping = false }) { cell ->
            jumping = false
            at[cell]?.let { scope.launch { state.scrollToItem(it) } }
        }
    }
    LazyColumn(Modifier.fillMaxSize(), state = state) {
        var last: String? = null
        for (artist in list) {
            val letter = letterOf(artist)
            if (letter != last) {
                last = letter
                // By position: a letter whose artists aren't together can't crash the list.
                item(key = "h:${artist.id}") {
                    SectionHeader(letter, true, Modifier.padding(start = Space.margin, top = 4.dp, bottom = 8.dp)) {
                        jumping = true
                    }
                }
            }
            item(key = artist.id) { ArtistRowView(artist) { openArtist(artist.id) } }
        }
        item(key = "end") { Spacer(Modifier.height(Space.sectionGap)) }
    }
}

/** A 56 dp image, the name at 24 sp, “N albums” in grey. */
@Composable
internal fun ArtistRowView(
    artist: ArtistRow,
    open: () -> Unit,
) {
    val count = pluralStringResource(R.plurals.artist_albums, artist.albumCount.toInt(), artist.albumCount.toInt())
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = Space.touch)
            .padding(horizontal = Space.margin, vertical = 6.dp)
            .clearAndSetSemantics {
                contentDescription = "${artist.name}, $count"
                role = Role.Button
                onClick {
                    open()
                    true
                }
            }.tiltPressable(onClick = open),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        ArtistImage(artist.name, artist.imagePath, artist.coverPaths, ROW_IMAGE)
        Column(Modifier.padding(start = Space.rowGap)) {
            BasicText(artist.name, style = Type.listTitle, maxLines = 1, overflow = TextOverflow.Ellipsis)
            BasicText(count, style = Type.meta)
        }
    }
}

/**
 * An artist's image: its `artist` file (LIB-12), else a 2×2 mosaic of four covers, else its
 * one cover, else the outlined name.
 */
@Composable
private fun ArtistImage(
    name: String,
    imagePath: String?,
    covers: List<String>,
    size: Dp,
) {
    val image = imagePath?.let { thumbnail(it) }
    when {
        image != null -> Image(image, null, Modifier.size(size), contentScale = ContentScale.Crop)
        covers.size >= 4 ->
            // One bevel over the whole square, not one per quarter.
            Column(Modifier.size(size).bevel()) {
                for (row in 0 until 2) {
                    Row {
                        for (col in 0 until 2) {
                            Art(name, thumbnail(covers[row * 2 + col]), size / 2, bevel = false)
                        }
                    }
                }
            }
        else -> Art(name, covers.firstOrNull()?.let { thumbnail(it) }, size)
    }
}

/** What the artist page reads, until it loads; or the artist is gone. */
private sealed interface LoadedArtist {
    data object Loading : LoadedArtist

    data object Gone : LoadedArtist

    data class Page(
        val page: ArtistPage,
    ) : LoadedArtist
}

/** An artist: the name as a ghost title over an `albums · about` pivot (BRW-6). */
@Composable
fun ArtistScreen(
    core: App,
    id: Long,
    queueing: Queueing,
    shown: Boolean,
    openAlbum: (Long) -> Unit,
) {
    var ascending by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(core) {
        ascending =
            withContext(Dispatchers.IO) {
                runCatching { core.setting(ARTIST_ORDER_KEY) }.getOrNull() != "desc"
            }
    }
    val asc = ascending ?: return
    val loaded by produceState<LoadedArtist>(LoadedArtist.Loading, id, asc, LocalLibrary.current) {
        value =
            withContext(Dispatchers.IO) {
                try {
                    core.artistPage(id, asc)?.let { LoadedArtist.Page(it) } ?: LoadedArtist.Gone
                } catch (_: AppException) {
                    LoadedArtist.Gone
                }
            }
    }
    val scope = rememberCoroutineScope()
    when (val l = loaded) {
        LoadedArtist.Loading -> Unit
        LoadedArtist.Gone ->
            BasicText(
                stringResource(R.string.artist_gone),
                style = Type.body.copy(color = Palette.secondary),
                modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.sectionGap),
            )
        is LoadedArtist.Page ->
            ArtworkAccent(core, newestCover(l.page)) {
                Artist(core, l.page, asc, queueing, shown, openAlbum) {
                    ascending = !asc
                    // As the albums sort: the last write saves what's current.
                    scope.launch(Dispatchers.IO) {
                        settingWrites.withLock {
                            val now = ascending ?: return@withLock
                            runCatching { core.setSetting(ARTIST_ORDER_KEY, if (now) "asc" else "desc") }
                        }
                    }
                }
            }
    }
}

/** The cover an artist page takes its accent from (BRW-13): its newest album's, whatever the sort. */
internal fun newestCover(page: ArtistPage): String? =
    page.sections
        .flatMap { it.albums }
        .filter { it.coverPath != null }
        .maxByOrNull { it.year ?: 0u }
        ?.coverPath

@Composable
private fun Artist(
    core: App,
    page: ArtistPage,
    ascending: Boolean,
    queueing: Queueing,
    shown: Boolean,
    openAlbum: (Long) -> Unit,
    flip: () -> Unit,
) {
    val pivot = rememberPivotState(ARTIST_PAGES, 0)
    Column(Modifier.fillMaxSize()) {
        Box(Modifier.fillMaxWidth()) {
            // The ghost title: the name, large and faint, running off the edge (and under `⋮`).
            BasicText(
                page.name,
                style = Type.display.copy(color = Palette.ghost),
                maxLines = 1,
                softWrap = false,
                modifier = Modifier.padding(start = Space.margin).semantics { heading() },
            )
            // The artist's shuffles, top right as the library's.
            ShuffleMenu(page.id, queueing, Modifier.align(Alignment.TopEnd).padding(end = Space.margin / 2))
        }
        PivotScreen(
            listOf(stringResource(R.string.artist_albums_page), stringResource(R.string.artist_about_page)),
            pivot,
            Modifier.weight(1f),
        ) { p ->
            if (p.mod(ARTIST_PAGES) == 0) {
                ArtistAlbums(page, ascending, queueing, shown && pivot.pivotPage(ARTIST_PAGES) == 0, openAlbum, flip)
            } else {
                About(core, page, shown && pivot.pivotPage(ARTIST_PAGES) == 1)
            }
        }
    }
}

private const val ARTIST_PAGES = 2

/** The list head (the order toggle), then releases by type. */
@Composable
private fun ArtistAlbums(
    page: ArtistPage,
    ascending: Boolean,
    queueing: Queueing,
    shown: Boolean,
    openAlbum: (Long) -> Unit,
    flip: () -> Unit,
) {
    // Selected albums, in selection order; none once the page isn't shown.
    var selected by remember { mutableStateOf(emptyList<Long>()) }
    LaunchedEffect(shown) { if (!shown) selected = emptyList() }
    BackHandler(enabled = shown && selected.isNotEmpty() && !LocalSheetOpen.current) { selected = emptyList() }
    val order = stringResource(if (ascending) R.string.order_oldest else R.string.order_newest)
    Box(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize()) {
            item(key = "order") {
                // The order on the right, as the albums view's sort.
                Row(
                    Modifier.fillMaxWidth().padding(start = Space.margin - 4.dp, end = Space.margin),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Spacer(Modifier.weight(1f))
                    BasicText(
                        "$order ${if (ascending) "↑" else "↓"}",
                        style = Type.item,
                        modifier =
                            Modifier
                                .heightIn(min = Space.touch)
                                .padding(vertical = 11.dp)
                                .semantics {
                                    role = Role.Button
                                    contentDescription = order
                                    stateDescription = order
                                }.tiltPressable(onClick = flip),
                    )
                }
            }
            val selecting = selected.isNotEmpty()
            for (section in page.sections) {
                item(key = "g:${section.group}") { GroupHeader(section.group) }
                for (album in section.albums) {
                    item(key = "a:${section.group}:${album.id}") {
                        val toggle = { selected = selected.toggled(album.id) }
                        AlbumRow(album, album.id in selected, selecting, toggle) {
                            if (selecting) toggle() else openAlbum(album.id)
                        }
                    }
                }
            }
            // Room at the foot for the selection's actions over it.
            item(key = "end") { Spacer(Modifier.height(Space.sectionGap + if (selecting) Space.actionRow else 0.dp)) }
        }
        if (selected.isNotEmpty()) {
            AlbumSelectionBar(selected, queueing, Modifier.align(Alignment.BottomCenter)) { selected = emptyList() }
        }
    }
}

@Composable
private fun GroupHeader(group: ReleaseGroup) {
    val text =
        stringResource(
            when (group) {
                ReleaseGroup.ALBUMS -> R.string.group_albums
                ReleaseGroup.EPS -> R.string.group_eps
                ReleaseGroup.SINGLES -> R.string.group_singles
                ReleaseGroup.LIVE -> R.string.group_live
                ReleaseGroup.COMPILATIONS -> R.string.group_compilations
                ReleaseGroup.APPEARS_ON -> R.string.group_appears_on
            },
        )
    BasicText(
        text,
        style = Type.meta,
        modifier =
            Modifier
                .padding(start = Space.margin, top = Space.rowGap, bottom = 4.dp)
                .semantics { heading() },
    )
}

/** 140 dp art, the title at 24 sp, then “year · N tracks · length” in grey. */
@Composable
private fun AlbumRow(
    album: AlbumTile,
    picked: Boolean,
    selecting: Boolean,
    toggle: () -> Unit,
    open: () -> Unit,
) {
    val tracks = pluralStringResource(R.plurals.album_tracks, album.trackCount.toInt(), album.trackCount.toInt())
    val facts = listOfNotNull(album.year?.toString(), tracks, length(album.durationMs)).joinToString(" · ")
    val selectedText = stringResource(R.string.state_selected)
    val selectLabel = stringResource(R.string.action_select)
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = Space.touch)
            .padding(horizontal = Space.margin, vertical = 6.dp)
            .clearAndSetSemantics {
                contentDescription = "${album.title}, $facts"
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
            }.tiltPressable(onLongClick = toggle, onClick = open),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Art(album.title, album.coverPath?.let { thumbnail(it) }, ALBUM_ROW_ART)
        Column(Modifier.padding(start = Space.rowGap)) {
            BasicText(
                album.title,
                // Selected: the title in the accent.
                style = if (picked) Type.listTitle.copy(color = accent) else Type.listTitle,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            BasicText(facts, style = Type.meta, maxLines = 2, modifier = Modifier.padding(top = 4.dp))
        }
    }
}

/**
 * Offline: album count, the years in the library, total length. With artist info on, what
 * it found online, asked for once [shown] (only on an action, PRV-3).
 */
@Composable
private fun About(
    core: App,
    page: ArtistPage,
    shown: Boolean,
) {
    val first = page.firstYear
    val last = page.lastYear
    val years =
        when {
            first == null || last == null -> null
            first == last -> first.toString()
            else -> stringResource(R.string.artist_years, first.toInt(), last.toInt())
        }
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = Space.margin, end = Space.margin, bottom = Space.sectionGap),
    ) {
        BasicText(
            pluralStringResource(R.plurals.artist_albums, page.albumCount.toInt(), page.albumCount.toInt()),
            style = Type.item,
        )
        years?.let { BasicText(it, style = Type.item, modifier = Modifier.padding(top = 8.dp)) }
        BasicText(length(page.durationMs), style = Type.item, modifier = Modifier.padding(top = 8.dp))
        ArtistOnline(core, page.id, shown)
    }
}
