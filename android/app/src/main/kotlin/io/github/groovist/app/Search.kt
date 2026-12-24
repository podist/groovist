// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.PlaylistItem
import io.github.groovist.app.core.SearchResults
import io.github.groovist.app.core.TrackHit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** How long typing pauses before the search runs. */
private const val SEARCH_PAUSE_MS = 150L

/** A search result's art. */
private val RESULT_ART = 56.dp

/**
 * `search` (BRW-11): a line field, then albums, artists and tracks as you type. A track
 * opens a menu: `go to album`, `play`, `play next`, `add to queue`, `add to playlist`.
 */
@Composable
fun SearchScreen(
    core: App,
    queueing: Queueing,
    shown: Boolean,
    openAlbum: (Long) -> Unit,
    openArtist: (Long) -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    // Only while it's the screen on top: under an album it stays composed, unplaced.
    LaunchedEffect(shown) { if (shown && query.isEmpty()) focus.requestFocus() }
    // A result opens over search: the field lets go, so the keyboard doesn't stay up.
    val leave = { open: () -> Unit ->
        focusManager.clearFocus()
        keyboard?.hide()
        open()
    }
    // The song whose menu is open.
    var menu by remember { mutableStateOf<TrackHit?>(null) }
    menu?.let { track ->
        SongMenu(track, queueing, { leave { openAlbum(track.albumId) } }) { menu = null }
    }
    // Restarted, and so cancelled, by every keystroke: it runs once typing pauses.
    val results by produceState<SearchResults?>(null, query) {
        if (query.isBlank()) {
            value = null
            return@produceState
        }
        delay(SEARCH_PAUSE_MS)
        value =
            withContext(Dispatchers.IO) {
                try {
                    core.search(query)
                } catch (_: AppException) {
                    null
                }
            }
    }
    Column(Modifier.fillMaxSize()) {
        BasicText(
            stringResource(R.string.search),
            style = Type.display.copy(color = Palette.ghost),
            maxLines = 1,
            softWrap = false,
            modifier = Modifier.padding(start = Space.margin).semantics { heading() },
        )
        LineField(
            query,
            { query = it },
            stringResource(R.string.search),
            Modifier.padding(horizontal = Space.margin).focusRequester(focus),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
        )
        val found = results ?: return@Column
        if (found.albums.isEmpty() && found.artists.isEmpty() && found.tracks.isEmpty()) {
            BasicText(
                stringResource(R.string.search_nothing),
                style = Type.body.copy(color = Palette.secondary),
                modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.rowGap),
            )
            return@Column
        }
        LazyColumn(Modifier.fillMaxSize()) {
            if (found.albums.isNotEmpty()) {
                item(key = "h:albums") { ResultHeader(stringResource(R.string.search_albums)) }
                for (album in found.albums) {
                    item(key = "a:${album.id}") {
                        val caption = albumCaption(album)
                        ResultRow(albumTitle(album.title), caption, album.coverPath) { leave { openAlbum(album.id) } }
                    }
                }
            }
            if (found.artists.isNotEmpty()) {
                item(key = "h:artists") { ResultHeader(stringResource(R.string.search_artists)) }
                for (artist in found.artists) {
                    item(key = "r:${artist.id}") { ArtistRowView(artist) { leave { openArtist(artist.id) } } }
                }
            }
            if (found.tracks.isNotEmpty()) {
                item(key = "h:tracks") { ResultHeader(stringResource(R.string.search_tracks)) }
                for (track in found.tracks) {
                    item(key = "t:${track.id}") {
                        val caption =
                            stringResource(
                                R.string.search_track_caption,
                                track.artist.ifEmpty { stringResource(R.string.header_unknown_artist) },
                                albumTitle(track.albumTitle),
                            )
                        ResultRow(track.title, caption, track.coverPath) {
                            focusManager.clearFocus()
                            keyboard?.hide()
                            menu = track
                        }
                    }
                }
            }
            item(key = "end") { Spacer(Modifier.height(Space.sectionGap)) }
        }
    }
}

/** A song's actions: its album, or the song alone into the queue (or a playlist). */
@Composable
private fun SongMenu(
    track: TrackHit,
    queueing: Queueing,
    openAlbum: () -> Unit,
    dismiss: () -> Unit,
) {
    var adding by remember { mutableStateOf(false) }
    if (adding) {
        AddToPlaylist(listOf(PlaylistItem.Track(track.id)), dismiss)
        return
    }
    val actions =
        listOf(
            stringResource(R.string.action_go_to_album) to openAlbum,
            stringResource(R.string.action_play) to { queueing.play(PlayRequest.Track(track.id)) },
            stringResource(R.string.action_play_next) to { queueing.trackNext(track.id) },
            stringResource(R.string.action_add_to_queue) to { queueing.trackAdd(track.id) },
        )
    FullScreen(dismiss) {
        ListPicker(
            track.title,
            actions.map { it.first } + stringResource(R.string.action_add_to_playlist),
            -1,
            { i ->
                if (i == actions.size) {
                    adding = true
                } else {
                    dismiss()
                    actions[i].second()
                }
            },
            dismiss,
        )
    }
}

@Composable
private fun ResultHeader(text: String) {
    BasicText(
        text,
        style = Type.meta,
        modifier =
            Modifier
                .padding(start = Space.margin, top = Space.rowGap, bottom = 4.dp)
                .semantics { heading() },
    )
}

/** 56 dp art, the title at 24 sp, a grey caption. */
@Composable
private fun ResultRow(
    title: String,
    caption: String,
    coverPath: String?,
    open: () -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = Space.touch)
            .padding(horizontal = Space.margin, vertical = 6.dp)
            .clearAndSetSemantics {
                contentDescription = "$title, $caption"
                role = Role.Button
                onClick {
                    open()
                    true
                }
            }.tiltPressable(onClick = open),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Art(title, coverPath?.let { thumbnail(it) }, RESULT_ART)
        Column(Modifier.padding(start = Space.rowGap)) {
            BasicText(title, style = Type.listTitle, maxLines = 1, overflow = TextOverflow.Ellipsis)
            BasicText(caption, style = Type.meta, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}
