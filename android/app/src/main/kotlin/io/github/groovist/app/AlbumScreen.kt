// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AlbumPage
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.PlaylistItem
import io.github.groovist.app.core.TrackRow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** How strong the album page's reflection is (design notes "Album art"). */
internal const val PAGE_REFLECTION = 0.3f

/** The album page reads, until it loads; or the album is gone. */
private sealed interface Loaded {
    data object Loading : Loaded

    data object Gone : Loaded

    data class Page(
        val page: AlbumPage,
    ) : Loaded
}

/** An album: art on its reflection, title, artist, facts, format line and tracks (BRW-7, BRW-8). */
@Composable
fun AlbumScreen(
    core: App,
    id: Long,
    playing: Long?,
    queueing: Queueing,
    openArtist: (Long) -> Unit,
    openFix: () -> Unit,
    openFormats: () -> Unit,
) {
    val online = remember { core.canGoOnline() }
    val loaded by produceState<Loaded>(Loaded.Loading, id, LocalLibrary.current) {
        value =
            withContext(Dispatchers.IO) {
                try {
                    core.albumPage(id)?.let { Loaded.Page(it) } ?: Loaded.Gone
                } catch (_: AppException) {
                    Loaded.Gone
                }
            }
    }
    when (val l = loaded) {
        Loaded.Loading -> Unit
        Loaded.Gone ->
            BasicText(
                stringResource(R.string.album_gone),
                style = Type.body.copy(color = Palette.secondary),
                modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.sectionGap),
            )
        is Loaded.Page ->
            ArtworkAccent(core, l.page.coverPath) {
                Album(l.page, playing, queueing, openArtist, openFormats, if (online) openFix else null)
            }
    }
}

@Composable
private fun Album(
    page: AlbumPage,
    playing: Long?,
    queueing: Queueing,
    openArtist: (Long) -> Unit,
    openFormats: () -> Unit,
    // `update album info`; null in a build with no network (PRV-8).
    openFix: (() -> Unit)?,
) {
    val play = { track: Long? -> queueing.play(PlayRequest.Album(page.id, track)) }
    // What `add to playlist` adds: the album, or a long-pressed track (PLS-3).
    var adding by remember { mutableStateOf<List<PlaylistItem>?>(null) }
    adding?.let { AddToPlaylist(it) { adding = null } }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val art = maxWidth - Space.margin * 2
        LazyColumn(Modifier.fillMaxSize()) {
            item(key = "art") {
                Column(Modifier.padding(start = Space.margin, end = Space.margin, top = Space.margin)) {
                    val bitmap = page.coverPath?.let { thumbnail(it) }
                    // Tapping the art plays the album from its start.
                    Column(Modifier.clearAndSetSemantics {}.tiltPressable { play(null) }) {
                        Art(albumTitle(page.title), bitmap, art)
                        Reflection(albumTitle(page.title), bitmap, art, PAGE_REFLECTION)
                    }
                    BasicText(albumTitle(page.title), style = Type.title, modifier = Modifier.semantics { heading() })
                    val artistId = page.artistId
                    val artist =
                        when {
                            page.compilation -> stringResource(R.string.header_compilations)
                            page.artist.isEmpty() -> stringResource(R.string.header_unknown_artist)
                            else -> page.artist
                        }
                    BasicText(
                        artist,
                        style = Type.item,
                        modifier =
                            if (artistId == null) {
                                Modifier.padding(top = 4.dp)
                            } else {
                                Modifier
                                    .padding(top = 4.dp)
                                    // The press and its node first, so they span the full
                                    // 48 dp; the text then centres inside.
                                    .semantics { role = Role.Button }
                                    .tiltPressable { openArtist(artistId) }
                                    .heightIn(min = Space.touch)
                                    .wrapContentHeight(Alignment.CenterVertically)
                            },
                    )
                    BasicText(facts(page), style = Type.meta, modifier = Modifier.padding(top = 8.dp))
                    // The format line opens the album's formats (DET-6); plain "formats" when the
                    // tracks share none, or it is unknown, so the details still open.
                    (formatLine(page) ?: stringResource(R.string.format_mixed)).let {
                        BasicText(
                            it,
                            style = Type.meta,
                            modifier =
                                Modifier
                                    .semantics { role = Role.Button }
                                    .tiltPressable(onClick = openFormats)
                                    .heightIn(min = Space.touch)
                                    .wrapContentHeight(Alignment.CenterVertically),
                        )
                    }
                    Spacer(Modifier.height(Space.rowGap))
                }
            }
            var disc = 0u
            for (track in page.tracks) {
                if (page.multiDisc && track.disc != disc) {
                    disc = track.disc
                    val d = disc
                    item(key = "d$d") { DiscHeader(d.toInt()) }
                }
                item(key = track.id) {
                    TrackRowView(track, track.id == playing, { adding = listOf(PlaylistItem.Track(track.id)) }) { play(track.id) }
                }
            }
            // The album's actions, 40 dp below the list (QUE-2, QUE-3).
            item(key = "actions") {
                Column(Modifier.padding(start = Space.margin, top = Space.sectionGap, bottom = Space.sectionGap)) {
                    Action(stringResource(R.string.action_play_next)) { queueing.playNext(listOf(page.id)) }
                    Action(stringResource(R.string.action_add_to_queue)) { queueing.add(listOf(page.id)) }
                    Action(stringResource(R.string.action_add_to_playlist)) { adding = listOf(PlaylistItem.Album(page.id)) }
                    // Not for the unknown album.
                    if (openFix != null && page.title.isNotEmpty()) Action(stringResource(R.string.fix_album), onClick = openFix)
                }
            }
        }
    }
}

/** “1973 · this release 2011 · album · 11 tracks · 45 min”. */
@Composable
private fun facts(page: AlbumPage): String {
    val parts = mutableListOf<String>()
    page.year?.let { parts += it.toString() }
    page.releaseYear?.let { parts += stringResource(R.string.album_this_release, it.toInt()) }
    // The unknown album has none.
    if (page.releaseType.isNotEmpty()) parts += page.releaseType
    parts += pluralStringResource(R.plurals.album_tracks, page.tracks.size, page.tracks.size)
    parts += length(page.durationMs)
    return parts.joinToString(" · ")
}

/** “45 min”, or “1 h 12 min”. */
@Composable
internal fun length(ms: ULong): String {
    val minutes = ((ms.toLong() + 30_000) / 60_000).toInt()
    return if (minutes < 60) {
        stringResource(R.string.length_minutes, minutes)
    } else {
        stringResource(R.string.length_hours, minutes / 60, minutes % 60)
    }
}

/** “FLAC · 24-bit · 96 kHz”: only what every track shares; null if nothing is. */
@Composable
private fun formatLine(page: AlbumPage): String? = formatText(page.codec, page.bitDepth, page.sampleRate)

/** “disc 2”, only on multi-disc albums. */
@Composable
private fun DiscHeader(disc: Int) {
    BasicText(
        stringResource(R.string.album_disc, disc),
        style = Type.meta,
        modifier =
            Modifier
                .padding(start = Space.margin, end = Space.margin, top = Space.rowGap)
                .semantics { heading() },
    )
}

/**
 * Number, title (and the track's artist when it differs), length. Tapping it plays the album
 * from it, a long press adds it to a playlist; the playing track's title is in the accent.
 */
@Composable
private fun TrackRowView(
    track: TrackRow,
    playing: Boolean,
    addToPlaylist: () -> Unit,
    play: () -> Unit,
) {
    val addLabel = stringResource(R.string.action_add_to_playlist)
    val length = trackLength(track.durationMs)
    // One width for every row, so titles line up: two digits and a gap at the text's size,
    // which grows with the font size setting.
    val numberWidth = with(LocalDensity.current) { (Type.item.fontSize * 1.9f).toDp() }.coerceAtLeast(36.dp)
    Row(
        Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {
                onLongClick(addLabel) {
                    addToPlaylist()
                    true
                }
            }.tiltPressable(onLongClick = addToPlaylist, onClick = play)
            .heightIn(min = Space.touch)
            .padding(horizontal = Space.margin, vertical = 6.dp),
        verticalAlignment = Alignment.Top,
    ) {
        BasicText(
            track.number?.toString().orEmpty(),
            style = Type.item.copy(color = Palette.secondary),
            modifier = Modifier.width(numberWidth),
        )
        Column(Modifier.weight(1f)) {
            BasicText(
                track.title,
                style = if (playing) Type.item.copy(color = accent) else Type.item,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            track.artist?.let { BasicText(it, style = Type.meta, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
        BasicText(length, style = Type.item.copy(color = Palette.secondary), modifier = Modifier.padding(start = 12.dp))
    }
}

/** “3:07”. */
@Composable
internal fun trackLength(ms: ULong): String {
    val seconds = ((ms.toLong() + 500) / 1000).toInt()
    return stringResource(R.string.length_track, seconds / 60, seconds % 60)
}
