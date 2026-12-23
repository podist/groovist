// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.PlaylistItem

/** What the library's screens can do with albums (QUE-1 to QUE-6). */
class Queueing(
    /** Plays through the session: an album, a selection, a shuffle. */
    val play: (PlayRequest) -> Unit,
    /** `play next` (QUE-2). */
    val playNext: (List<Long>) -> Unit,
    /** `add to queue` (QUE-3). */
    val add: (List<Long>) -> Unit,
    /** `play next` and `add to queue` on a playlist. */
    val playlistNext: (Long) -> Unit,
    val playlistAdd: (Long) -> Unit,
    /** `play next` and `add to queue` on a song alone (from search). */
    val trackNext: (Long) -> Unit,
    val trackAdd: (Long) -> Unit,
)

/** Now playing is open over the screens: their back handlers stand down, so back closes it first. */
internal val LocalSheetOpen = compositionLocalOf { false }

/** [selected] with [id] added (at the end: selection order is play order) or taken out. */
internal fun <T> List<T>.toggled(id: T): List<T> = if (id in this) this - id else this + id

/**
 * Actions on the selected albums along the bottom (BRW-10): `play`, `play next`,
 * `add to queue`, `add to playlist`, `cancel`. Each acts in selection order and ends the
 * selection.
 */
@Composable
fun AlbumSelectionBar(
    selected: List<Long>,
    queueing: Queueing,
    modifier: Modifier = Modifier,
    clear: () -> Unit,
) {
    var picking by remember { mutableStateOf(false) }
    if (picking) {
        AddToPlaylist(selected.map { PlaylistItem.Album(it) }) {
            picking = false
            clear()
        }
    }
    SelectionBar(
        modifier,
        listOf(
            stringResource(R.string.action_play) to {
                queueing.play(PlayRequest.Albums(selected))
                clear()
            },
            stringResource(R.string.action_play_next) to {
                queueing.playNext(selected)
                clear()
            },
            stringResource(R.string.action_add_to_queue) to {
                queueing.add(selected)
                clear()
            },
            stringResource(R.string.action_add_to_playlist) to { picking = true },
            stringResource(R.string.action_cancel) to clear,
        ),
    )
}

/** Actions on what's selected, along the bottom: text buttons, evenly spread (as podist's). */
@Composable
internal fun SelectionBar(
    modifier: Modifier,
    actions: List<Pair<String, () -> Unit>>,
) {
    // Wraps to a second line at large font sizes rather than clipping.
    FlowRow(
        modifier
            .fillMaxWidth()
            .background(Palette.background)
            .padding(horizontal = Space.margin / 2),
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        for ((label, act) in actions) {
            Box(
                Modifier
                    .heightIn(min = Space.actionRow)
                    .semantics { role = Role.Button }
                    .tiltPressable(onClick = act)
                    .padding(horizontal = Space.margin / 2),
                contentAlignment = Alignment.Center,
            ) { BasicText(label, style = Type.item) }
        }
    }
}

/**
 * `⋮`: `shuffle albums` and `shuffle songs` of [artist]'s, or the library (QUE-5, QUE-6). [up]: at
 * the foot, its menu rises.
 */
@Composable
fun ShuffleMenu(
    artist: Long?,
    queueing: Queueing,
    modifier: Modifier = Modifier,
    up: Boolean = false,
) {
    MoreMenu(
        listOf(
            stringResource(R.string.shuffle_albums) to { queueing.play(PlayRequest.Shuffle(songs = false, artist)) },
            stringResource(R.string.shuffle_songs) to { queueing.play(PlayRequest.Shuffle(songs = true, artist)) },
        ),
        modifier,
        up,
    )
}

/** `⋮`, dropping a menu of [actions] under it, or, [up], raising it above. */
@Composable
fun MoreMenu(
    actions: List<Pair<String, () -> Unit>>,
    modifier: Modifier = Modifier,
    up: Boolean = false,
) {
    var open by remember { mutableStateOf(false) }
    // The menu opens from this box, by the button.
    Box(modifier) {
        MoreButton(Modifier) { open = true }
        if (open) Menu(actions, inset = 0.dp, up = up) { open = false }
    }
}
